use crate::common;

use common::create_mock_trud_zip;
use ods::commands::{parquet, find, diff};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

#[test]
fn test_workspace_full_lifecycle() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    // 1. Initialise workspace with parquet export
    let workspace_dir = root.join("ods_data");
    fs::create_dir_all(&workspace_dir).unwrap();

    let release_1_dir = workspace_dir.join("releases").join("2026-05-29");
    fs::create_dir_all(&release_1_dir).unwrap();

    let zip1 = create_mock_trud_zip(root, "hscorgrefdataxml_data_7.0.0_20260529000001.zip");

    // Export fixture XML directly into workspace release 1
    parquet::run(parquet::Args {
        input: Some(zip1),
        output: Some(release_1_dir.clone()), force: true, ..Default::default() })
    .expect("parquet run into release 1 should succeed");

    let ws = ods::workspace::Workspace::open_or_create(Some(&workspace_dir)).unwrap();
    ws.set_active("2026-05-29").unwrap();

    // Verify release 1 active status
    let (active_date, active_path) = ws.active_release().unwrap();
    assert_eq!(active_date, "2026-05-29");
    assert!(active_path.join("orgs.parquet").exists());

    // 2. Export release 2 (simulating a new monthly TRUD release)
    let release_2_dir = workspace_dir.join("releases").join("2026-06-26");
    fs::create_dir_all(&release_2_dir).unwrap();

    let zip2 = create_mock_trud_zip(root, "hscorgrefdataxml_data_7.0.0_20260626000001.zip");

    parquet::run(parquet::Args {
        input: Some(zip2),
        output: Some(release_2_dir.clone()), force: true, ..Default::default() })
    .expect("parquet run into release 2 should succeed");

    ws.set_active("2026-06-26").unwrap();

    // 3. Test release switching
    ws.set_active("2026-05-29").unwrap();

    let (switched_date, _) = ws.active_release().unwrap();
    assert_eq!(switched_date, "2026-05-29");

    // 4. Test auto-discovery by `ods find`
    let discovered_parquet = ws.parquet_dir().unwrap();
    assert!(discovered_parquet.join("orgs.parquet").exists());

    let mut find_out = Vec::new();
    find::run_with_writer(
        find::Args {
            query: Some("Mock".to_string()),
            code: Vec::new(),
            location: Vec::new(),
            role: Vec::new(),
            all: false,
            verbose: false,
            sort: Some(find::SortBy::Code),
            format: find::OutputFormat::Json,
            input: Some(discovered_parquet.clone()),
            ..Default::default()
        },
        &mut find_out,
        &discovered_parquet,
    )
    .expect("find run should succeed");
    assert!(String::from_utf8(find_out).unwrap().contains("Mock GP Practice"));

    // 5. Test rolling release diff
    diff::run(diff::Args {
        old: Some(release_1_dir),
        new: Some(release_2_dir),
        format: "summary".to_string(),
        role: None,
        verbose: false,
        only_active: false,
        output: None,
    })
    .expect("diff should succeed across rolling releases");
}

#[test]
fn test_parquet_handles_trud_zip_input() {
    let tmp = TempDir::new().unwrap();
    let zip_path = create_mock_trud_zip(tmp.path(), "hscorgrefdataxml_data_7.0.0_20260731000001.zip");
    let out_dir = tmp.path().join("output_parquet");

    // Run `ods parquet` directly with ZIP input
    parquet::run(parquet::Args {
        input: Some(zip_path),
        output: Some(out_dir.clone()), force: true, ..Default::default() })
    .expect("ods parquet should successfully handle TRUD zip archive input");

    assert!(out_dir.join("orgs.parquet").exists());
    assert!(out_dir.join("roles.parquet").exists());
    assert!(out_dir.join("relationships.parquet").exists());
}

#[test]
fn test_prepare_release_dir_does_not_create_markdown_dir() {
    let tmp = TempDir::new().unwrap();
    let workspace_dir = tmp.path().join("ods_data");
    fs::create_dir_all(&workspace_dir).unwrap();

    let ws = ods::workspace::Workspace::open_or_create(Some(&workspace_dir)).unwrap();
    let release_dir = ws.prepare_release("2026-07-31").unwrap();
    assert!(release_dir.join("trud").exists(), "trud directory must be created");
    assert!(!release_dir.join("markdown").exists(), "markdown directory must NOT be created unconditionally");
}


