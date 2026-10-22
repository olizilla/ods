import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import { Miniflare } from 'miniflare';
import esbuild from 'esbuild';
import path from 'node:path';
import fs from 'node:fs';
import os from 'node:os';
import { execFileSync, execSync } from 'node:child_process';
import crypto from 'node:crypto';

function walkDir(base: string, current: string = base): string[] {
  let results: string[] = [];
  const entries = fs.readdirSync(current, { withFileTypes: true });
  for (const entry of entries) {
    const full = path.join(current, entry.name);
    if (entry.isDirectory()) {
      results = results.concat(walkDir(base, full));
    } else if (entry.isFile()) {
      results.push(path.relative(base, full).replace(/\\/g, '/'));
    }
  }
  return results;
}

// The source every release index here lists releases of: the header data/releases.v2.json has.
// The dataset version this ods builds (data/datapackage.json), so a dataset bump needs no edit here.
const datasetVersion: string = JSON.parse(
  fs.readFileSync(path.resolve(__dirname, '../../../data/datapackage.json'), 'utf8'),
).version;

const indexSource = {
  title: 'NHS Organisation Data Service XML Data',
  path: 'https://isd.digital.nhs.uk/trud/users/guest/filters/0/categories/5/items/341/releases',
  signing_key_fingerprints: ['71ED5964BAE53E83556320A42BE59DADEE84BEB0'],
};

