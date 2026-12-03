# Changelog

All notable changes to the `ods` tool will be documented in this file.

## [0.2.5] - 2026-12-03

Builds dataset 0.2.0.

### Fixed
- Builds TRUD's 2026-11-27 release, which adds the role RO331, "PCC Pharmacy". `ods make` refuses a role with no curated
  name in `data/role_names.json`.
- The dataset workflow makes its workspace before fetching an archive from TRUD, which `ods trud pull` needs.

## [0.2.4] - 2026-10-22

Builds dataset 0.2.0.

### Changed
- `ods pull` takes the newest dataset version this ods reads, names newer ones, and refuses a release it
  can't read. Below 1.0, a minor version counts as a major.
- The release index is `releases.v2.json`. `releases.json` stays as it is for ods 0.2.3 and earlier.

### Fixed
- Reading a dataset's metadata accepts fields a later dataset version leaves out.

## [0.2.3] - 2026-09-29

Builds dataset 0.2.0.

### Changed
- The zip dependency uses only the features ods needs (deflate), so it builds without cmake.

## [0.2.2] - 2026-09-29

Builds dataset 0.2.0.

### Fixed
- CI tags a dataset with its dataset version, not the tool's.

## [0.2.1] - 2026-09-29

Builds dataset 0.2.0.

### Fixed
- `ods pull` works with ghcr.io: it asks for OCI manifests and follows blob redirects.
- CI: the macOS witness logs in with oras and runs bash 5

### Added
- CI rehearsals run from any ref; `ods make release --rehearsal` skips only the tag check.

## [0.2.0] - 2026-09-29

Builds dataset 0.2.0.

### Added
- `ods trud list`, `ods trud pull` and `ods cite`.
- Every Parquet file carries its own provenance: licence, attribution and the TRUD release it came from.
- One `orgs` table from both of NHS's XML files, with `publication_date` on every row.
- Datasets are built in public CI, attested, and mirrored to ghcr.io.
- Known source issues, recorded in the release index and shown by `ods cite` and `ods pull`.

### Changed
- `find` and `role` show open organisations by default.
- The release index and `datapackage.json` share one vocabulary.

### Removed
- Top-level `ods diff` and `ods audit`; use `ods trud diff` and `ods trud audit`.

## [0.1.0] - 2026-08-27

### Added
- Initial release with TRUD fetching, Parquet compilation, OCI dataset packaging, and verification.