#[test]
fn test_tightened_workspace_discovery_rules() {
    let tmp = TempDir::new().unwrap();

    // 1. Explicit wins. No further checks (even if path looks like or sits under a releases folder).
    let explicit_root = PathBuf::from("/custom/path/ws");
    assert_eq!(
        ods::workspace::find_workspace_root_from(tmp.path(), Some(&explicit_root)).unwrap(),
        Some(explicit_root)
    );

    let explicit_with_releases_parent = PathBuf::from("/foo/releases/ws");
    assert_eq!(
        ods::workspace::find_workspace_root_from(tmp.path(), Some(&explicit_with_releases_parent)).unwrap(),
        Some(explicit_with_releases_parent),
        "Explicit path must not be second-guessed"
    );

    // 2. start is root when start/_releases.json validates
    let ws = tmp.path().join("my-ws");
    fs::create_dir_all(&ws).unwrap();
    fs::write(ws.join("_releases.json"), common::baked_fixture_bytes()).unwrap();

    assert_eq!(
        ods::workspace::find_workspace_root_from(&ws, None).unwrap(),
        Some(ws.clone()),
        "start must be recognized as root when _releases.json validates"
    );

    // 3. start is a release dir: discovery ascends to enclosing workspace root with _releases.json
    let rel_dir = ws.join("releases").join("2026-07-31");
    fs::create_dir_all(&rel_dir).unwrap();
ods::provenance::write_trud_archive_package(
        &rel_dir,
        "2026-07-31",
        "hscorgrefdataxml_data_7.0.0_20260731000001.zip",
        "8151248DDC290F3AFFDABAE22D88E0BBD118947D948AB7BDD37E74088CFBA933",
        37_983_173,
        &[],
    )
    .unwrap();

    assert_eq!(
        ods::workspace::find_workspace_root_from(&rel_dir, None).unwrap(),
        Some(ws.clone()),
        "release dir with a TRUD archive package must resolve to enclosing workspace root"
    );

    let ws_obj = ods::workspace::Workspace::open_or_create(Some(&ws)).unwrap();
    ws_obj.set_active("2026-07-31").unwrap();
    let current_path = ws.join("current");
    assert_eq!(
        ods::workspace::find_workspace_root_from(&current_path, None).unwrap(),
        Some(ws.clone()),
        "current pointer must resolve to enclosing workspace root"
    );

    // 4. No walking up from anywhere else. A directory below a workspace root that the
    // workspace doesn't define is not inside it.
    let deep_child = ws.join("subdir").join("nested").join("deep");
    fs::create_dir_all(&deep_child).unwrap();
    assert_eq!(
        ods::workspace::find_workspace_root_from(&deep_child, None).unwrap(),
        None,
        "a directory the workspace doesn't define must not walk up to the workspace"
    );

    // 4b. An ancestor's ods_data is not reached from below the ancestor
    let repo_dir = tmp.path().join("my-repo");
    let repo_ods_data = repo_dir.join("ods_data");
    fs::create_dir_all(&repo_ods_data).unwrap();
    fs::write(repo_ods_data.join("_releases.json"), common::baked_fixture_bytes()).unwrap();
    let repo_child = repo_dir.join("src").join("commands");
    fs::create_dir_all(&repo_child).unwrap();

    assert_eq!(
        ods::workspace::find_workspace_root_from(&repo_dir, None).unwrap(),
        Some(repo_ods_data.clone()),
        "the directory holding ods_data finds it"
    );
    assert_eq!(
        ods::workspace::find_workspace_root_from(&repo_child, None).unwrap(),
        None,
        "a child of the directory holding ods_data must not reach it"
    );
    let repo_tmp = repo_dir.join("tmp");
    fs::create_dir_all(&repo_tmp).unwrap();
    assert_eq!(
        ods::workspace::find_workspace_root_from(&repo_tmp, None).unwrap(),
        None,
        "a directory made inside the project must not reach the project's ods_data"
    );
}

/// A workspace `root/ods_data` holding release `2026-07-31` (with a TRUD archive package), and
/// `root/tmp` beside it.
fn workspace_with_a_release_and_a_sibling() -> (TempDir, PathBuf, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().to_path_buf();
    let ws = root.join("ods_data");
    fs::create_dir_all(root.join("tmp")).unwrap();
    let rel_dir = ws.join("releases").join("2026-07-31");
    fs::create_dir_all(rel_dir.join("trud").join("oci").join("blobs").join("sha256")).unwrap();
    fs::write(ws.join("_releases.json"), common::baked_fixture_bytes()).unwrap();
    (tmp, root, ws)
}

#[test]
fn test_discovery_from_the_directory_holding_ods_data() {
    let (_tmp, root, ws) = workspace_with_a_release_and_a_sibling();
    assert_eq!(ods::workspace::find_workspace_root_from(&root, None).unwrap(), Some(ws.clone()));
    assert_eq!(
        ods::workspace::find_workspace_root_from(&ws, None).unwrap(),
        Some(ws),
        "a workspace root is its own root"
    );
}