describe('End-to-End Worker & OCI Registry via Miniflare', () => {
  let mf: Miniflare;
  let serverUrl: string;
  let port: string;

  beforeAll(async () => {
    const buildResult = esbuild.buildSync({
      entryPoints: [path.resolve(__dirname, '../../src/index.ts')],
      bundle: true,
      format: 'esm',
      write: false,
      target: 'esnext',
    });
    const scriptContent = buildResult.outputFiles[0].text;

    mf = new Miniflare({
      modules: true,
      script: scriptContent,
      compatibilityDate: '2024-12-30',
      r2Buckets: ['BUCKET'],
      port: 8789,
    });
    const url = await mf.ready;
    serverUrl = url.origin;
    port = url.port;
  });

  afterAll(async () => {
    await mf.dispose();
  });

  it('Acceptance 1: Full round-trip seam test (ods make oci -> Miniflare R2 -> ods pull -> byte-identical)', async () => {
    const odsBin = path.resolve(__dirname, '../../../target/debug/ods');
    if (!fs.existsSync(odsBin)) {
      throw new Error(`ods binary not found at ${odsBin}. Run 'cargo build' first.`);
    }

    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'ods-e2e-seam-'));
    try {
      const fixtureDir = path.join(tmpDir, 'fixture');
      const trudDir = path.join(fixtureDir, 'trud');
      const distDir = path.join(tmpDir, 'dist');
      const workspaceDir = path.join(tmpDir, 'workspace');

      fs.mkdirSync(trudDir, { recursive: true });
      fs.mkdirSync(workspaceDir, { recursive: true });

      // 1. Build a real release from a TRUD-shaped zip, the way a user would: the Parquet files
      // carry the release's provenance in their `datapackage` metadata, and `ods make` writes
      // the `datapackage.json` view beside them. NOTES.md sits there too. Neither is ever a layer:
      // a dataset packs only its top-level *.parquet files.
      const zipPath = path.join(trudDir, 'hscorgrefdataxml_data_7.0.0_20260731000001.zip');
      const xmlFixture = path.resolve(__dirname, '../../../tests/fixtures/mock_hscorgrefdata.xml');
      const xmlCopy = path.join(tmpDir, 'HSCOrgRefData_Full_mock.xml');
      fs.copyFileSync(xmlFixture, xmlCopy);
      execSync(`zip -j -q -X "${zipPath}" "${xmlCopy}"`);
      const zipBytes = fs.readFileSync(zipPath);
      const zipHash = `sha256:${crypto.createHash('sha256').update(zipBytes).digest('hex')}`;

      // The index that vouches for the zip, so `ods make` embeds its provenance
      const buildIndexPath = path.join(tmpDir, 'build-index.json');
      fs.writeFileSync(
        buildIndexPath,
        JSON.stringify({
          $schema: 'https://ods.fyi/schema/releases.v2.json',
          name: 'ods-data',
          source: indexSource,
          mirrors: [],
          releases: [{ source: { version: '2026-07-31', hash: zipHash, bytes: zipBytes.length }, datasets: [] }],
        }),
      );
      execFileSync(odsBin, ['make', '--input', zipPath, '--output', fixtureDir, '--index', buildIndexPath], { stdio: 'pipe' });
      fs.writeFileSync(path.join(fixtureDir, 'NOTES.md'), '# Release Notes\nEnd-to-end seam test release notes.\n');
      expect(fs.existsSync(path.join(fixtureDir, 'datapackage.json'))).toBe(true);

      // 2. Pack the release into an OCI layout. `ods make release` records the ods that runs it, and
      // must be built from a clean, tagged commit, so it can't run under the binary a test just built.
      // scripts/mirror-to-ods-fyi.sh lays out these same bucket keys from a pushed OCI image, and
      // tests/mirror_to_ods_fyi_test.rs checks its keys against expected-keys.json. This stages the
      // same objects by hand: every blob, and the manifest under its three tags.
      execFileSync(odsBin, ['make', 'oci', '--input', fixtureDir], { stdio: 'pipe' });

      const blobsDir = path.join(fixtureDir, 'oci', 'blobs', 'sha256');
      const blobNames = fs.readdirSync(blobsDir);
      // Layers are symlinks into the release directory; the manifest and the fixed empty config
      // (`{}`) are both regular files, so pick the one that actually parses as a manifest (has
      // `layers`) rather than "the first regular file", which could just as easily be the config.
      const manifestName = blobNames.find((name) => {
        if (fs.lstatSync(path.join(blobsDir, name)).isSymbolicLink()) return false;
        try {
          return Array.isArray(JSON.parse(fs.readFileSync(path.join(blobsDir, name), 'utf-8')).layers);
        } catch {
          return false;
        }
      });
      expect(manifestName).toBeDefined();
      const manifestBytes = fs.readFileSync(path.join(blobsDir, manifestName!));
      const manifest = JSON.parse(fs.readFileSync(path.join(blobsDir, manifestName!), 'utf-8'));
      const manifestDigest = crypto.createHash('sha256').update(manifestBytes).digest('hex');
      const datasetFilesize = manifest.layers.reduce((sum: number, layer: { size: number }) => sum + layer.size, 0);

      for (const name of blobNames) {
        const dst = path.join(distDir, 'v2', 'ods-data', 'blobs', 'sha256', name);
        fs.mkdirSync(path.dirname(dst), { recursive: true });
        fs.writeFileSync(dst, fs.readFileSync(path.join(blobsDir, name)));
      }
      const manifestsDir = path.join(distDir, 'v2', 'ods-data', 'manifests');
      fs.mkdirSync(manifestsDir, { recursive: true });
      for (const tag of [`2026-07-31_${datasetVersion}`, '2026-07-31', 'latest']) {
        fs.writeFileSync(path.join(manifestsDir, tag), manifestBytes);
      }

      // 3. The release index row for this dataset, as `ods make release` writes it
      const releasesJson = {
        $schema: 'https://ods.fyi/schema/releases.v2.json',
        name: 'ods-data',
        source: indexSource,
        mirrors: [{ url: `${serverUrl}/v2/ods-data` }],
        releases: [
          {
            source: { version: '2026-07-31', hash: zipHash, bytes: zipBytes.length },
            datasets: [
              {
                version: `2026-07-31_${datasetVersion}`,
                manifest_digest: `sha256:${manifestDigest}`,
                bytes: datasetFilesize,
                tool_version: '0.1.0',
                tool_git_sha: '0123456789abcdef0123456789abcdef01234567',
              },
            ],
          },
        ],
      };

      expect(fs.existsSync(distDir)).toBe(true);

      // 4. Load every single object from dist/ into in-process Miniflare R2
      const bucket = await mf.getR2Bucket('BUCKET');
      const distKeys = walkDir(distDir);
      // Only the four Parquet files are layers (NOTES.md and datapackage.json are never packed),
      // so blobsDir holds 4 layer symlinks plus the real manifest and empty-config blobs: 6
      // files, plus the 3 manifest tags.
      expect(distKeys.length).toBe(9);

      for (const relKey of distKeys) {
        const filePath = path.join(distDir, relKey);
        const fileContent = new Uint8Array(fs.readFileSync(filePath));
        await bucket.put(relKey, fileContent);
      }

      await bucket.put('releases.v2.json', new TextEncoder().encode(JSON.stringify(releasesJson, null, 2)));

      // 5. Run ods pull from the Miniflare server
      execFileSync(odsBin, ['pull', '2026-07-31', '--verbose', '--no-progress'], {
        cwd: workspaceDir,
        env: {
          ...process.env,
          ODS_RELEASE_INDEX_URL: `${serverUrl}/releases.v2.json`,
        },
        stdio: 'pipe',
      });

      // 6. Assert pulled release directory is byte-identical to source release directory
      const pulledDir = path.join(workspaceDir, 'ods_data', 'releases', '2026-07-31');
      expect(fs.existsSync(pulledDir)).toBe(true);

      // The Parquet layers arrive byte-identical, and the pull writes the same datapackage.json
      // view the build did. It stores no manifest: the files carry their own provenance.
      const filesToVerify = ['orgs.parquet', 'relationships.parquet', 'roles.parquet', 'successions.parquet', 'datapackage.json'];
      for (const file of filesToVerify) {
        const sourceBytes = fs.readFileSync(path.join(fixtureDir, file));
        const pulledBytes = fs.readFileSync(path.join(pulledDir, file));
        expect(pulledBytes).toEqual(sourceBytes);
      }
      expect(fs.existsSync(path.join(pulledDir, 'NOTES.md'))).toBe(false);
      expect(fs.existsSync(path.join(pulledDir, 'oci'))).toBe(false);
      expect(fs.existsSync(path.join(pulledDir, '_release.json'))).toBe(false);
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it('Acceptance 10: /latest/ actually moves when a new release is published', async () => {
    const bucket = await mf.getR2Bucket('BUCKET');

    const publishRelease = async (orgsBytes: Uint8Array) => {
      const orgsDigest = crypto.createHash('sha256').update(orgsBytes).digest('hex');
      await bucket.put(`v2/ods-data/blobs/sha256/${orgsDigest}`, orgsBytes);

      const manifestObj = {
        schemaVersion: 2,
        mediaType: 'application/vnd.oci.image.manifest.v1+json',
        config: { digest: 'sha256:dummyconfig', size: 10 },
        layers: [
          {
            mediaType: 'application/vnd.apache.parquet',
            digest: `sha256:${orgsDigest}`,
            size: orgsBytes.length,
            annotations: {
              'org.opencontainers.image.title': 'orgs.parquet',
            },
          },
        ],
      };
      const manifestBytes = new TextEncoder().encode(JSON.stringify(manifestObj));
      await bucket.put('v2/ods-data/manifests/latest', manifestBytes);
    };

    // Initial release
    const v1Bytes = new Uint8Array([10, 20, 30]);
    await publishRelease(v1Bytes);

    const res1 = await mf.dispatchFetch(`${serverUrl}/latest/orgs.parquet`);
    expect(res1.status).toBe(200);
    const body1 = new Uint8Array(await res1.arrayBuffer());
    expect(body1).toEqual(v1Bytes);

    // Wait for in-worker manifest cache TTL to expire
    await new Promise((resolve) => setTimeout(resolve, 1100));

    // Newer release overwrites /latest/
    const v2Bytes = new Uint8Array([40, 50, 60, 70]);
    await publishRelease(v2Bytes);

    const res2 = await mf.dispatchFetch(`${serverUrl}/latest/orgs.parquet`);
    expect(res2.status).toBe(200);
    const body2 = new Uint8Array(await res2.arrayBuffer());
    expect(body2).toEqual(v2Bytes);
  });

  it('Acceptance 11: Frontier release resolution through /releases.v2.json', async () => {
    const bucket = await mf.getR2Bucket('BUCKET');

    // Frontier release newer than baked index
    const frontierIndex = {
      $schema: 'https://ods.fyi/schema/releases.v2.json',
      name: 'ods-data',
      source: indexSource,
      mirrors: [{ url: `${serverUrl}/v2/ods-data` }],
      releases: [
        {
          source: {
            version: '2027-01-31',
            hash: 'sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef',
            bytes: 38000000,
          },
          datasets: [
            {
              version: '2027-01-31_2.0.0',
              manifest_digest: 'sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef',
            },
          ],
        },
      ],
    };
    await bucket.put('releases.v2.json', new TextEncoder().encode(JSON.stringify(frontierIndex)));

    const res = await mf.dispatchFetch(`${serverUrl}/releases.v2.json`);
    expect(res.status).toBe(200);
    expect(res.headers.get('cache-control')).toBe('no-cache');
    const indexData = (await res.json()) as typeof frontierIndex;
    expect(indexData.releases[0].source.version).toBe('2027-01-31');
  });

  it('Acceptance 21: <name> stays opaque for multi-segment names', async () => {
    const bucket = await mf.getR2Bucket('BUCKET');
    const blobData = new Uint8Array([99, 88, 77]);
    const hex = '3333333333333333333333333333333333333333333333333333333333333333';

    await bucket.put(`v2/some/nested/pkg/blobs/sha256/${hex}`, blobData);

    const res = await mf.dispatchFetch(`${serverUrl}/v2/some/nested/pkg/blobs/sha256:${hex}`);
    expect(res.status).toBe(200);
    expect(res.headers.get('content-type')).toBe('application/octet-stream');
    expect(res.headers.get('docker-content-digest')).toBe(`sha256:${hex}`);
    const bytes = new Uint8Array(await res.arrayBuffer());
    expect(bytes).toEqual(blobData);
  });
});
