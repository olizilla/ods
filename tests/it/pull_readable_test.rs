//! R8: `ods pull` takes the newest dataset version this ods reads, where below 1.0 the minor is
//! the major, names the newer ones, and refuses a requested release it can't read.

use crate::common;

use common::make_v1_index;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const SHA_2026_09_25: &str = "8151248DDC290F3AFFDABAE22D88E0BBD118947D948AB7BDD37E74088CFBA933";
const SHA_2026_10_23: &str = "ABDD194B1569D5FF3CDD81D618847F05642BD43C5B15D6CD43D8289B7466D801";
const DIGEST_2026_09_25_0_3_0: &str = "sha256:3030000000000000000000000000000000000000000000000000000000000925";
const DIGEST_2026_10_23_0_3_0: &str = "sha256:3030000000000000000000000000000000000000000000000000000000001023";

/// A workspace in `tmp/ods_data` holding 2026-09-25 at dataset 0.2.0, as `ods pull` installs it,
/// and `tmp/index.json`: its newest release, 2026-10-23, has only dataset 0.3.0, and its
/// 2026-09-25 has 0.2.0 and 0.3.0. The index's one mirror answers nothing, so a pull that chose a
/// 0.3.0 dataset fails. Returns the index's path.
fn workspace_and_index_with_newer_datasets(tmp: &Path) -> PathBuf {
    let ws = tmp.join("ods_data");
    let rel = ws.join("releases").join("2026-09-25");
    fs::create_dir_all(&rel).unwrap();
    common::write_fixture_parquet(&rel.join("orgs.parquet"), "2026-09-25", SHA_2026_09_25, "0.2.0", "orgs for 2026-09-25");
    let (manifest, _) = ods::commands::make_oci::build_manifest_from_dir(&rel).unwrap();
    let digest = manifest.digest().unwrap();

    let mut index = make_v1_index(&[
        ("2026-10-23", SHA_2026_10_23, 38_200_000, &[("0.3.0", DIGEST_2026_10_23_0_3_0)]),
        (
            "2026-09-25",
            SHA_2026_09_25,
            38_138_574,
            &[("0.2.0", &digest), ("0.3.0", DIGEST_2026_09_25_0_3_0)],
        ),
    ]);
    index.mirrors = vec![ods::index::MirrorEntry { url: "http://127.0.0.1:9/v2/ods-data".to_string() }];
    let bytes = serde_json::to_vec_pretty(&index).unwrap();
    ods::index::OdsReleaseIndex::save_to_workspace_bytes(&bytes, &ws).unwrap();
    let path = tmp.join("index.json");
    fs::write(&path, &bytes).unwrap();
    path
}

/// Runs `ods <args> --index <index>` in `dir`: its exit code, stdout and stderr.
fn ods_with_index(dir: &Path, index: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = common::ods_cmd()
        .current_dir(dir)
        .args(args)
        .args(["--index", index.to_str().unwrap()])
        .output()
        .expect("run ods");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

// A plain `ods pull` passes over a newer release published only at a dataset version this ods
// doesn't read, saying so before the progress rows, and installs the newest release it reads.
#[test]
fn test_pull_skips_dataset_newer_than_it_reads() {
    let tmp = TempDir::new().unwrap();
    let index = workspace_and_index_with_newer_datasets(tmp.path());

    let (code, _, stderr) = ods_with_index(tmp.path(), &index, &["pull"]);

    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        stderr.starts_with(
            "! 2026-10-23 is only published as dataset 0.3.0, which needs a newer ods: brew upgrade olizilla/tap/ods\n  Pulling 2026-09-25 instead\n  2026-09-25 "
        ),
        "the passed-over release is named first, got:\n{stderr}"
    );
    assert!(stderr.contains("  dataset       ods-data/2026-09-25_0.2.0\n"), "{stderr}");
    assert!(
        stderr.ends_with("current → releases/2026-09-25\n* 2026-09-25 is also published as dataset 0.3.0, which needs a newer ods\n"),
        "the newer dataset of the pulled release is named after its block, got:\n{stderr}"
    );
}