#[test]
fn test_discovery_from_the_paths_a_workspace_defines() {
    let (_tmp, _root, ws) = workspace_with_a_release_and_a_sibling();
    let release = ws.join("releases").join("2026-07-31");
    for dir in [
        ws.join("releases"),
        release.clone(),
        release.join("trud"),
        release.join("trud").join("oci"),
        release.join("trud").join("oci").join("blobs").join("sha256"),
    ] {
        assert_eq!(
            ods::workspace::find_workspace_root_from(&dir, None).unwrap(),
            Some(ws.clone()),
            "{} is inside the workspace at a path it defines",
            dir.display()
        );
    }
}

#[test]
fn test_discovery_from_anywhere_else_finds_no_workspace() {
    let (_tmp, root, ws) = workspace_with_a_release_and_a_sibling();
    let release = ws.join("releases").join("2026-07-31");
    let not_defined = release.join("scratch");
    let not_a_date = ws.join("releases").join("candidate");
    let beside_oci = release.join("trud").join("other");
    for dir in [root.join("tmp"), not_defined.clone(), not_a_date.clone(), beside_oci.clone()] {
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            ods::workspace::find_workspace_root_from(&dir, None).unwrap(),
            None,
            "{} is not at a path the workspace defines",
            dir.display()
        );
    }
}

fn run_ods_in(dir: &Path, args: &[&str]) -> std::process::Output {
    common::ods_cmd().current_dir(dir).args(args).output().expect("run ods")
}

#[test]
fn test_find_from_a_directory_beside_ods_data_refuses() {
    let (_tmp, root, _ws) = workspace_with_a_release_and_a_sibling();
    let output = run_ods_in(&root.join("tmp"), &["find", "--code", "RJY12"]);
    assert!(!output.status.success(), "find outside a workspace refuses");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no ods workspace found"), "stderr: {}", stderr);
}

#[test]
fn test_pull_list_from_a_directory_beside_ods_data_leaves_it_alone() {
    let (_tmp, root, ws) = workspace_with_a_release_and_a_sibling();
    let index = common::make_v1_index(&[(
        "2026-08-28",
        "8151248DDC290F3AFFDABAE22D88E0BBD118947D948AB7BDD37E74088CFBA933",
        37_000_000,
        &[("1.0.0", "sha256:0f2a000000000000000000000000000000000000000000000000000000000000")],
    )]);
    let served = serde_json::to_vec_pretty(&index).unwrap();
    let (url, stop_server) = common::serve_json(served.clone(), "/releases.v2.json");
    let pull_list = |dir: &Path| {
        common::ods_cmd().current_dir(dir).env("ODS_RELEASE_INDEX_URL", &url).args(["pull", "--list"]).output().expect("run ods pull --list")
    };

    let output = pull_list(&root.join("tmp"));
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(
        fs::read(ws.join("_releases.json")).unwrap(),
        common::baked_fixture_bytes(),
        "listing from beside the workspace doesn't refresh its cached index"
    );
    assert!(!root.join("tmp").join("ods_data").exists(), "listing writes nothing");

    let output = pull_list(&root);
    let _ = stop_server.send(());
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(fs::read(ws.join("_releases.json")).unwrap(), served, "listing from the directory holding ods_data refreshes its cache");
}

