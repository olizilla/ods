import { describe, it, expect, beforeEach } from 'vitest';
import worker, { pathToKey, matchNamedPath, clearManifestCache, sha256Hex } from '../../src/index';
import { env } from 'cloudflare:test';
// The page is built from these figures, so it names this release's date.
import siteRelease from '../../../site/src/data/release.json';

describe('Router & Path-to-Key Mapping', () => {
  it('maps /releases.json to releases.json', () => {
    expect(pathToKey('/releases.json')).toBe('releases.json');
    expect(pathToKey('releases.json')).toBe('releases.json');
  });

  it('maps /releases.v2.json to releases.v2.json, never to a dataset file', () => {
    expect(pathToKey('/releases.v2.json')).toBe('releases.v2.json');
    expect(pathToKey('releases.v2.json')).toBe('releases.v2.json');
    expect(matchNamedPath('/releases.v2.json')).toBeNull();
    expect(matchNamedPath('/releases.json')).toBeNull();
  });

  it('maps blobs with sha256: to sha256/', () => {
    expect(
      pathToKey('/v2/ods-data/blobs/sha256:083525aae40231344be2fa3f14064ca2e455b0bcce9868d0e9051558ebbf5b0a')
    ).toBe('v2/ods-data/blobs/sha256/083525aae40231344be2fa3f14064ca2e455b0bcce9868d0e9051558ebbf5b0a');
  });

  it('maps manifests by tag directly', () => {
    expect(pathToKey('/v2/ods-data/manifests/2026-07-31_1.0.1')).toBe(
      'v2/ods-data/manifests/2026-07-31_1.0.1'
    );
    expect(pathToKey('/v2/ods-data/manifests/2026-07-31')).toBe(
      'v2/ods-data/manifests/2026-07-31'
    );
    expect(pathToKey('/v2/ods-data/manifests/latest')).toBe(
      'v2/ods-data/manifests/latest'
    );
  });

  it('maps manifests by digest to blobs/sha256/<hex>', () => {
    expect(
      pathToKey('/v2/ods-data/manifests/sha256:0f2a000000000000000000000000000000000000000000000000000000000000')
    ).toBe('v2/ods-data/blobs/sha256/0f2a000000000000000000000000000000000000000000000000000000000000');
  });

  it('maps friendly paths and latest paths untouched', () => {
    expect(pathToKey('/2026-07-31/1.0.1/orgs.parquet')).toBe(
      '2026-07-31/1.0.1/orgs.parquet'
    );
    expect(pathToKey('/latest/orgs.parquet')).toBe('latest/orgs.parquet');
  });

  it('preserves multi-segment repository names opaquely without parsing', () => {
    expect(
      pathToKey('/v2/homebrew/core/jq/blobs/sha256:1111111111111111111111111111111111111111111111111111111111111111')
    ).toBe('v2/homebrew/core/jq/blobs/sha256/1111111111111111111111111111111111111111111111111111111111111111');
  });

  it('serves GET /v2/ returning 200 and {} unauthenticated', async () => {
    const res = await worker.fetch(new Request('https://ods.fyi/v2/'), env);
    expect(res.status).toBe(200);
    expect(res.headers.get('content-type')).toContain('application/json');
    const body = await res.json();
    expect(body).toEqual({});
  });

  it('serves GET / as the site page', async () => {
    const res = await worker.fetch(new Request('https://ods.fyi/'), env);
    expect(res.status).toBe(200);
    expect(res.headers.get('content-type')).toContain('text/html');
    expect(res.headers.get('cache-control')).toBe('public, max-age=300');
    const text = await res.text();
    expect(text).toContain('ods.fyi');
    expect(text).toContain(siteRelease.release.date);
  });

  it.each(['*/*', 'text/html', 'facebookexternalhit/1.1', 'WhatsApp/2.24.1.78 A'])(
    'serves GET / as the site page regardless of Accept or User-Agent (%s)',
    async (headerValue) => {
      const res = await worker.fetch(
        new Request('https://ods.fyi/', { headers: { Accept: '*/*', 'User-Agent': headerValue } }),
        env
      );
      expect(res.status).toBe(200);
      expect(res.headers.get('content-type')).toContain('text/html');
      const text = await res.text();
      expect(text).toContain('property="og:image"');
    }
  );

  it('serves /_astro/ files through ASSETS, with their own type, ahead of the dataset lookup', async () => {
    // The hashed filename changes whenever the styles do, so read it from the page itself.
    const page = await worker.fetch(
      new Request('https://ods.fyi/', { headers: { Accept: 'text/html' } }),
      env
    );
    const href = (await page.text()).match(/href="(\/_astro\/[^"]+\.css)"/)?.[1];
    expect(href).toBeTruthy();
    const res = await worker.fetch(new Request(`https://ods.fyi${href}`), env);
    expect(res.status).toBe(200);
    expect(res.headers.get('cache-control')).toBe('public, max-age=31536000, immutable');
    expect(res.headers.get('content-type')).toContain('text/css');
  });

  it('serves the unhashed site icons through ASSETS instead of falling through to the dataset lookup', async () => {
    const res = await worker.fetch(new Request('https://ods.fyi/favicon-32.png'), env);
    expect(res.status).toBe(200);
    expect(res.headers.get('cache-control')).toBe('public, max-age=300');
    expect(res.headers.get('content-type')).toContain('image/png');
  });
});

