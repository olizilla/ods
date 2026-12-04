export interface Env {
  BUCKET: R2Bucket;
  ASSETS: Fetcher;
}

const CORS_HEADERS: Record<string, string> = {
  'Access-Control-Allow-Origin': '*',
  'Access-Control-Allow-Methods': 'GET, HEAD, OPTIONS',
  'Access-Control-Allow-Headers': 'Range, If-Match, If-None-Match',
  'Access-Control-Expose-Headers': 'Content-Range, Content-Length, Accept-Ranges, ETag, Docker-Content-Digest',
  'Access-Control-Max-Age': '86400',
};

import releasesV1Schema from '../schema/releases.v1.json';
import releasesV2Schema from '../schema/releases.v2.json';
import odsDatapackageV1Schema from '../schema/ods-datapackage.v1.json';

const SCHEMAS: Record<string, unknown> = {
  'releases.v1.json': releasesV1Schema,
  'releases.v2.json': releasesV2Schema,
  'ods-datapackage.v1.json': odsDatapackageV1Schema,
};

// The release indexes, served from R2 as they're uploaded: releases.v2.json, the live one, and
// releases.json, frozen for ods 0.2.3 and earlier.
const RELEASE_INDEXES = new Set(['releases.json', 'releases.v2.json']);

// Astro's site/public/ files that land at the root, unhashed — generated from the actual
// site/dist output by scripts/generate-site-root-files.sh (run as part of `npm run build
// --prefix site`), since run_worker_first means nothing reaches ASSETS unless fetch() routes
// it there and a hand-maintained list would drift from what a build actually produced.
import siteRootFiles from './site-root-files.json';
const SITE_ROOT_FILES = new Set(siteRootFiles as string[]);

/**
 * Pure function mapping request path to R2 object key.
 */
export function pathToKey(pathname: string): string {
  const clean = pathname.replace(/^\/+/, '');

  // Rule: /manifests/sha256:<hex> -> /blobs/sha256/<hex>
  const manifestDigestMatch = clean.match(/^(.*\/)?manifests\/sha256:([a-fA-F0-9]{64})$/);
  if (manifestDigestMatch) {
    const prefix = manifestDigestMatch[1] || '';
    const hex = manifestDigestMatch[2].toLowerCase();
    return `${prefix}blobs/sha256/${hex}`;
  }

  // Rule: replace sha256:<hex> with sha256/<hex> (lowercased)
  return clean.replace(/sha256:([a-fA-F0-9]{64})/gi, (_, hex) => `sha256/${hex.toLowerCase()}`);
}

/**
 * Calculates SHA-256 hex digest of a Uint8Array or ArrayBuffer.
 */
export async function sha256Hex(data: ArrayBuffer | Uint8Array): Promise<string> {
  const hashBuffer = await crypto.subtle.digest('SHA-256', data);
  const hashArray = Array.from(new Uint8Array(hashBuffer));
  return hashArray.map((b) => b.toString(16).padStart(2, '0')).join('');
}

/**
 * Pure function deriving headers from the *request path*.
 */
export function deriveHeaders(pathname: string, etag?: string, computedDigest?: string): Headers {
  const headers = new Headers();

  // Apply standard CORS headers
  for (const [k, v] of Object.entries(CORS_HEADERS)) {
    headers.set(k, v);
  }

  headers.set('Accept-Ranges', 'bytes');

  if (etag) {
    headers.set('ETag', etag.startsWith('"') ? etag : `"${etag}"`);
  }

  const clean = pathname.replace(/^\/+/, '');

  // 1. Content-Type
  if (clean.startsWith('schema/')) {
    headers.set('Content-Type', 'application/schema+json');
  } else if (clean.includes('/manifests/')) {
    headers.set('Content-Type', 'application/vnd.oci.image.manifest.v1+json');
  } else if (clean.includes('/blobs/')) {
    headers.set('Content-Type', 'application/octet-stream');
  } else if (clean.endsWith('.parquet')) {
    headers.set('Content-Type', 'application/vnd.apache.parquet');
  } else if (clean.endsWith('.json')) {
    headers.set('Content-Type', 'application/json');
  } else if (clean.endsWith('.md')) {
    headers.set('Content-Type', 'text/markdown; charset=utf-8');
  } else if (clean.endsWith('.zip')) {
    headers.set('Content-Type', 'application/zip');
  } else {
    headers.set('Content-Type', 'application/octet-stream');
  }

  // 2. Docker-Content-Digest
  const digestMatch = clean.match(/sha256:([a-fA-F0-9]{64})/i);
  if (digestMatch) {
    headers.set('Docker-Content-Digest', `sha256:${digestMatch[1].toLowerCase()}`);
  } else if (computedDigest) {
    headers.set('Docker-Content-Digest', computedDigest.startsWith('sha256:') ? computedDigest.toLowerCase() : `sha256:${computedDigest.toLowerCase()}`);
  }

  // 3. Cache-Control
  const isImmutable =
    clean.startsWith('schema/') ||
    clean.includes('/blobs/') ||
    /^\d{4}-\d{2}-\d{2}\/\d+\.\d+\.\d+\//.test(clean) ||
    /\/manifests\/\d{4}-\d{2}-\d{2}_\d+\.\d+\.\d+$/.test(clean);

  if (isImmutable) {
    headers.set('Cache-Control', 'public, max-age=31536000, immutable');
  } else if (clean.startsWith('latest/') || (!clean.includes('/') && !RELEASE_INDEXES.has(clean) && clean !== 'v2')) {
    headers.set('Cache-Control', 'public, max-age=300');
  } else {
    headers.set('Cache-Control', 'no-cache');
  }

  return headers;
}