// W2: the workspace keeps one index file. An ods 0.2.3 or earlier left a v1 `_releases.json`: this
// ods reads it, and the next pull rewrites that same file at v2, with no second index file.
#[test]
fn test_a_v1_releases_json_is_read_and_the_next_pull_rewrites_it_at_v2() {
    common::use_baked_fixture();
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path().join("ods_data");
    fs::create_dir_all(&ws).unwrap();
    let mut index = common::make_v1_index(&[(
        "2026-08-28",
        "8151248DDC290F3AFFDABAE22D88E0BBD118947D948AB7BDD37E74088CFBA933",
        37_000_000,
        &[("0.2.0", "sha256:0f2a000000000000000000000000000000000000000000000000000000000000")],
    )]);
    index.schema = ods::index::RELEASES_SCHEMA_V1_URL.to_string();
    let v1_bytes = index.to_json_pretty().unwrap().into_bytes();
    fs::write(ws.join("_releases.json"), &v1_bytes).unwrap();
    let pull_list = |index_url: &str| {
        common::ods_cmd()
            .current_dir(tmp.path())
            .env("ODS_RELEASE_INDEX_URL", index_url)
            .args(["pull", "--list"])
            .output()
            .expect("run ods pull --list")
    };

    // Offline, the v1 cache is the index: it marks the workspace and its row is listed
    let output = pull_list("http://127.0.0.1:9/unreachable.json");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(stderr.is_empty(), "no notice about the cache, got: {stderr}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("  ○ 2026-08-28  v0.2.0   remote\n"));
    assert_eq!(fs::read(ws.join("_releases.json")).unwrap(), v1_bytes);

    // Online, the fetched v2 index replaces it in the same file
    index.schema = ods::index::RELEASES_SCHEMA_V2_URL.to_string();
    let served = index.to_json_pretty().unwrap().into_bytes();
    let (url, stop_server) = common::serve_json(served.clone(), "/releases.v2.json");
    let output = pull_list(&url);
    let _ = stop_server.send(());
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(fs::read(ws.join("_releases.json")).unwrap(), served, "the next pull rewrites _releases.json at v2");
    let entries: Vec<String> = fs::read_dir(&ws).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(entries, ["_releases.json"], "one index file, and nothing else written by a listing");
}

/// `ods trud pull --local-archive` installs a release, so it creates a workspace when it finds none.
fn trud_pull_local_archive_in(dir: &Path) -> std::process::Output {
    let src = TempDir::new().unwrap();
    let (zip_path, index_path) =
        common::create_mock_trud_zip_with_index(src.path(), "hscorgrefdataxml_data_7.0.0_20260731000001.zip", "2026-07-31");
    common::ods_cmd()
        .current_dir(dir)
        .args(["trud", "pull", "--local-archive"])
        .arg(&zip_path)
        .arg("--index")
        .arg(&index_path)
        .output()
        .expect("run ods trud pull")
}

#[test]
fn test_pull_from_a_directory_beside_ods_data_creates_its_own() {
    let (_tmp, root, ws) = workspace_with_a_release_and_a_sibling();
    let before: Vec<String> = { let mut v = names_in(&ws); v.sort(); v };

    let output = trud_pull_local_archive_in(&root.join("tmp"));
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));

    assert!(
        root.join("tmp").join("ods_data").join("releases").join("2026-07-31").is_dir(),
        "the pull installs into ./ods_data of the directory it ran in"
    );
    let mut after = names_in(&ws);
    after.sort();
    assert_eq!(before, after, "the neighbouring workspace is left as it was");
}

#[test]
fn test_pull_from_the_directory_holding_ods_data_uses_it() {
    let (_tmp, root, ws) = workspace_with_a_release_and_a_sibling();
    let output = trud_pull_local_archive_in(&root);
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    assert!(ws.join("releases").join("2026-07-31").join("trud").is_dir());
    assert!(ws.join("current").exists(), "the pulled release is pinned current in root/ods_data");
    assert!(!root.join("ods_data").join("ods_data").exists());
}

#[test]
fn test_pull_from_inside_a_release_uses_the_workspace() {
    let (_tmp, root, ws) = workspace_with_a_release_and_a_sibling();
    let trud_dir = ws.join("releases").join("2026-07-31").join("trud");
    let output = trud_pull_local_archive_in(&trud_dir);
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    assert!(ws.join("current").exists(), "root/ods_data is used from releases/<date>/trud");
    assert!(!trud_dir.join("ods_data").exists(), "no ods_data is made inside the release");
    assert!(!root.join("tmp").join("ods_data").exists());
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for entry in walk(dir) {
        names.push(entry.strip_prefix(dir).unwrap().to_string_lossy().to_string());
    }
    names
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let p = entry.path();
        out.push(p.clone());
        if p.is_dir() && !p.is_symlink() {
            out.extend(walk(&p));
        }
    }
    out
}

#[test]
fn test_workspace_open_or_create_idempotent() {
    let tmp = TempDir::new().unwrap();
    let ws_dir = tmp.path().join("test_ws");
    fs::create_dir_all(&ws_dir).unwrap();
    assert_eq!(fs::read_dir(&ws_dir).unwrap().count(), 0);

    // First run creates furniture
    let ws1 = ods::workspace::Workspace::open_or_create(Some(&ws_dir)).unwrap();
    assert_eq!(ws1.root(), ws_dir.as_path());
    assert!(ws_dir.join(".gitignore").is_file());
    assert!(ws_dir.join("README.md").is_file());

    let gitignore_content_1 = fs::read_to_string(ws_dir.join(".gitignore")).unwrap();
    let readme_content_1 = fs::read_to_string(ws_dir.join("README.md")).unwrap();

    // Second run changes nothing
    let ws2 = ods::workspace::Workspace::open_or_create(Some(&ws_dir)).unwrap();
    assert_eq!(ws2.root(), ws_dir.as_path());

    let gitignore_content_2 = fs::read_to_string(ws_dir.join(".gitignore")).unwrap();
    let readme_content_2 = fs::read_to_string(ws_dir.join("README.md")).unwrap();

    assert_eq!(gitignore_content_1, gitignore_content_2);
    assert_eq!(readme_content_1, readme_content_2);
}