describe('The release indexes: releases.v2.json, the live one, beside the frozen releases.json', () => {
  const v2 = '{"$schema":"https://ods.fyi/schema/releases.v2.json","releases":[]}';
  const v1 = '{"$schema":"https://ods.fyi/schema/releases.v1.json","releases":[]}';

  beforeEach(async () => {
    await env.BUCKET.put('releases.v2.json', new TextEncoder().encode(v2));
    await env.BUCKET.put('releases.json', new TextEncoder().encode(v1));
  });

  it('serves GET /releases.v2.json from R2 as uploaded, with application/json and no-cache', async () => {
    const res = await worker.fetch(new Request('https://ods.fyi/releases.v2.json'), env);
    expect(res.status).toBe(200);
    expect(res.headers.get('content-type')).toContain('application/json');
    expect(res.headers.get('cache-control')).toBe('no-cache');
    expect(await res.text()).toBe(v2);
  });

  it('still serves GET /releases.json as uploaded, for ods 0.2.3 and earlier', async () => {
    const res = await worker.fetch(new Request('https://ods.fyi/releases.json'), env);
    expect(res.status).toBe(200);
    expect(res.headers.get('cache-control')).toBe('no-cache');
    expect(await res.text()).toBe(v1);
  });

  it('serves /schema/releases.v2.json with application/schema+json and immutable cache-control', async () => {
    const res = await worker.fetch(new Request('https://ods.fyi/schema/releases.v2.json'), env);
    expect(res.status).toBe(200);
    expect(res.headers.get('content-type')).toBe('application/schema+json');
    expect(res.headers.get('cache-control')).toBe('public, max-age=31536000, immutable');
    const json = (await res.json()) as { $id: string; properties: { $schema: { const: string } } };
    expect(json.$id).toBe('https://ods.fyi/schema/releases.v2.json');
    expect(json.properties.$schema.const).toBe('https://ods.fyi/schema/releases.v2.json');
  });

  it('still serves /schema/releases.v1.json, unchanged', async () => {
    const res = await worker.fetch(new Request('https://ods.fyi/schema/releases.v1.json'), env);
    expect(res.status).toBe(200);
    const json = (await res.json()) as { $id: string };
    expect(json.$id).toBe('https://ods.fyi/schema/releases.v1.json');
  });
});

describe('Root convenience path still resolves through the latest manifest', () => {
  const sampleLayerBytes = new Uint8Array([1, 2, 3, 4]);
  let sampleLayerDigest: string;

  beforeEach(async () => {
    clearManifestCache();
    sampleLayerDigest = await sha256Hex(sampleLayerBytes);
    const sampleManifestBytes = new TextEncoder().encode(
      JSON.stringify({
        schemaVersion: 2,
        mediaType: 'application/vnd.oci.image.manifest.v1+json',
        config: {
          mediaType: 'application/vnd.oci.empty.v1+json',
          digest: 'sha256:44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a',
          size: 2,
        },
        layers: [
          {
            mediaType: 'application/vnd.apache.parquet',
            digest: `sha256:${sampleLayerDigest}`,
            size: sampleLayerBytes.length,
            annotations: {
              'org.opencontainers.image.title': 'orgs.parquet',
            },
          },
        ],
      })
    );
    await env.BUCKET.put('v2/ods-data/manifests/latest', sampleManifestBytes);
    await env.BUCKET.put(`v2/ods-data/blobs/sha256/${sampleLayerDigest}`, sampleLayerBytes);
  });

  it('serves GET /orgs.parquet through the latest manifest, unaffected by the site routes', async () => {
    const res = await worker.fetch(new Request('https://ods.fyi/orgs.parquet'), env);
    expect(res.status).toBe(200);
    expect(res.headers.get('content-type')).toBe('application/vnd.apache.parquet');
    const bytes = new Uint8Array(await res.arrayBuffer());
    expect(bytes).toEqual(sampleLayerBytes);
  });
});