function errorResponse(pathname: string): Response {
  if (pathname.startsWith('/v2/')) {
    const headers = new Headers(CORS_HEADERS);
    headers.set('Content-Type', 'application/json');
    const body = JSON.stringify({
      errors: [
        {
          code: 'NAME_UNKNOWN',
          message: 'manifest unknown',
          detail: null,
        },
      ],
    });
    return new Response(body, { status: 404, headers });
  }

  const headers = new Headers(CORS_HEADERS);
  headers.set('Content-Type', 'text/plain; charset=utf-8');
  return new Response('Not found. See https://ods.fyi/ for what lives here.\n', {
    status: 404,
    headers,
  });
}

// RASL (https://dasl.ing/rasl.html): any blob here by its CID alone, as /.well-known/rasl/<cid>, a 307 to
// the blob's /v2/<repository>/blobs/sha256:<hex> URL. A blob's SHA-256 is its CID's digest: a raw-codec DASL
// CID (CIDv1, codec 0x55, SHA-256) names exactly the bytes an OCI digest does, manifests included.
const RASL_PREFIX = '/.well-known/rasl/';
const BASE32 = 'abcdefghijklmnopqrstuvwxyz234567';

/** The SHA-256 hex a raw-codec DASL CID names (`bafkrei…`), or null for anything else. */
export function raslDigest(cid: string): string | null {
  if (!/^b[a-z2-7]+$/.test(cid)) return null;
  const bytes: number[] = [];
  let bits = 0;
  let value = 0;
  for (const c of cid.slice(1)) {
    value = (value << 5) | BASE32.indexOf(c);
    bits += 5;
    if (bits >= 8) {
      bytes.push((value >>> (bits - 8)) & 0xff);
      bits -= 8;
    }
  }
  const [version, codec, hash, length] = bytes;
  if (bytes.length !== 36 || version !== 0x01 || codec !== 0x55 || hash !== 0x12 || length !== 0x20) return null;
  return bytes.slice(4).map((b) => b.toString(16).padStart(2, '0')).join('');
}

// The repositories under v2/ (each a prefix holding blobs/, nested ones such as parq-nhs/<dataset> too),
// listed at most every five minutes per isolate: a new repository is found within that.
let repositoryCache: { names: string[]; at: number } | null = null;

export function clearRepositoryCache(): void {
  repositoryCache = null;
}

async function listPrefixes(bucket: R2Bucket, prefix: string): Promise<string[]> {
  const out: string[] = [];
  let cursor: string | undefined;
  do {
    const page = await bucket.list({ prefix, delimiter: '/', cursor });
    out.push(...page.delimitedPrefixes);
    cursor = page.truncated ? page.cursor : undefined;
  } while (cursor);
  return out;
}

export async function repositories(bucket: R2Bucket): Promise<string[]> {
  if (repositoryCache && Date.now() - repositoryCache.at < 300_000) return repositoryCache.names;
  const names: string[] = [];
  let level = ['v2/'];
  for (let depth = 0; depth < 3 && level.length; depth++) {
    const next: string[] = [];
    for (const prefix of level) {
      for (const child of await listPrefixes(bucket, prefix)) {
        if (child.endsWith('/blobs/') || child.endsWith('/manifests/')) {
          const name = prefix.slice('v2/'.length, -1);
          if (name && !names.includes(name)) names.push(name);
        } else {
          next.push(child);
        }
      }
    }
    level = next;
  }
  repositoryCache = { names: names.sort(), at: Date.now() };
  return repositoryCache.names;
}