#[test]
fn test_workspace_open_on_empty_refuses_and_creates_nothing() {
    let tmp = TempDir::new().unwrap();
    let empty_dir = tmp.path().join("empty_ws");
    fs::create_dir_all(&empty_dir).unwrap();
    assert_eq!(fs::read_dir(&empty_dir).unwrap().count(), 0);

    let err = ods::workspace::Workspace::open(Some(&empty_dir)).unwrap_err();
    let err_str = err.to_string();
    assert!(
        err_str.contains("ods pull"),
        "error must name ods pull: {}",
        err_str
    );
    assert!(
        err_str.contains("ods trud pull"),
        "error must name ods trud pull: {}",
        err_str
    );

    // Directory is still empty afterwards
    assert_eq!(
        fs::read_dir(&empty_dir).unwrap().count(),
        0,
        "open must create nothing on failure"
    );
}

#[test]
fn test_workspace_open_or_create_nonexistent_explicit_path_refuses() {
    let tmp = tempfile::tempdir().unwrap();
    let typo_path = tmp.path().join("typo_directory");

    let result = ods::workspace::Workspace::open_or_create(Some(&typo_path));
    assert!(result.is_err(), "open_or_create must refuse nonexistent explicit path");
    assert!(
        !typo_path.exists(),
        "open_or_create must not blindly create directory at typo path"
    );
}

#[test]
fn test_workspace_open_or_create_nonempty_nonworkspace_path_refuses() {
    let tmp = tempfile::tempdir().unwrap();
    let dirty_path = tmp.path().join("unrelated_folder");
    fs::create_dir_all(&dirty_path).unwrap();
    fs::write(dirty_path.join("unrelated.txt"), b"some data").unwrap();

    let result = ods::workspace::Workspace::open_or_create(Some(&dirty_path));
    assert!(
        result.is_err(),
        "open_or_create must refuse non-empty directory that is not an existing workspace"
    );
}

#[test]
fn test_resolve_parquet_input_loose_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let loose_dir = tmp.path().join("loose_dir");
    fs::create_dir_all(&loose_dir).unwrap();
    fs::write(loose_dir.join("orgs.parquet"), b"fake parquet").unwrap();

    let resolved = ods::workspace::resolve_parquet_input(Some(&loose_dir)).unwrap();
    assert_eq!(resolved, loose_dir);
}

#[test]
fn test_resolve_parquet_input_release_dir_honoured_over_active() {
    let tmp = tempfile::tempdir().unwrap();
    let ws_dir = tmp.path().join("ods_data");
    let rel1 = ws_dir.join("releases").join("2026-05-01");
    let rel2 = ws_dir.join("releases").join("2026-07-31");
    fs::create_dir_all(&rel1).unwrap();
    fs::create_dir_all(&rel2).unwrap();

    fs::write(rel1.join(ods::datapackage::DATAPACKAGE_FILENAME), b"{}").unwrap();
    fs::write(rel1.join("orgs.parquet"), b"rel1 parquet").unwrap();

    fs::write(rel2.join(ods::datapackage::DATAPACKAGE_FILENAME), b"{}").unwrap();
    fs::write(rel2.join("orgs.parquet"), b"rel2 parquet").unwrap();

    let ws = ods::workspace::Workspace::open_or_create(Some(&ws_dir)).unwrap();
    ws.set_active("2026-07-31").unwrap();

    // Resolving with explicit rel1 path must return rel1, NOT active rel2
    let resolved = ods::workspace::resolve_parquet_input(Some(&rel1)).unwrap();
    assert_eq!(resolved, rel1);

    // If rel1's orgs.parquet is deleted, resolving rel1 still returns rel1 (not active rel2)
    fs::remove_file(rel1.join("orgs.parquet")).unwrap();
    let resolved_deleted = ods::workspace::resolve_parquet_input(Some(&rel1)).unwrap();
    assert_eq!(resolved_deleted, rel1);
}

