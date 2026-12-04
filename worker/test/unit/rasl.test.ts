import { describe, it, expect, beforeEach } from 'vitest';
import worker, { clearManifestCache, clearRepositoryCache, raslDigest, sha256Hex } from '../../src/index';
import { env } from 'cloudflare:test';

// A raw-codec DASL CID from a SHA-256 hex digest: CIDv1, codec 0x55, SHA-256 (0x12, 32 bytes), base32 with a "b" prefix.
function cidOf(hex: string): string {
  const bytes = [0x01, 0x55, 0x12, 0x20, ...hex.match(/../g)!.map((h) => parseInt(h, 16))];
  const alphabet = 'abcdefghijklmnopqrstuvwxyz234567';
  let bits = 0;
  let value = 0;
  let out = 'b';
  for (const b of bytes) {
    value = (value << 8) | b;
    bits += 8;
    while (bits >= 5) {
      out += alphabet[(value >>> (bits - 5)) & 31];
      bits -= 5;
    }
  }
  return bits ? out + alphabet[(value << (5 - bits)) & 31] : out;
}

const get = (path: string, method = 'GET') => worker.fetch(new Request(`https://ods.fyi${path}`, { method }), env);

describe('RASL: a blob by its CID', () => {
  let layerHex: string;
  let nestedHex: string;
  let manifestHex: string;
  const layerBytes = new Uint8Array([1, 2, 3, 4]);

  beforeEach(async () => {
    clearManifestCache();
    clearRepositoryCache();
    layerHex = await sha256Hex(layerBytes);
    await env.BUCKET.put(`v2/ods-data/blobs/sha256/${layerHex}`, layerBytes);
    const manifest = new TextEncoder().encode(JSON.stringify({ schemaVersion: 2, layers: [{ digest: `sha256:${layerHex}`, size: 4 }] }));
    manifestHex = await sha256Hex(manifest);
    await env.BUCKET.put(`v2/ods-data/blobs/sha256/${manifestHex}`, manifest);
    await env.BUCKET.put('v2/ods-data/manifests/latest', manifest);
    const nested = new Uint8Array([9, 9, 9]);
    nestedHex = await sha256Hex(nested);
    await env.BUCKET.put(`v2/parq-nhs/postcodes/blobs/sha256/${nestedHex}`, nested);
  });

  it('reads the digest of a raw-codec CID, and nothing else', () => {
    // orgs.parquet of ods-data 2026-09-25: its OCI digest, and the same bytes' CID
    expect(raslDigest('bafkreibm3hejesvudgcfyxyue2mxv6hkx2wjzflz23qjzpythagsdatgke')).toBe(
      '2cd9c8924ab419845c5f1426997af8eabeac9c9579d6e09cbf13380d21826651',
    );
    expect(raslDigest(cidOf(layerHex))).toBe(layerHex);
    expect(raslDigest('bafyreibm3hejesvudgcfyxyue2mxv6hkx2wjzflz23qjzpythagsdatgke')).toBeNull(); // DRISL codec, not raw
    expect(raslDigest('BAFKREIBM3HEJESVUDGCFYXYUE2MXV6HKX2WJZFLZ23QJZPYTHAGSDATGKE')).toBeNull();
    expect(raslDigest('QmYwAPJzv5CZsnA625s3Xf2nemtYgPpHdWEz79ojWnPbdG')).toBeNull();
    expect(raslDigest('bafkrei')).toBeNull();
  });

  it('redirects to the blob in the repository that holds it, with CORS', async () => {
    const res = await get(`/.well-known/rasl/${cidOf(layerHex)}`);
    expect(res.status).toBe(307);
    expect(res.headers.get('Location')).toBe(`https://ods.fyi/v2/ods-data/blobs/sha256:${layerHex}`);
    expect(res.headers.get('Access-Control-Allow-Origin')).toBe('*');
    expect(res.headers.get('Cache-Control')).toBe('public, max-age=86400');
  });

  it('finds a blob in a nested repository', async () => {
    const res = await get(`/.well-known/rasl/${cidOf(nestedHex)}`);
    expect(res.status).toBe(307);
    expect(res.headers.get('Location')).toBe(`https://ods.fyi/v2/parq-nhs/postcodes/blobs/sha256:${nestedHex}`);
  });

  it('serves a release manifest by its CID, as the index names it by digest', async () => {
    const res = await get(`/.well-known/rasl/${cidOf(manifestHex)}`);
    expect(res.status).toBe(307);
    expect(res.headers.get('Location')).toBe(`https://ods.fyi/v2/ods-data/blobs/sha256:${manifestHex}`);
  });

  it('answers HEAD the same way', async () => {
    const res = await get(`/.well-known/rasl/${cidOf(layerHex)}`, 'HEAD');
    expect(res.status).toBe(307);
  });

  it('leads to the bytes the CID names', async () => {
    const redirect = await get(`/.well-known/rasl/${cidOf(layerHex)}`);
    const res = await worker.fetch(new Request(redirect.headers.get('Location')!), env);
    expect(res.status).toBe(200);
    const bytes = new Uint8Array(await res.arrayBuffer());
    expect(await sha256Hex(bytes)).toBe(layerHex);
  });

  it('is a 404 for a CID nothing here holds, and a 400 for what is not a CID', async () => {
    const missing = await get(`/.well-known/rasl/${cidOf('00'.repeat(32))}`);
    expect(missing.status).toBe(404);
    expect(missing.headers.get('Access-Control-Allow-Origin')).toBe('*');
    const invalid = await get('/.well-known/rasl/not-a-cid');
    expect(invalid.status).toBe(400);
  });
});
