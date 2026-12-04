## Fetching by CID (RASL)
 
ods.fyi serves every blob it holds, tables and manifests, by its CID alone, as
[RASL](https://dasl.ing/rasl.html) has it: `https://ods.fyi/.well-known/rasl/<cid>` is a 307 to the blob's
`/v2/<repository>/blobs/sha256:<hex>` URL, whichever repository holds it. A blob's CID is its OCI digest
written another way: a raw-codec [DASL CID](https://dasl.ing/cid.html) (CIDv1, codec `0x55`, SHA-256) wraps
the same 32 bytes, so the CIDs of a release need nothing but the digests the release index already lists.
The 2026-09-25 dataset's manifest and its `orgs.parquet`:
 
```shell
# sha256:0a43d08674948d678b2412b1303dd5bd27c3dcc52803f30f894d9a24edacaff0, the manifest
curl -L https://ods.fyi/.well-known/rasl/bafkreiakipiim5eurvtywjasweyd3vn5e7b5zrjiapzq7ckntiso3lfp6a
 
# sha256:2cd9c8924ab419845c5f1426997af8eabeac9c9579d6e09cbf13380d21826651, orgs.parquet
curl -L -o orgs.parquet https://ods.fyi/.well-known/rasl/bafkreibm3hejesvudgcfyxyue2mxv6hkx2wjzflz23qjzpythagsdatgke
```
 
So `rasl://bafkreiakipiim5eurvtywjasweyd3vn5e7b5zrjiapzq7ckntiso3lfp6a/?hint=ods.fyi` names the release, and
any RASL client can fetch it, then each table by the CID of its layer digest. As with any content-addressed
fetch, the client checks the bytes against the CID: the hint is only where to look.