#[test]
fn test_validate_releases_json_shapes() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Missing file -> false
    let dir_missing = tmp.path().join("missing");
    fs::create_dir_all(&dir_missing).unwrap();
    assert!(!ods::workspace::validate_releases_json(&dir_missing));

    // 2. Malformed JSON -> false
    let dir_malformed = tmp.path().join("malformed");
    fs::create_dir_all(&dir_malformed).unwrap();
    fs::write(dir_malformed.join("_releases.json"), b"{ invalid json").unwrap();
    assert!(!ods::workspace::validate_releases_json(&dir_malformed));

    // 3. Nested fetched_at / index (old cached wrapper shape) -> false
    let dir_nested = tmp.path().join("nested");
    fs::create_dir_all(&dir_nested).unwrap();
    let nested_json = r#"{"fetched_at": "2026-08-28T12:00:00Z", "index": {"foo": "bar"}}"#;
    fs::write(dir_nested.join("_releases.json"), nested_json).unwrap();
    assert!(!ods::workspace::validate_releases_json(&dir_nested));

    // 4. Loose JSON with wrong schema -> false (fails to parse full OdsReleaseIndex)
    let dir_root_type_only = tmp.path().join("root_type_only");
    fs::create_dir_all(&dir_root_type_only).unwrap();
    fs::write(dir_root_type_only.join("_releases.json"), r#"{"$schema": "https://example.com/other"}"#).unwrap();
    assert!(!ods::workspace::validate_releases_json(&dir_root_type_only));

    // 5. Loose JSON with only index -> false
    let dir_index_type_only = tmp.path().join("index_type_only");
    fs::create_dir_all(&dir_index_type_only).unwrap();
    fs::write(dir_index_type_only.join("_releases.json"), r#"{"index": {"foo": "bar"}}"#).unwrap();
    assert!(!ods::workspace::validate_releases_json(&dir_index_type_only));

    // 6. Valid OdsReleaseIndex -> true
    let dir_valid = tmp.path().join("valid");
    fs::create_dir_all(&dir_valid).unwrap();
    fs::write(dir_valid.join("_releases.json"), common::baked_fixture_bytes()).unwrap();
    assert!(ods::workspace::validate_releases_json(&dir_valid));
}

#[test]
fn test_find_workspace_root_rejects_nested_index_shape() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("nested_ws");
    fs::create_dir_all(&ws).unwrap();
    let nested_json = r#"{"fetched_at": "2026-08-28T12:00:00Z", "index": {"foo": "bar"}}"#;
    fs::write(ws.join("_releases.json"), nested_json).unwrap();

    // Boundary so discovery does not escape to repo
    fs::create_dir_all(tmp.path().join(".git")).unwrap();

    // An invalid _releases.json in a directory with no releases is not recognized as a workspace
    assert_eq!(ods::workspace::find_workspace_root_from(&ws, None).unwrap(), None);
}

#[test]
fn test_workspace_marker_without_valid_schema_stops_command() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ods_data");
    fs::create_dir_all(&ws).unwrap();
    fs::write(ws.join("_releases.json"), b"{\"foo\":\"bar\"}").unwrap();

    // Boundary so discovery does not escape to repo
    fs::create_dir_all(tmp.path().join(".git")).unwrap();

    let output = common::ods_cmd()
        .current_dir(tmp.path())
        .arg("find")
        .arg("foo")
        .output()
        .expect("execute ods find");

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("✖ no ods workspace found here"),
        "stderr should state no workspace found, got:\n{}",
        stderr
    );
}

#[test]
fn test_workspace_discovered_by_release_dir_without_releases_json() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws_without_marker");
    let rel_dir = ws.join("releases").join("2026-07-31");
    fs::create_dir_all(&rel_dir).unwrap();
ods::provenance::write_trud_archive_package(
        &rel_dir,
        "2026-07-31",
        "hscorgrefdataxml_data_7.0.0_20260731000001.zip",
        "8151248DDC290F3AFFDABAE22D88E0BBD118947D948AB7BDD37E74088CFBA933",
        37_983_173,
        &[],
    )
    .unwrap();

    // Boundary .git prevents discovery from escaping to repo root
    fs::create_dir_all(tmp.path().join(".git")).unwrap();

    // Under W2, releases are the evidence: an ancestor holding a readable release IS discovered without _releases.json
    assert_eq!(ods::workspace::find_workspace_root_from(&rel_dir, None).unwrap(), Some(ws.clone()));
    assert_eq!(ods::workspace::find_workspace_root_from(&ws, None).unwrap(), Some(ws));
}

#[test]
fn test_workspace_discovered_by_release_without_releases_json() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let ws = root.join("ods_data");
    let rel_dir = ws.join("releases").join("2026-07-31");
    fs::create_dir_all(&rel_dir).unwrap();
    let (zip, index_path) = common::create_mock_trud_zip_with_index(
        root,
        "hscorgrefdataxml_data_7.0.0_20260731000001.zip",
        "2026-07-31",
    );
    parquet::run(parquet::Args {
        input: Some(zip),
        output: Some(rel_dir.clone()),
        index: Some(index_path.to_str().unwrap().to_string()),
        ..Default::default()
    }).unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink("releases/2026-07-31", ws.join("current")).unwrap();

    assert!(!ws.join("_releases.json").exists());

    // Boundary to stop discovery escaping
    fs::create_dir_all(root.join(".git")).unwrap();

    let output = common::ods_cmd()
        .current_dir(root)
        .args(["find", "--gp"])
        .output()
        .expect("execute ods find");

    assert!(output.status.success(), "ods find failed: {}", String::from_utf8_lossy(&output.stderr));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("! Missing"),
        "stderr must contain ! Missing notice, got:\n{}",
        stderr
    );
    assert!(
        stderr.contains("using the index built into ods"),
        "stderr must note using built-in index, got:\n{}",
        stderr
    );
}