async function rasl(cid: string, url: URL, bucket: R2Bucket): Promise<Response> {
  const headers = new Headers(CORS_HEADERS);
  const hex = raslDigest(cid);
  if (!hex) {
    headers.set('Content-Type', 'text/plain; charset=utf-8');
    return new Response('Not a raw-codec DASL CID: see https://dasl.ing/cid.html\n', { status: 400, headers });
  }
  const names = await repositories(bucket);
  const found = await Promise.all(names.map((name) => bucket.head(`v2/${name}/blobs/sha256/${hex}`)));
  const at = names.find((_, i) => found[i]);
  if (!at) return errorResponse(url.pathname);
  // Which repository holds a blob can change (a mirror added or moved), so the redirect is cached for a day,
  // not forever; the bytes it leads to are the CID's wherever they are.
  headers.set('Location', `${url.origin}/v2/${at}/blobs/sha256:${hex}`);
  headers.set('Cache-Control', 'public, max-age=86400');
  return new Response(null, { status: 307, headers });
}

export interface NamedPathMatch {
  manifestTag: string;
  filename: string;
  isLatest: boolean;
}

export function matchNamedPath(pathname: string): NamedPathMatch | null {
  const clean = pathname.replace(/^\/+/, '');
  if (!clean || clean === 'v2' || clean.startsWith('v2/') || RELEASE_INDEXES.has(clean) || clean.startsWith('schema/')) {
    return null;
  }

  // 1. Versioned path: <date>/<version>/<file>
  // e.g. 2026-08-28/0.1.0/orgs.parquet
  const versionedMatch = clean.match(/^(\d{4}-\d{2}-\d{2})\/(\d+\.\d+\.\d+)\/([^/]+)$/);
  if (versionedMatch) {
    return {
      manifestTag: `v2/ods-data/manifests/${versionedMatch[1]}_${versionedMatch[2]}`,
      filename: versionedMatch[3],
      isLatest: false,
    };
  }

  // 2. Latest path: latest/<file>
  // e.g. latest/orgs.parquet
  const latestMatch = clean.match(/^latest\/([^/]+)$/);
  if (latestMatch) {
    return {
      manifestTag: 'v2/ods-data/manifests/latest',
      filename: latestMatch[1],
      isLatest: true,
    };
  }

  // 3. Root convenience path: <file>
  // e.g. orgs.parquet
  if (!clean.includes('/')) {
    return {
      manifestTag: 'v2/ods-data/manifests/latest',
      filename: clean,
      isLatest: true,
    };
  }

  return null;
}

export interface ManifestLayer {
  mediaType: string;
  digest: string;
  size: number;
  annotations?: Record<string, string>;
}

export interface ManifestInfo {
  layersByTitle: Map<string, ManifestLayer>;
  fetchedAt: number;
}

const manifestCache = new Map<string, ManifestInfo>();

export function clearManifestCache(): void {
  manifestCache.clear();
}