// Naming a release that has a dataset this ods reads and a newer one installs the one it reads.
#[test]
fn test_pull_of_a_release_with_a_newer_dataset_takes_the_one_it_reads() {
    let tmp = TempDir::new().unwrap();
    let index = workspace_and_index_with_newer_datasets(tmp.path());

    let (code, _, stderr) = ods_with_index(tmp.path(), &index, &["pull", "2026-09-25"]);

    assert_eq!(code, Some(0), "{stderr}");
    assert!(stderr.starts_with("  2026-09-25 "), "nothing is passed over, got:\n{stderr}");
    assert!(stderr.contains("  dataset       ods-data/2026-09-25_0.2.0\n"), "{stderr}");
    assert!(
        stderr.ends_with("* 2026-09-25 is also published as dataset 0.3.0, which needs a newer ods\n"),
        "{stderr}"
    );
}

// A requested release whose datasets are all newer than this ods reads is refused, naming the
// upgrade and the way to an earlier release, and nothing is installed.
#[test]
fn test_pull_refuses_release_only_newer_than_it_reads() {
    let tmp = TempDir::new().unwrap();
    let index = workspace_and_index_with_newer_datasets(tmp.path());

    let (code, _, stderr) = ods_with_index(tmp.path(), &index, &["pull", "2026-10-23"]);

    assert_eq!(code, Some(1), "{stderr}");
    assert_eq!(
        stderr,
        "✖ 2026-10-23 is only published as dataset 0.3.0, which needs a newer ods\n  Upgrade: brew upgrade olizilla/tap/ods\n  Or pull an earlier release: ods pull --list\n"
    );
    assert!(!tmp.path().join("ods_data/releases/2026-10-23").exists());
}

// `--all` pulls each release's newest dataset this ods reads, and names the releases it passed
// over after the summary.
#[test]
fn test_pull_all_passes_over_releases_newer_than_it_reads() {
    let tmp = TempDir::new().unwrap();
    let index = workspace_and_index_with_newer_datasets(tmp.path());

    let (code, _, stderr) = ods_with_index(tmp.path(), &index, &["pull", "--all"]);

    assert_eq!(code, Some(0), "{stderr}");
    assert!(stderr.starts_with("1 cached · 0 to pull · "), "only 2026-09-25 at 0.2.0 is planned, got:\n{stderr}");
    assert!(
        stderr.ends_with(
            "  linked        current → releases/2026-09-25\n* 2026-10-23 is only published as dataset 0.3.0, which needs a newer ods\n"
        ),
        "{stderr}"
    );
}

// `--list` gives each dataset newer than this ods reads the status `needs a newer ods`.
#[test]
fn test_pull_list_says_a_dataset_newer_than_it_reads_needs_a_newer_ods() {
    let tmp = TempDir::new().unwrap();
    let index = workspace_and_index_with_newer_datasets(tmp.path());

    let (code, stdout, stderr) = ods_with_index(tmp.path(), &index, &["pull", "--list"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(
        stdout,
        "Available ODS dataset releases:\n\n  ○ 2026-10-23  v0.3.0   needs a newer ods\n  ○ 2026-09-25  v0.2.0   local\n  ○ 2026-09-25  v0.3.0   needs a newer ods\n"
    );

    let (code, stdout, stderr) = ods_with_index(tmp.path(), &index, &["pull", "--list", "--format", "json"]);
    assert_eq!(code, Some(0), "{stderr}");
    let items: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON");
    let statuses: Vec<(&str, &str)> = items
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["version"].as_str().unwrap(), i["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        statuses,
        [
            ("2026-10-23_0.3.0", "needs a newer ods"),
            ("2026-09-25_0.2.0", "local"),
            ("2026-09-25_0.3.0", "needs a newer ods"),
        ]
    );
}