#[test]
fn test_workspace_discovered_by_release_with_malformed_releases_json() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let ws = root.join("ods_data");
    let rel_dir = ws.join("releases").join("2026-07-31");
    fs::create_dir_all(&rel_dir).unwrap();
    let (zip, index_path) = common::create_mock_trud_zip_with_index(
        root,
        "hscorgrefdataxml_data_7.0.0_20260731000001.zip",
        "2026-07-31",
    );
    parquet::run(parquet::Args {
        input: Some(zip),
        output: Some(rel_dir.clone()),
        index: Some(index_path.to_str().unwrap().to_string()),
        ..Default::default()
    }).unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink("releases/2026-07-31", ws.join("current")).unwrap();

    // Write malformed _releases.json
    fs::write(ws.join("_releases.json"), b"{ not json").unwrap();

    // Boundary to stop discovery escaping
    fs::create_dir_all(root.join(".git")).unwrap();

    let output = common::ods_cmd()
        .current_dir(root)
        .args(["find", "--gp"])
        .output()
        .expect("execute ods find");

    assert!(output.status.success(), "ods find must exit 0: {}", String::from_utf8_lossy(&output.stderr));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("! Ignoring"),
        "stderr must contain ! Ignoring notice, got:\n{}",
        stderr
    );
    assert!(
        stderr.contains("it isn't a release index this ods can read"),
        "got:\n{}",
        stderr
    );
    assert!(
        stderr.contains("The next ods pull will replace it."),
        "got:\n{}",
        stderr
    );
}

#[test]
fn test_workspace_with_contradicting_releases_json_halts_with_security_error() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path().join("ods_data");
    fs::create_dir_all(&ws).unwrap();

    let baked = common::make_v1_index(&[(
        "2026-08-28",
        "8151248DDC290F3AFFDABAE22D88E0BBD118947D948AB7BDD37E74088CFBA933",
        37_000_000,
        &[("1.0.0", "sha256:0f2a000000000000000000000000000000000000000000000000000000000000")],
    )]);

    // Contradicts 2026-08-28 in baked releases
    let bad_index = common::make_v1_index(&[(
        "2026-08-28",
        "0000000000000000000000000000000000000000000000000000000000000000",
        12345,
        &[],
    )]);
    fs::write(ws.join("_releases.json"), serde_json::to_string(&bad_index).unwrap()).unwrap();

    let err = ods::workspace::check_releases_json_with_baked(&ws, &baked).unwrap_err();
    assert!(
        err.to_string().contains("contradicts baked release"),
        "error must report security error, got:\n{}",
        err
    );
}

#[test]
fn test_pull_repairs_malformed_releases_json() {
    common::use_baked_fixture();
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let ws = root.join("ods_data");
    let rel_dir = ws.join("releases").join("2026-07-31");
    fs::create_dir_all(&rel_dir).unwrap();
    let zip = create_mock_trud_zip(root, "hscorgrefdataxml_data_7.0.0_20260731000001.zip");
    parquet::run(parquet::Args {
        input: Some(zip),
        output: Some(rel_dir.clone()),
        force: true,
        ..Default::default()
    }).unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink("releases/2026-07-31", ws.join("current")).unwrap();

    // Write malformed index
    fs::write(ws.join("_releases.json"), b"corrupted bytes").unwrap();

    // Boundary to stop discovery escaping
    fs::create_dir_all(root.join(".git")).unwrap();

    // Calling ensure_workspace_marker repairs the malformed index
    ods::workspace::ensure_workspace_marker(&ws).unwrap();

    let repaired_bytes = fs::read(ws.join("_releases.json")).unwrap();
    assert_eq!(repaired_bytes, common::baked_fixture_bytes());

    // Subsequent ods find prints no warning notice
    let output = common::ods_cmd()
        .current_dir(root)
        .args(["find", "--gp"])
        .output()
        .expect("execute ods find");

    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("! Ignoring"), "repaired index emits no ignoring notice");
    assert!(!stderr.contains("! Missing"), "repaired index emits no missing notice");
}