export async function getManifest(tag: string, bucket: R2Bucket): Promise<ManifestInfo | null> {
  const cached = manifestCache.get(tag);
  const now = Date.now();
  const isLatest = tag.endsWith('/latest');
  const ttl = isLatest ? 1000 : Infinity;

  if (cached && now - cached.fetchedAt < ttl) {
    return cached;
  }

  const obj = await bucket.get(tag);
  if (!obj) {
    return null;
  }

  try {
    const text = await obj.text();
    const parsed = JSON.parse(text);
    const layersByTitle = new Map<string, ManifestLayer>();
    if (Array.isArray(parsed.layers)) {
      for (const layer of parsed.layers) {
        const title = layer.annotations?.['org.opencontainers.image.title'];
        if (title) {
          layersByTitle.set(title, layer);
        }
      }
    }
    const info: ManifestInfo = {
      layersByTitle,
      fetchedAt: now,
    };
    manifestCache.set(tag, info);
    return info;
  } catch {
    return null;
  }
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    const pathname = url.pathname;

    // Handle OPTIONS (CORS preflight)
    if (request.method === 'OPTIONS') {
      return new Response(null, {
        status: 204,
        headers: CORS_HEADERS,
      });
    }

    // Only GET and HEAD are supported
    if (request.method !== 'GET' && request.method !== 'HEAD') {
      return new Response('Method Not Allowed', {
        status: 405,
        headers: CORS_HEADERS,
      });
    }

    // Astro's hashed assets, ahead of the dataset lookup so the site's own files never
    // fall through to pathToKey. Every filename under _astro/ carries a content hash
    // (Vite's <name>.<hash>.<ext> convention), so a changed file is always a new URL —
    // safe to cache immutably rather than revalidate.
    if (pathname.startsWith('/_astro/')) {
      const assetRes = await env.ASSETS.fetch(request);
      const headers = new Headers(assetRes.headers);
      headers.set('Cache-Control', 'public, max-age=31536000, immutable');
      return new Response(assetRes.body, { status: assetRes.status, headers });
    }

    // Unhashed site files (favicons, manifest) — same treatment as / itself: a little
    // caching, not immutable, since a filename swap without a content hash is how these get updated.
    if (SITE_ROOT_FILES.has(pathname)) {
      const assetRes = await env.ASSETS.fetch(request);
      const headers = new Headers(assetRes.headers);
      headers.set('Cache-Control', 'public, max-age=300');
      return new Response(assetRes.body, { status: assetRes.status, headers });
    }

    // Root endpoint: the site's homepage
    if (pathname === '/' || pathname === '') {
      const assetRes = await env.ASSETS.fetch(request);
      const headers = new Headers(assetRes.headers);
      headers.set('Cache-Control', 'public, max-age=300');
      return new Response(assetRes.body, { status: assetRes.status, headers });
    }

    // RASL: a blob by its CID alone, from whichever repository here holds it
    if (pathname.startsWith(RASL_PREFIX)) {
      return rasl(pathname.slice(RASL_PREFIX.length), url, env.BUCKET);
    }

    // OCI V2 Ping endpoint
    if (pathname === '/v2' || pathname === '/v2/') {
      const headers = new Headers(CORS_HEADERS);
      headers.set('Content-Type', 'application/json');
      return new Response('{}', { status: 200, headers });
    }

    // Schema endpoint: /schema/<file>
    const cleanPath = pathname.replace(/^\/+/, '');
    if (cleanPath.startsWith('schema/')) {
      const schemaFile = cleanPath.slice('schema/'.length);
      if (schemaFile in SCHEMAS) {
        const body = JSON.stringify(SCHEMAS[schemaFile], null, 2) + '\n';
        const headers = deriveHeaders(pathname);
        headers.set('Content-Length', new TextEncoder().encode(body).length.toString());
        if (request.method === 'HEAD') {
          return new Response(null, { status: 200, headers });
        }
        return new Response(body, { status: 200, headers });
      }
      return errorResponse(pathname);
    }

    const namedMatch = matchNamedPath(pathname);
    let key = pathToKey(pathname);
    let resolvedLayer: ManifestLayer | null = null;

    if (namedMatch) {
      const manifest = await getManifest(namedMatch.manifestTag, env.BUCKET);
      if (!manifest) {
        return errorResponse(pathname);
      }
      const layer = manifest.layersByTitle.get(namedMatch.filename);
      if (!layer) {
        return errorResponse(pathname);
      }
      resolvedLayer = layer;
      const hex = layer.digest.replace(/^sha256:/i, '').toLowerCase();
      key = `v2/ods-data/blobs/sha256/${hex}`;
    }

    // Range parsing: ignore multi-range requests and treat as unranged (full body 200)
    const rawRange = request.headers.get('range');
    const isMultiRange = rawRange ? rawRange.includes(',') : false;

    // Check if HEAD on manifest tag
    const isManifestTag = !resolvedLayer && pathname.includes('/manifests/') && !pathname.includes('sha256:');

    if (request.method === 'HEAD') {
      if (isManifestTag) {
        // Must hash body to set Docker-Content-Digest on HEAD
        const object = await env.BUCKET.get(key);
        if (!object) {
          return errorResponse(pathname);
        }
        const bodyBytes = await object.arrayBuffer();
        const digest = await sha256Hex(bodyBytes);
        const headers = deriveHeaders(pathname, object.httpEtag, digest);
        headers.set('Content-Length', object.size.toString());
        return new Response(null, { status: 200, headers });
      }

      const headObj = await env.BUCKET.head(key);
      if (!headObj) {
        return errorResponse(pathname);
      }
      const effectiveEtag = resolvedLayer ? resolvedLayer.digest : headObj.httpEtag;
      const effectiveDigest = resolvedLayer ? resolvedLayer.digest : undefined;
      const headers = deriveHeaders(pathname, effectiveEtag, effectiveDigest);
      headers.set('Content-Length', headObj.size.toString());
      return new Response(null, { status: 200, headers });
    }

    // Check If-None-Match helper
    const ifNoneMatch = request.headers.get('if-none-match');
    const checkIfNoneMatch = (etagToCheck?: string): boolean => {
      if (!ifNoneMatch || !etagToCheck) return false;
      const cleanEtag = etagToCheck.replace(/^"|"$/g, '');
      const clientEtag = ifNoneMatch.replace(/^"|"$/g, '');
      return cleanEtag === clientEtag || ifNoneMatch === '*';
    };

    if (!rawRange || isMultiRange) {
      const object = await env.BUCKET.get(key);
      if (!object) {
        return errorResponse(pathname);
      }

      const effectiveEtag = resolvedLayer ? resolvedLayer.digest : object.httpEtag;
      const effectiveDigest = resolvedLayer ? resolvedLayer.digest : undefined;

      // Check If-None-Match
      if (checkIfNoneMatch(effectiveEtag)) {
        const headers = deriveHeaders(pathname, effectiveEtag, effectiveDigest);
        return new Response(null, { status: 304, headers });
      }

      let computedDigest: string | undefined = effectiveDigest;
      let body: ReadableStream | ArrayBuffer = object.body;

      if (isManifestTag) {
        const bodyBytes = await object.arrayBuffer();
        computedDigest = await sha256Hex(bodyBytes);
        body = bodyBytes;
      }

      const headers = deriveHeaders(pathname, effectiveEtag, computedDigest);
      headers.set('Content-Length', object.size.toString());

      return new Response(body, {
        status: 200,
        headers,
      });
    }

    // Single range request: check head for 404 / 416 bounds first
    const headObj = await env.BUCKET.head(key);
    if (!headObj) {
      return errorResponse(pathname);
    }
    const headEtag = resolvedLayer ? resolvedLayer.digest : headObj.httpEtag;
    const headDigest = resolvedLayer ? resolvedLayer.digest : undefined;

    const rangeMatch = rawRange.match(/^bytes=(\d*)-(\d*)$/);
    if (rangeMatch) {
      const startStr = rangeMatch[1];
      const endStr = rangeMatch[2];
      let isUnsatisfiable = false;

      if (startStr !== '' && endStr !== '') {
        const start = parseInt(startStr, 10);
        const end = parseInt(endStr, 10);
        if (start >= headObj.size || start > end) {
          isUnsatisfiable = true;
        }
      } else if (startStr !== '') {
        const start = parseInt(startStr, 10);
        if (start >= headObj.size) {
          isUnsatisfiable = true;
        }
      } else if (endStr !== '') {
        const suffix = parseInt(endStr, 10);
        if (suffix === 0) {
          isUnsatisfiable = true;
        }
      }

      if (isUnsatisfiable) {
        const headers = deriveHeaders(pathname, headEtag, headDigest);
        headers.set('Content-Range', `bytes */${headObj.size}`);
        return new Response(null, {
          status: 416,
          headers,
        });
      }
    }

    let object: R2ObjectBody | null;
    try {
      object = await env.BUCKET.get(key, {
        range: request.headers,
      });
    } catch {
      object = null;
    }

    if (!object) {
      const headers = deriveHeaders(pathname, headEtag, headDigest);
      headers.set('Content-Range', `bytes */${headObj.size}`);
      return new Response(null, {
        status: 416,
        headers,
      });
    }

    const effectiveEtag = resolvedLayer ? resolvedLayer.digest : object.httpEtag;
    const effectiveDigest = resolvedLayer ? resolvedLayer.digest : undefined;

    // Check If-None-Match
    if (checkIfNoneMatch(effectiveEtag)) {
      const headers = deriveHeaders(pathname, effectiveEtag, effectiveDigest);
      return new Response(null, { status: 304, headers });
    }

    let computedDigest: string | undefined = effectiveDigest;
    if (isManifestTag) {
      const fullObj = await env.BUCKET.get(key);
      if (fullObj) {
        const bytes = await fullObj.arrayBuffer();
        computedDigest = await sha256Hex(bytes);
      }
    }

    const headers = deriveHeaders(pathname, effectiveEtag, computedDigest);

    if ('range' in object && object.range) {
      const offset = (object.range as { offset?: number }).offset ?? 0;
      const length = (object.range as { length?: number }).length ?? object.size;
      headers.set('Content-Range', `bytes ${offset}-${offset + length - 1}/${object.size}`);
      headers.set('Content-Length', length.toString());

      return new Response(object.body, {
        status: 206,
        headers,
      });
    }

    headers.set('Content-Length', object.size.toString());
    return new Response(object.body, {
      status: 200,
      headers,
    });
  },
};