#[test]
fn test_workspace_discovery_bounded_does_not_find_unnamed_subdirectories() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let ws = root.join("ws");
    let rel_dir = ws.join("releases").join("2026-07-31");
    fs::create_dir_all(&rel_dir).unwrap();
    let zip = create_mock_trud_zip(root, "hscorgrefdataxml_data_7.0.0_20260731000001.zip");
    parquet::run(parquet::Args {
        input: Some(zip),
        output: Some(rel_dir.clone()),
        force: true,
        ..Default::default()
    }).unwrap();

    // Boundary so discovery does not escape
    fs::create_dir_all(root.join(".git")).unwrap();

    // Running ods find from root must NOT find ./ws because ws is not named ods_data and is not an ancestor
    let output = common::ods_cmd()
        .current_dir(root)
        .args(["find", "--gp"])
        .output()
        .expect("execute ods find");

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("✖ no ods workspace found here"), "got:\n{}", stderr);

    // But explicit --input ./ws/releases/2026-07-31 works
    let output_explicit = common::ods_cmd()
        .current_dir(root)
        .args(["find", "--gp", "--input", rel_dir.to_str().unwrap()])
        .output()
        .expect("execute ods find with --input");

    assert!(output_explicit.status.success(), "explicit find failed:\n{}", String::from_utf8_lossy(&output_explicit.stderr));
}

#[test]
fn test_ensure_workspace_root_is_idempotent() {
    common::use_baked_fixture();
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("idempotent_ws");
    fs::create_dir_all(&ws).unwrap();

    ods::workspace::ensure_workspace_root(&ws).unwrap();

    let marker_1 = fs::read(ws.join("_releases.json")).unwrap();
    let readme_1 = fs::read_to_string(ws.join("README.md")).unwrap();
    let gitignore_1 = fs::read_to_string(ws.join(".gitignore")).unwrap();

    assert_eq!(marker_1, common::baked_fixture_bytes());

    // Call second time
    ods::workspace::ensure_workspace_root(&ws).unwrap();

    let marker_2 = fs::read(ws.join("_releases.json")).unwrap();
    let readme_2 = fs::read_to_string(ws.join("README.md")).unwrap();
    let gitignore_2 = fs::read_to_string(ws.join(".gitignore")).unwrap();

    assert_eq!(marker_1, marker_2, "_releases.json must be byte-identical after second call");
    assert_eq!(readme_1, readme_2, "README.md must be unchanged after second call");
    assert_eq!(gitignore_1, gitignore_2, ".gitignore must be unchanged after second call");
}

/// The README an `ods` before the marker wrote: it described the active release, so every
/// workspace's differed and none was ever updated.
const OLDER_GENERATED_README: &str = "# `ods` workspace\n\n\
This directory holds verified releases of NHS Organisation Data as Parquet files, pulled by the `ods` CLI.\n\
The data is NHS England's Organisation Data Service, under the Open Government Licence.\n\n\
- **Active Release**: 2026-08-28\n\
- **Status**: Active dataset indexed in `current/`\n";

/// The workspace README is `ods`'s to rewrite when it's missing, when an earlier `ods` generated
/// it, or when it carries the marker and says something else; a README the user wrote is left
/// alone.
#[test]
fn test_workspace_readme_is_rewritten_only_when_it_is_ods_own() {
    let marked_but_edited = format!(
        "{}\n# my notes\nedited by hand\n",
        ods::workspace::WORKSPACE_README.lines().next().unwrap()
    );
    let users = "# Our NHS data\n\nPulled weekly by the analytics team.\n";
    for (case, before, after) in [
        ("today's generated README", OLDER_GENERATED_README, ods::workspace::WORKSPACE_README),
        ("a README with the marker and different text", marked_but_edited.as_str(), ods::workspace::WORKSPACE_README),
        ("a README the user wrote", users, users),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ods_data");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("README.md"), before).unwrap();

        ods::workspace::ensure_workspace_root(&ws).unwrap();

        assert_eq!(fs::read_to_string(ws.join("README.md")).unwrap(), after, "{case}");
    }
}

/// Every workspace gets the same README bytes, whatever it holds.
#[test]
fn test_workspace_readme_is_the_same_in_every_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    let readmes: Vec<Vec<u8>> = ["first_ws", "second_ws"]
        .iter()
        .map(|name| {
            let ws = tmp.path().join(name);
            ods::workspace::ensure_workspace_root(&ws).unwrap();
            fs::read(ws.join("README.md")).unwrap()
        })
        .collect();
    assert_eq!(readmes[0], readmes[1]);
    assert_eq!(readmes[0], ods::workspace::WORKSPACE_README.as_bytes());
}
