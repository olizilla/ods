use ods::ods_xml::{
    Location, OdsContact, OdsDate, OdsRecord, OdsRelationship, OdsRelationshipTarget, OdsRole,
    OdsSuccessor,
};
use ods::commands::parquet::{
    build_succession_edges, compute_transitive_closures, export_orgs,
    export_relationships, export_roles, export_successions, write_orgs, write_relationships,
    write_roles, write_stub_parquet, write_successions,
};
use std::path::{Path, PathBuf};
use tempfile::TempDir;
/// The built-in index every test runs against: `data/releases.v2.json`'s header and no releases,
/// which is what `ods` had built in when these tests were written. Publishing a release adds a
/// row to `data/releases.v2.json`, and no test's outcome may change with it, so tests read this
/// fixture instead of the compiled index: `ods_cmd` hands its path to every `ods` it spawns as
/// `ODS_TEST_BAKED_INDEX`, and `use_baked_fixture` does the same for the test process itself.
/// The tests whose subject is the compiled file (`release_index_test`'s `test_baked_index_*`) read
/// `BAKED_RELEASES_JSON_BYTES` directly.
pub const BAKED_FIXTURE_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/baked-releases.v2.json");

/// The fixture baked index's bytes, as `ensure_workspace_marker` writes them into a workspace.
#[allow(dead_code)]
pub fn baked_fixture_bytes() -> Vec<u8> {
    std::fs::read(BAKED_FIXTURE_PATH).expect("read tests/fixtures/baked-releases.v2.json")
}

/// The fixture baked index, parsed: what `OdsReleaseIndex::baked()` returns in a test.
#[allow(dead_code)]
pub fn baked_fixture() -> ods::index::OdsReleaseIndex {
    let index = ods::index::OdsReleaseIndex::from_slice(&baked_fixture_bytes()).expect("parse the fixture baked index");
    index.validate().expect("validate the fixture baked index");
    index
}

/// Points this test process's own `ODS_TEST_BAKED_INDEX` at the fixture, so the library functions
/// a test calls in-process (`Workspace::open`, `resolve_index`, `run_with_fetcher`, ...) read the
/// fixture as their baked index, as every `ods` that `ods_cmd` spawns does. Runs once per process;
/// `ods_cmd` calls it, and so must any in-process test that doesn't go through `ods_cmd`.
#[allow(dead_code)]
pub fn use_baked_fixture() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| std::env::set_var("ODS_TEST_BAKED_INDEX", BAKED_FIXTURE_PATH));
}

pub struct OdsCommand {
    cmd: std::process::Command,
    _cwd: TempDir,
    _home: TempDir,
}

impl std::ops::Deref for OdsCommand {
    type Target = std::process::Command;
    fn deref(&self) -> &Self::Target {
        &self.cmd
    }
}

impl std::ops::DerefMut for OdsCommand {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.cmd
    }
}

/// A local HTTP server that answers every request with `response_body` as JSON, so a test can
/// give `ODS_RELEASE_INDEX_URL` or `--index` a URL without reaching the network. Returns the
/// URL, `http://127.0.0.1:<port><url_path>`, and a channel: send on it to stop the server.
///
/// The response is written only once the request has been read up to the blank line that ends
/// its headers. On macOS an accepted socket inherits its listener's non-blocking mode, so a
/// server that reads once and answers can answer before the request has arrived, then close on
/// the unread request: the client sees a reset instead of the response, and `ods` falls back to
/// the index it already has. That made a test that read the served rows fail one run in a
/// thousand, under load.
#[allow(dead_code)]
pub fn serve_json(response_body: Vec<u8>, url_path: &str) -> (String, std::sync::mpsc::Sender<()>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        loop {
            if rx.try_recv().is_ok() {
                break;
            }
            if let Ok((mut stream, _)) = listener.accept() {
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
                    response_body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&response_body);
                let _ = stream.flush();
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    });
    (format!("http://127.0.0.1:{}{}", port, url_path), tx)
}


#[allow(dead_code)]
pub fn ods_cmd() -> OdsCommand {
    use_baked_fixture();
    let cwd = TempDir::new().expect("create temp dir for ods_cmd cwd");
    let home = TempDir::new().expect("create temp dir for ods_cmd home");

    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_ods"));
    cmd.current_dir(cwd.path());
    cmd.env("HOME", home.path());
    cmd.env_remove("CARGO_MANIFEST_DIR");
    cmd.env_remove("TRUD_API_KEY");
    cmd.env_remove("ODS_TRUD_API_URL");
    cmd.env_remove("ODS_RELEASE_INDEX_URL");
    cmd.env_remove("ODS_CACHE_DIR");
    cmd.env("ODS_TEST_BAKED_INDEX", BAKED_FIXTURE_PATH);
    cmd.env_remove("NO_COLOR");
    cmd.env_remove("PAGER");
    cmd.env("COLUMNS", "200");
    cmd.env("TERM", "dumb");

    OdsCommand {
        cmd,
        _cwd: cwd,
        _home: home,
    }
}

#[allow(unused_imports, dead_code)]
pub use ods_cmd as ods_binary;

#[allow(dead_code)]
pub fn setup_find_test_workspace() -> (TempDir, PathBuf) {
    setup_find_test_workspace_embedded(Some(&ods::provenance::fixture_embedded("2026-07-31")))
}

/// `setup_find_test_workspace`, with every table carrying `prov`.
#[allow(clippy::vec_init_then_push, dead_code)]
pub fn setup_find_test_workspace_embedded(prov: Option<&ods::provenance::Embedded>) -> (TempDir, PathBuf) {
    let tmp = TempDir::new().expect("create temp dir");
    let dir = tmp.path().to_path_buf();

    let mut records = Vec::new();

    // 1. A82608 - SEDBERGH MEDICAL PRACTICE (GP Practice with RO177 and RO76)
    records.push(OdsRecord {
        ods_code: "A82608".to_string(),
        name: "SEDBERGH MEDICAL PRACTICE".to_string(),
        status: "active".to_string(),
        role: "Prescribing Cost Centre".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "org".to_string(),
        last_change_date: Some("2026-01-01".to_string()),
        dates: vec![OdsDate {
            date_type: "Operational".to_string(),
            start: Some("1974-04-01".to_string()),
            end: None,
        }],
        geo_loc: Some(Location {
            address_lines: vec![
                "SEDBERGH HEALTH CENTRE".to_string(),
                "LOFTUS HILL".to_string(),
            ],
            town: Some("SEDBERGH".to_string()),
            county: Some("CUMBRIA".to_string()),
            postcode: Some("LA10 5DL".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: Some("100052020933".to_string()),
        }),
        contacts: vec![
            OdsContact {
                contact_type: "tel".to_string(),
                value: "015396 20218".to_string(),
            },
            OdsContact {
                contact_type: "http".to_string(),
                value: "https://www.sedberghmp.nhs.uk".to_string(),
            },
        ],
        roles: vec![
            OdsRole {
                id: "RO177".to_string(),
                code: Some("RO177".to_string()),
                display_name: Some("Prescribing Cost Centre".to_string()),
                unique_role_id: "1001".to_string(),
                primary_role: true,
                status: "active".to_string(),
                dates: vec![],
            },
            OdsRole {
                id: "RO76".to_string(),
                code: Some("RO76".to_string()),
                display_name: Some("GP Practice".to_string()),
                unique_role_id: "1002".to_string(),
                primary_role: false,
                status: "active".to_string(),
                dates: vec![],
            },
        ],
        relationships: vec![OdsRelationship {
            id: "RE4".to_string(),
            display_name: Some("IS COMMISSIONED BY".to_string()),
            unique_rel_id: "5001".to_string(),
            status: "active".to_string(),
            dates: vec![],
            target: OdsRelationshipTarget {
                ods_code: "01K".to_string(),
                name: Some("NHS MORECAMBE BAY CCG".to_string()),
                ..Default::default()
            },
        }],
        successors: vec![],
    });

    // 2. A82608001 - DR LUMB W & PARTNER (Branch Surgery)
    records.push(OdsRecord {
        ods_code: "A82608001".to_string(),
        name: "DR LUMB W & PARTNER".to_string(),
        status: "active".to_string(),
        role: "Branch Surgery".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "site".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["LOFTUS HILL".to_string()],
            town: Some("SEDBERGH".to_string()),
            county: Some("CUMBRIA".to_string()),
            postcode: Some("LA10 5DL".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO180".to_string(),
            code: Some("RO180".to_string()),
            display_name: Some("Branch Surgery".to_string()),
            unique_role_id: "1003".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![OdsRelationship {
            id: "RE6".to_string(),
            display_name: Some("IS OPERATED BY".to_string()),
            unique_rel_id: "5002".to_string(),
            status: "active".to_string(),
            dates: vec![],
            target: OdsRelationshipTarget {
                ods_code: "A82608".to_string(),
                name: Some("SEDBERGH MEDICAL PRACTICE".to_string()),
                ..Default::default()
            },
        }],
        successors: vec![],
    });

    // 3. The other 12 Sedbergh active records to make exactly 14 in Sedbergh
    let other_sedbergh = vec![
        ("8GJ58", "SEDBERGH HEALTH CENTRE PHARMACY", "site", "RO182", "Pharmacy"),
        ("D2E8H", "SEDBERGH FIRST RESPONDERS", "org", "RO76", "GP Practice"),
        ("EE112233", "SEDBERGH OPTOMETRY", "site", "RO182", "Pharmacy"),
        ("EE112331", "SEDBERGH CARE HOME", "site", "RO182", "Pharmacy"),
        ("EE112451", "SEDBERGH DENTAL CARE", "site", "RO110", "General Dental Practice"),
        ("EE137269", "SEDBERGH COMMUNITY CLINIC", "site", "RO182", "Pharmacy"),
        ("FLG02", "SEDBERGH AMBULANCE STATION", "site", "RO182", "Pharmacy"),
        ("RNN88", "SEDBERGH NURSING HOME", "site", "RO182", "Pharmacy"),
        ("RW5OX", "SEDBERGH PHYSIOTHERAPY", "site", "RO182", "Pharmacy"),
        ("RX796", "SEDBERGH MEDICAL SERVICES", "org", "RO76", "GP Practice"),
        ("V25604", "MAIN STREET DENTAL SURGERY", "site", "RO110", "General Dental Practice"),
        ("VN6C2", "SEDBERGH REHABILITATION CENTRE", "site", "RO182", "Pharmacy"),
    ];

    for (code, name, rclass, role_code, role_name) in other_sedbergh {
        records.push(OdsRecord {
            ods_code: code.to_string(),
            name: name.to_string(),
            status: "active".to_string(),
            role: role_name.to_string(),
            parent_organisation: None,
            region_code: None,
            root: None,
            assigning_authority_name: None,
            record_class: rclass.to_string(),
            last_change_date: None,
            dates: vec![],
            geo_loc: Some(Location {
                address_lines: vec!["MAIN STREET".to_string()],
                town: Some("SEDBERGH".to_string()),
                county: Some("CUMBRIA".to_string()),
                postcode: Some("LA10 5AA".to_string()),
                country: Some("ENGLAND".to_string()),
                uprn: None,
            }),
            contacts: vec![],
            roles: vec![OdsRole {
                id: role_code.to_string(),
                code: Some(role_code.to_string()),
                display_name: Some(role_name.to_string()),
                unique_role_id: format!("uid_{code}"),
                primary_role: true,
                status: "active".to_string(),
                dates: vec![],
            }],
            relationships: vec![],
            successors: vec![],
        });
    }

    // 4. Surrey record (SUR01) for location precedence check
    records.push(OdsRecord {
        ods_code: "SUR01".to_string(),
        name: "SURREY MEDICAL CLINIC".to_string(),
        status: "active".to_string(),
        role: "GP Practice".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "org".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["HIGH STREET".to_string()],
            town: Some("GUILDFORD".to_string()),
            county: Some("SURREY".to_string()),
            postcode: Some("GU1 1AA".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO76".to_string(),
            code: Some("RO76".to_string()),
            display_name: Some("GP Practice".to_string()),
            unique_role_id: "uid_sur01".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    // 5. 3-char town records (ELY, AYR)
    records.push(OdsRecord {
        ods_code: "ELY01".to_string(),
        name: "ST MARY'S PHARMACY (ELY)".to_string(),
        status: "active".to_string(),
        role: "Pharmacy".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "site".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["MARKET SQUARE".to_string()],
            town: Some("ELY".to_string()),
            county: Some("CAMBRIDGESHIRE".to_string()),
            postcode: Some("CB7 4DL".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO182".to_string(),
            code: Some("RO182".to_string()),
            display_name: Some("Pharmacy".to_string()),
            unique_role_id: "uid_ely01".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    records.push(OdsRecord {
        ods_code: "AYR01".to_string(),
        name: "BOOTS OPTICIANS (AYR)".to_string(),
        status: "active".to_string(),
        role: "Pharmacy".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "site".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["HIGH STREET".to_string()],
            town: Some("AYR".to_string()),
            county: Some("AYRSHIRE".to_string()),
            postcode: Some("KA7 1TN".to_string()),
            country: Some("SCOTLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO182".to_string(),
            code: Some("RO182".to_string()),
            display_name: Some("Pharmacy".to_string()),
            unique_role_id: "uid_ayr01".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    // 6. RJZ - KING'S COLLEGE HOSPITAL NHS FOUNDATION TRUST (NHS Trust with RO197, RO7, RO177)
    records.push(OdsRecord {
        ods_code: "RJZ".to_string(),
        name: "KING'S COLLEGE HOSPITAL NHS FOUNDATION TRUST".to_string(),
        status: "active".to_string(),
        role: "NHS Trust".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "org".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["DENMARK HILL".to_string()],
            town: Some("LONDON".to_string()),
            county: Some("GREATER LONDON".to_string()),
            postcode: Some("SE5 9RS".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![
            OdsRole {
                id: "RO197".to_string(),
                code: Some("RO197".to_string()),
                display_name: Some("NHS Trust".to_string()),
                unique_role_id: "uid_rjz1".to_string(),
                primary_role: true,
                status: "active".to_string(),
                dates: vec![],
            },
            OdsRole {
                id: "RO7".to_string(),
                code: Some("RO7".to_string()),
                display_name: Some("Hospice".to_string()),
                unique_role_id: "uid_rjz2".to_string(),
                primary_role: false,
                status: "active".to_string(),
                dates: vec![],
            },
            OdsRole {
                id: "RO177".to_string(),
                code: Some("RO177".to_string()),
                display_name: Some("Prescribing Cost Centre".to_string()),
                unique_role_id: "uid_rjz3".to_string(),
                primary_role: false,
                status: "active".to_string(),
                dates: vec![],
            },
        ],
        relationships: vec![],
        successors: vec![],
    });

    // 7. Royal Free records (RAL and RAL01) for ranking and sorting
    records.push(OdsRecord {
        ods_code: "RAL".to_string(),
        name: "ROYAL FREE LONDON NHS FOUNDATION TRUST".to_string(),
        status: "active".to_string(),
        role: "NHS Trust".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "org".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["POND STREET".to_string()],
            town: Some("LONDON".to_string()),
            county: Some("GREATER LONDON".to_string()),
            postcode: Some("NW3 2QG".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO197".to_string(),
            code: Some("RO197".to_string()),
            display_name: Some("NHS Trust".to_string()),
            unique_role_id: "uid_ral".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    records.push(OdsRecord {
        ods_code: "RAL01".to_string(),
        name: "ROYAL FREE HOSPITAL".to_string(),
        status: "active".to_string(),
        role: "NHS Trust Site".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "site".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["POND STREET".to_string()],
            town: Some("LONDON".to_string()),
            county: Some("GREATER LONDON".to_string()),
            postcode: Some("NW3 2QG".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO198".to_string(),
            code: Some("RO198".to_string()),
            display_name: Some("NHS Trust Site".to_string()),
            unique_role_id: "uid_ral01".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    // 8. A85619 - Multi-role with low-signal RO177 + RO72 for "+1" preservation test
    records.push(OdsRecord {
        ods_code: "A85619".to_string(),
        name: "DUMMY PRACTICE A85619".to_string(),
        status: "active".to_string(),
        role: "Other Prescribing Cost Centre".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "org".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["NORTH ROAD".to_string()],
            town: Some("NEWCASTLE".to_string()),
            county: Some("TYNE AND WEAR".to_string()),
            postcode: Some("NE1 1AA".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![
            OdsRole {
                id: "RO72".to_string(),
                code: Some("RO72".to_string()),
                display_name: Some("Other Prescribing Cost Centre".to_string()),
                unique_role_id: "uid_a85619_1".to_string(),
                primary_role: true,
                status: "active".to_string(),
                dates: vec![],
            },
            OdsRole {
                id: "RO177".to_string(),
                code: Some("RO177".to_string()),
                display_name: Some("Prescribing Cost Centre".to_string()),
                unique_role_id: "uid_a85619_2".to_string(),
                primary_role: false,
                status: "active".to_string(),
                dates: vec![],
            },
        ],
        relationships: vec![],
        successors: vec![],
    });

    // 9. Dental and national GP practice records
    records.push(OdsRecord {
        ods_code: "DEN02".to_string(),
        name: "PRIVATE DENTAL CLINIC".to_string(),
        status: "active".to_string(),
        role: "Private Dental Practice".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "site".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["CITY ROAD".to_string()],
            town: Some("MANCHESTER".to_string()),
            county: Some("GREATER MANCHESTER".to_string()),
            postcode: Some("M1 1AA".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO65".to_string(),
            code: Some("RO65".to_string()),
            display_name: Some("Private Dental Practice".to_string()),
            unique_role_id: "uid_den02".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    records.push(OdsRecord {
        ods_code: "SCOT01".to_string(),
        name: "SCOTTISH PRACTICE 01".to_string(),
        status: "active".to_string(),
        role: "Scottish GP Practice".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "org".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["PRINCES STREET".to_string()],
            town: Some("EDINBURGH".to_string()),
            county: Some("MIDLOTHIAN".to_string()),
            postcode: Some("EH1 1AA".to_string()),
            country: Some("SCOTLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO227".to_string(),
            code: Some("RO227".to_string()),
            display_name: Some("Scottish GP Practice".to_string()),
            unique_role_id: "uid_scot01".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    records.push(OdsRecord {
        ods_code: "NI01".to_string(),
        name: "NORTHERN IRELAND PRACTICE 01".to_string(),
        status: "active".to_string(),
        role: "Northern Ireland GP Practice".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "org".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["DONEGALL SQUARE".to_string()],
            town: Some("BELFAST".to_string()),
            county: Some("ANTRIM".to_string()),
            postcode: Some("BT1 1AA".to_string()),
            country: Some("NORTHERN IRELAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO315".to_string(),
            code: Some("RO315".to_string()),
            display_name: Some("Northern Ireland GP Practice".to_string()),
            unique_role_id: "uid_ni01".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    // 10. Inactive FAH record for code hint test
    records.push(OdsRecord {
        ods_code: "FAH".to_string(),
        name: "LEGACY CLINIC FAH".to_string(),
        status: "inactive".to_string(),
        role: "GP Practice".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "org".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["OLD STREET".to_string()],
            town: Some("LONDON".to_string()),
            county: Some("GREATER LONDON".to_string()),
            postcode: Some("EC1A 1AA".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO76".to_string(),
            code: Some("RO76".to_string()),
            display_name: Some("GP Practice".to_string()),
            unique_role_id: "uid_fah".to_string(),
            primary_role: true,
            status: "inactive".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    // 10b. Records for postcode tests: E1, E1W, N1, N11
    records.push(OdsRecord {
        ods_code: "E101".to_string(),
        name: "WHITECHAPEL HEALTH".to_string(),
        status: "active".to_string(),
        role: "Pharmacy".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "site".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["WHITECHAPEL ROAD".to_string()],
            town: Some("LONDON".to_string()),
            county: Some("GREATER LONDON".to_string()),
            postcode: Some("E1 1AA".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO182".to_string(),
            code: Some("RO182".to_string()),
            display_name: Some("Pharmacy".to_string()),
            unique_role_id: "uid_e101".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    records.push(OdsRecord {
        ods_code: "E1W01".to_string(),
        name: "WAPPING CLINIC".to_string(),
        status: "active".to_string(),
        role: "Pharmacy".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "site".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["WAPPING HIGH STREET".to_string()],
            town: Some("LONDON".to_string()),
            county: Some("GREATER LONDON".to_string()),
            postcode: Some("E1W 1AA".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO182".to_string(),
            code: Some("RO182".to_string()),
            display_name: Some("Pharmacy".to_string()),
            unique_role_id: "uid_e1w01".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    records.push(OdsRecord {
        ods_code: "N101".to_string(),
        name: "ISLINGTON HEALTH".to_string(),
        status: "active".to_string(),
        role: "Pharmacy".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "site".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["UPPER STREET".to_string()],
            town: Some("LONDON".to_string()),
            county: Some("GREATER LONDON".to_string()),
            postcode: Some("N1 1AA".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO182".to_string(),
            code: Some("RO182".to_string()),
            display_name: Some("Pharmacy".to_string()),
            unique_role_id: "uid_n101".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    records.push(OdsRecord {
        ods_code: "N1101".to_string(),
        name: "NEW SOUTHGATE CLINIC".to_string(),
        status: "active".to_string(),
        role: "Pharmacy".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "site".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["STATION ROAD".to_string()],
            town: Some("LONDON".to_string()),
            county: Some("GREATER LONDON".to_string()),
            postcode: Some("N11 1AA".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO182".to_string(),
            code: Some("RO182".to_string()),
            display_name: Some("Pharmacy".to_string()),
            unique_role_id: "uid_n1101".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    records.push(OdsRecord {
        ods_code: "EC1A01".to_string(),
        name: "CLERKENWELL HEALTH".to_string(),
        status: "active".to_string(),
        role: "Pharmacy".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "site".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["ST JOHN STREET".to_string()],
            town: Some("LONDON".to_string()),
            county: Some("GREATER LONDON".to_string()),
            postcode: Some("EC1A 1BB".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO182".to_string(),
            code: Some("RO182".to_string()),
            display_name: Some("Pharmacy".to_string()),
            unique_role_id: "uid_ec1a01".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    records.push(OdsRecord {
        ods_code: "SW1A01".to_string(),
        name: "WESTMINSTER PRACTICE".to_string(),
        status: "active".to_string(),
        role: "Pharmacy".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "site".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["PARLIAMENT SQUARE".to_string()],
            town: Some("LONDON".to_string()),
            county: Some("GREATER LONDON".to_string()),
            postcode: Some("SW1A 1AA".to_string()),
            country: Some("ENGLAND".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO182".to_string(),
            code: Some("RO182".to_string()),
            display_name: Some("Pharmacy".to_string()),
            unique_role_id: "uid_sw1a01".to_string(),
            primary_role: true,
            status: "active".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![],
    });

    // 11. Inactive CLWYD with 5 successors starting with CONWY UA (for "CLWYD → CONWY UA +4")
    records.push(OdsRecord {
        ods_code: "CLWYD".to_string(),
        name: "CLWYD".to_string(),
        status: "inactive".to_string(),
        role: "GP Practice".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "org".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: Some(Location {
            address_lines: vec!["COUNTY HALL".to_string()],
            town: Some("MOLD".to_string()),
            county: Some("FLINTSHIRE".to_string()),
            postcode: Some("CH7 1AA".to_string()),
            country: Some("WALES".to_string()),
            uprn: None,
        }),
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO76".to_string(),
            code: Some("RO76".to_string()),
            display_name: Some("GP Practice".to_string()),
            unique_role_id: "uid_clwyd".to_string(),
            primary_role: true,
            status: "inactive".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![
            OdsSuccessor {
                unique_succ_id: "clwyd_s1".to_string(),
                succ_type: "Successor".to_string(),
                dates: vec![OdsDate {
                    date_type: "Legal".to_string(),
                    start: Some("1996-04-01".to_string()),
                    end: None,
                }],
                target: OdsRelationshipTarget {
                    ods_code: "CONWY01".to_string(),
                    name: Some("CONWY UA".to_string()),
                    ..Default::default()
                },
            },
            OdsSuccessor {
                unique_succ_id: "clwyd_s2".to_string(),
                succ_type: "Successor".to_string(),
                dates: vec![OdsDate {
                    date_type: "Legal".to_string(),
                    start: Some("1996-04-01".to_string()),
                    end: None,
                }],
                target: OdsRelationshipTarget {
                    ods_code: "SUCC02".to_string(),
                    name: Some("DENBIGHSHIRE UA".to_string()),
                    ..Default::default()
                },
            },
            OdsSuccessor {
                unique_succ_id: "clwyd_s3".to_string(),
                succ_type: "Successor".to_string(),
                dates: vec![OdsDate {
                    date_type: "Legal".to_string(),
                    start: Some("1996-04-01".to_string()),
                    end: None,
                }],
                target: OdsRelationshipTarget {
                    ods_code: "SUCC03".to_string(),
                    name: Some("FLINTSHIRE UA".to_string()),
                    ..Default::default()
                },
            },
            OdsSuccessor {
                unique_succ_id: "clwyd_s4".to_string(),
                succ_type: "Successor".to_string(),
                dates: vec![OdsDate {
                    date_type: "Legal".to_string(),
                    start: Some("1996-04-01".to_string()),
                    end: None,
                }],
                target: OdsRelationshipTarget {
                    ods_code: "SUCC04".to_string(),
                    name: Some("WREXHAM UA".to_string()),
                    ..Default::default()
                },
            },
            OdsSuccessor {
                unique_succ_id: "clwyd_s5".to_string(),
                succ_type: "Successor".to_string(),
                dates: vec![OdsDate {
                    date_type: "Legal".to_string(),
                    start: Some("1996-04-01".to_string()),
                    end: None,
                }],
                target: OdsRelationshipTarget {
                    ods_code: "SUCC05".to_string(),
                    name: Some("POWYS UA".to_string()),
                    ..Default::default()
                },
            },
        ],
    });

    let clwyd_succs = vec![
        ("CONWY01", "CONWY UA"),
        ("SUCC02", "DENBIGHSHIRE UA"),
        ("SUCC03", "FLINTSHIRE UA"),
        ("SUCC04", "WREXHAM UA"),
        ("SUCC05", "POWYS UA"),
    ];
    for (code, name) in clwyd_succs {
        records.push(OdsRecord {
            ods_code: code.to_string(),
            name: name.to_string(),
            status: "active".to_string(),
            role: "GP Practice".to_string(),
            parent_organisation: None,
            region_code: None,
            root: None,
            assigning_authority_name: None,
            record_class: "org".to_string(),
            last_change_date: None,
            dates: vec![],
            geo_loc: None,
            contacts: vec![],
            roles: vec![OdsRole {
                id: "RO76".to_string(),
                code: Some("RO76".to_string()),
                display_name: Some("GP Practice".to_string()),
                unique_role_id: format!("uid_{code}"),
                primary_role: true,
                status: "active".to_string(),
                dates: vec![],
            }],
            relationships: vec![],
            successors: vec![],
        });
    }

    // 12. Inactive 001 with 5 successors (016, 018, 020, 022, 024)
    records.push(OdsRecord {
        ods_code: "001".to_string(),
        name: "LEGACY ORG 001".to_string(),
        status: "inactive".to_string(),
        role: "GP Practice".to_string(),
        parent_organisation: None,
        region_code: None,
        root: None,
        assigning_authority_name: None,
        record_class: "org".to_string(),
        last_change_date: None,
        dates: vec![],
        geo_loc: None,
        contacts: vec![],
        roles: vec![OdsRole {
            id: "RO76".to_string(),
            code: Some("RO76".to_string()),
            display_name: Some("GP Practice".to_string()),
            unique_role_id: "uid_001".to_string(),
            primary_role: true,
            status: "inactive".to_string(),
            dates: vec![],
        }],
        relationships: vec![],
        successors: vec![
            OdsSuccessor {
                unique_succ_id: "succ_001_1".to_string(),
                succ_type: "Successor".to_string(),
                dates: vec![OdsDate {
                    date_type: "Legal".to_string(),
                    start: Some("2010-01-01".to_string()),
                    end: None,
                }],
                target: OdsRelationshipTarget {
                    ods_code: "016".to_string(),
                    name: Some("SUCCESSOR 016".to_string()),
                    ..Default::default()
                },
            },
            OdsSuccessor {
                unique_succ_id: "succ_001_2".to_string(),
                succ_type: "Successor".to_string(),
                dates: vec![OdsDate {
                    date_type: "Legal".to_string(),
                    start: Some("2010-01-01".to_string()),
                    end: None,
                }],
                target: OdsRelationshipTarget {
                    ods_code: "018".to_string(),
                    name: Some("SUCCESSOR 018".to_string()),
                    ..Default::default()
                },
            },
            OdsSuccessor {
                unique_succ_id: "succ_001_3".to_string(),
                succ_type: "Successor".to_string(),
                dates: vec![OdsDate {
                    date_type: "Legal".to_string(),
                    start: Some("2010-01-01".to_string()),
                    end: None,
                }],
                target: OdsRelationshipTarget {
                    ods_code: "020".to_string(),
                    name: Some("SUCCESSOR 020".to_string()),
                    ..Default::default()
                },
            },
            OdsSuccessor {
                unique_succ_id: "succ_001_4".to_string(),
                succ_type: "Successor".to_string(),
                dates: vec![OdsDate {
                    date_type: "Legal".to_string(),
                    start: Some("2010-01-01".to_string()),
                    end: None,
                }],
                target: OdsRelationshipTarget {
                    ods_code: "022".to_string(),
                    name: Some("SUCCESSOR 022".to_string()),
                    ..Default::default()
                },
            },
            OdsSuccessor {
                unique_succ_id: "succ_001_5".to_string(),
                succ_type: "Successor".to_string(),
                dates: vec![OdsDate {
                    date_type: "Legal".to_string(),
                    start: Some("2010-01-01".to_string()),
                    end: None,
                }],
                target: OdsRelationshipTarget {
                    ods_code: "024".to_string(),
                    name: Some("SUCCESSOR 024".to_string()),
                    ..Default::default()
                },
            },
        ],
    });

    for code in ["016", "018", "020", "022", "024"] {
        records.push(OdsRecord {
            ods_code: code.to_string(),
            name: format!("SUCCESSOR {code}"),
            status: "active".to_string(),
            role: "GP Practice".to_string(),
            parent_organisation: None,
            region_code: None,
            root: None,
            assigning_authority_name: None,
            record_class: "org".to_string(),
            last_change_date: None,
            dates: vec![],
            geo_loc: None,
            contacts: vec![],
            roles: vec![OdsRole {
                id: "RO76".to_string(),
                code: Some("RO76".to_string()),
                display_name: Some("GP Practice".to_string()),
                unique_role_id: format!("uid_{code}"),
                primary_role: true,
                status: "active".to_string(),
                dates: vec![],
            }],
            relationships: vec![],
            successors: vec![],
        });
    }

    // Every table carries the object `ods make` embeds, as a release built from `ods trud
    // pull` does: the files are the release's whole record.
    // The fixture's `publication_date`: the release the object names, or 2026-07-31 for one
    // without provenance. A real build takes it from the XML's PublicationDate.
    let date = prov.and_then(|p| p.sources.first()).map(|s| s.version.clone()).unwrap_or_else(|| "2026-07-31".to_string());
    let date = date.as_str();
    let edges = build_succession_edges(&records);
    let (succ_closures, pred_closures) = compute_transitive_closures(&records, &edges);
    write_orgs(&dir, &records, &succ_closures, &pred_closures, prov, date, &|_| {}).expect("export orgs");
    write_roles(&dir, &records, prov, date, &|_| {}).expect("export roles");
    write_relationships(&dir, &records, prov, date, &|_| {}).expect("export relationships");
    write_successions(&dir, &records, prov, date, &|_| {}).expect("export successions");

    (tmp, dir)
}

/// A synthetic Parquet workspace with `count` GP practices, big enough that
/// `ods find --role RO76 --all` writes well over a pipe's 64 KB kernel buffer.
/// Used to exercise a stdout pipe closed mid-write (Task 4, backlog-top4).
#[allow(dead_code)]
pub fn setup_large_find_workspace(count: usize) -> (TempDir, PathBuf) {
    let tmp = TempDir::new().expect("create temp dir");
    let dir = tmp.path().to_path_buf();

    let records: Vec<OdsRecord> = (0..count)
        .map(|i| OdsRecord {
            ods_code: format!("Z{i:05}"),
            name: format!("SYNTHETIC BULK GP PRACTICE NUMBER {i:05} FOR BROKEN PIPE TEST"),
            status: "active".to_string(),
            role: "GP Practice".to_string(),
            parent_organisation: None,
            region_code: None,
            root: None,
            assigning_authority_name: None,
            record_class: "org".to_string(),
            last_change_date: Some("2026-01-01".to_string()),
            dates: vec![OdsDate {
                date_type: "Operational".to_string(),
                start: Some("2000-01-01".to_string()),
                end: None,
            }],
            geo_loc: Some(Location {
                address_lines: vec!["1 TEST STREET".to_string()],
                town: Some("TESTTOWN".to_string()),
                county: Some("TESTSHIRE".to_string()),
                postcode: Some(format!("TE{:02} 1AA", i % 100)),
                country: Some("ENGLAND".to_string()),
                uprn: None,
            }),
            contacts: vec![],
            roles: vec![OdsRole {
                id: "RO76".to_string(),
                code: Some("RO76".to_string()),
                display_name: Some("GP Practice".to_string()),
                unique_role_id: format!("uid_{i}"),
                primary_role: true,
                status: "active".to_string(),
                dates: vec![],
            }],
            relationships: vec![],
            successors: vec![],
        })
        .collect();

    let prov = ods::provenance::fixture_embedded("2026-07-31");

    let edges = build_succession_edges(&records);
    let (succ_closures, pred_closures) = compute_transitive_closures(&records, &edges);
    export_orgs(&dir, &records, &succ_closures, &pred_closures, Some(&prov), "2026-07-31").expect("export orgs");
    export_roles(&dir, &records, Some(&prov), "2026-07-31").expect("export roles");
    export_relationships(&dir, &records, Some(&prov), "2026-07-31").expect("export relationships");
    export_successions(&dir, &records, Some(&prov), "2026-07-31").expect("export successions");

    (tmp, dir)
}

#[allow(dead_code)]
pub const FIXTURE_MOCK_XML: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/mock_hscorgrefdata.xml"
);

/// Creates an in-memory zip file containing a single file with the given name and bytes.
#[allow(dead_code)]
pub fn create_inner_zip(filename: &str, content: &[u8]) -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(filename, options).unwrap();
        std::io::Write::write_all(&mut zip, content).unwrap();
        zip.finish().unwrap();
    }
    cursor.into_inner()
}

/// Creates a flat mock TRUD zip with HSCOrgRefData_Full_mock.xml at `dir.join(filename)`.
///
/// The entry is `Stored`, so the zip's bytes (and the SHA-256 snapshots print) don't depend on
/// which deflate backend `zip` was built with.
#[allow(dead_code)]
pub fn create_mock_trud_zip(dir: &Path, filename: &str) -> PathBuf {
    let zip_path = dir.join(filename);
    let zip_file = std::fs::File::create(&zip_path).unwrap();
    let mut zip_writer = zip::ZipWriter::new(zip_file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .last_modified_time(zip::DateTime::from_date_and_time(2026, 1, 1, 0, 0, 0).unwrap());
    zip_writer
        .start_file("HSCOrgRefData_Full_mock.xml", options)
        .unwrap();
    let xml_content = std::fs::read_to_string(FIXTURE_MOCK_XML).unwrap();
    std::io::Write::write_all(&mut zip_writer, xml_content.as_bytes()).unwrap();
    zip_writer.finish().unwrap();
    zip_path
}

/// An archive product with no organisations, for fixtures that are not about the archive,
/// published the same day as the full file beside it (`PublicationDate`, or none when it has none).
#[allow(dead_code)]
pub fn empty_archive_xml(publication_date: Option<&str>) -> String {
    let date = publication_date
        .map(|d| format!(r#"<PublicationDate value="{d}" />"#))
        .unwrap_or_default();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><OrgRefData><Manifest><Version value="2.0.0" />{date}<RecordCount value="0" /></Manifest><Organisations></Organisations></OrgRefData>"#
    )
}

/// The `PublicationDate` of the one XML file inside an inner zip's bytes, if it carries one.
fn inner_zip_publication_date(inner: &[u8]) -> Option<String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(inner)).ok()?;
    let entry = zip.by_index(0).ok()?;
    let reader = quick_xml::reader::Reader::from_reader(std::io::BufReader::new(entry));
    ods::ods_xml::parse_manifest_header(reader).ok()?.publication_date
}

/// Creates a nested mock TRUD zip (outer zip containing inner zips/files) at `outer_path`.
///
/// A TRUD release always holds `archive.zip` beside `fullfile.zip`, and `ods` requires both.
/// When `entries` has a `fullfile.zip` and no archive, an empty `archive.zip` is added, so a
/// fixture that isn't about the archive states only the full file.
#[allow(dead_code)]
pub fn create_nested_trud_zip(outer_path: &Path, entries: &[(&str, &[u8])]) {
    let file = std::fs::File::create(outer_path).unwrap();
    let mut outer_zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    for (name, data) in entries {
        outer_zip.start_file(*name, options).unwrap();
        std::io::Write::write_all(&mut outer_zip, data).unwrap();
    }
    let has_full = entries.iter().any(|(n, _)| n.to_lowercase().contains("fullfile"));
    let has_archive = entries.iter().any(|(n, _)| n.to_lowercase().contains("archive"));
    if has_full && !has_archive {
        let full = entries.iter().find(|(n, _)| n.to_lowercase().contains("fullfile")).map(|(_, d)| *d).unwrap_or_default();
        let xml = empty_archive_xml(inner_zip_publication_date(full).as_deref());
        outer_zip.start_file("archive.zip", options).unwrap();
        let archive = create_inner_zip("HSCOrgRefData_Archive_mock.xml", xml.as_bytes());
        std::io::Write::write_all(&mut outer_zip, &archive).unwrap();
    }
    outer_zip.finish().unwrap();
}

/// A release index in the old format: the same `$schema`, TRUD-named fields. `ods` refuses it.
#[allow(dead_code)]
pub const OLD_FORMAT_INDEX: &[u8] = br#"{
  "$schema": "https://ods.fyi/schema/releases.v1.json",
  "trud_signing_key_fingerprints": ["71ED5964BAE53E83556320A42BE59DADEE84BEB0"],
  "mirrors": [{ "url": "https://ods.fyi/v2/ods-data" }],
  "releases": [
    {
      "trud_release_date": "2026-09-25",
      "trud_release_sha256": "CA0FEE7512F593ADA1FA9B95BF1372B41911167DA463A98FECF33ADFD86697E5",
      "trud_release_filesize_bytes": 38138574,
      "datasets": []
    }
  ]
}"#;

/// The index built into ods with no release rows: a repository whose index has recorded nothing
/// yet, so a test's rows are the only ones, whatever `data/releases.v2.json` holds.
#[allow(dead_code)]
pub fn empty_index() -> ods::index::OdsReleaseIndex {
    ods::index::OdsReleaseIndex {
        releases: Vec::new(),
        ..baked_fixture()
    }
}

/// The ods that built every dataset row `make_v1_index` writes, unless a test sets its own.
#[allow(dead_code)]
pub const FIXTURE_TOOL_VERSION: &str = "0.1.0";
#[allow(dead_code)]
pub const FIXTURE_TOOL_GIT_SHA: &str = "0123456789abcdef0123456789abcdef01234567";

pub type DatasetFixture<'a> = (&'a str, &'a str);
pub type ReleaseEntryFixture<'a> = (&'a str, &'a str, u64, &'a [DatasetFixture<'a>]);

#[allow(dead_code)]
pub fn make_v1_index(
    releases: &[ReleaseEntryFixture],
) -> ods::index::OdsReleaseIndex {
    // Fixtures name a release's hash as TRUD writes it (upper-case hex) and a dataset by its
    // dataset version alone (`1.0.1`); the index holds `sha256:` + lower case, and
    // `<date>_<dataset version>`.
    let rel_objs: Vec<ods::index::Release> = releases
        .iter()
        .map(|(date, sha256, size, datasets)| {
            let ds_objs: Vec<ods::index::Dataset> = datasets
                .iter()
                .map(|(ver, dig)| ods::index::Dataset {
                    version: format!("{date}_{ver}"),
                    manifest_digest: dig.to_string(),
                    // A fixture size, same for every dataset this builds. A caller that cares
                    // about the number sets `.bytes` on the built index after.
                    bytes: 29_700_000,
                    tool_version: FIXTURE_TOOL_VERSION.to_string(),
                    tool_git_sha: FIXTURE_TOOL_GIT_SHA.to_string(),
                    doi: None,
                    withdrawn: None,
                })
                .collect();
            ods::index::Release {
                source: ods::index::SourceRelease {
                    version: date.to_string(),
                    hash: ods::provenance::prefixed_sha256(sha256),
                    bytes: *size,
                    issues: Vec::new(),
                },
                datasets: ds_objs,
            }
        })
        .collect();

    ods::index::OdsReleaseIndex {
        source: ods::index::IndexSource {
            signing_key_fingerprints: Some(vec!["71ED5964BAE53E83556320A42BE59DADEE84BEB0".to_string()]),
            ..ods::index::OdsReleaseIndex::default().source
        },
        releases: rel_objs,
        ..ods::index::OdsReleaseIndex::default()
    }
}

pub fn write_index_for_zip(dir: &Path, date: &str, zip_path: &Path) -> PathBuf {
    let sha256 = ods::provenance::compute_file_sha256(zip_path).unwrap();
    let file_size = std::fs::metadata(zip_path).unwrap().len();
    let index = make_v1_index(&[(
        date,
        &sha256,
        file_size,
        &[(
            "1.0.1",
            "sha256:0000000000000000000000000000000000000000000000000000000000000000",
        )],
    )]);
    let index_file = dir.join(format!("{date}_index.json"));
    std::fs::write(&index_file, serde_json::to_string_pretty(&index).unwrap()).unwrap();
    index_file
}

/// Creates a mock TRUD zip and writes a matching release index file next to it.
/// Returns (zip_path, index_path).
#[allow(dead_code)]
pub fn create_mock_trud_zip_with_index(
    dir: &Path,
    filename: &str,
    date: &str,
) -> (PathBuf, PathBuf) {
    let zip_path = create_mock_trud_zip(dir, filename);
    let index_path = write_index_for_zip(dir, date, &zip_path);
    (zip_path, index_path)
}

#[allow(dead_code)]
pub fn git_cmd(repo_dir: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new("git");
    cmd.current_dir(repo_dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z");
    cmd
}

/// The identity of an `ods` built from `repo_dir`'s current commit, at the version its tag
/// names: what `ods make release` would compile in, made explicit so a test doesn't depend on
/// the binary that happens to be running.
#[allow(dead_code)]
pub fn fixture_build_identity(repo_dir: &Path) -> ods::commands::make_release::BuildIdentity {
    let head_out = git_cmd(repo_dir).args(["rev-parse", "HEAD"]).output().unwrap();
    ods::commands::make_release::BuildIdentity {
        tool_version: env!("CARGO_PKG_VERSION").to_string(),
        git_sha: Some(String::from_utf8_lossy(&head_out.stdout).trim().to_string()),
        dirty: false,
    }
}

#[allow(dead_code)]
pub fn setup_synthetic_repo_and_release() -> (TempDir, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let rel_dir = tmp.path().join("releases").join("2026-07-31");
    let trud_dir = rel_dir.join("trud");
    std::fs::create_dir_all(&trud_dir).unwrap();

    let outer_zip_path = trud_dir.join("hscorgrefdataxml_data_7.0.0_20260731000001.zip");
    {
        let outer_file = std::fs::File::create(&outer_zip_path).unwrap();
        let mut outer_zip = zip::ZipWriter::new(outer_file);
        let options = zip::write::SimpleFileOptions::default()
            .last_modified_time(zip::DateTime::from_date_and_time(2026, 1, 1, 0, 0, 0).unwrap());
        outer_zip.start_file("dummy.txt", options).unwrap();
        std::io::Write::write_all(&mut outer_zip, b"dummy source zip").unwrap();
        outer_zip.finish().unwrap();
    }
    let zip_sha256 = ods::provenance::compute_file_sha256(&outer_zip_path).unwrap();

    // The files carry the release's provenance, as `ods make` writes it after `ods trud pull`.
    let embedded = ods::provenance::fixture_embedded_for("2026-07-31", &zip_sha256, 37_983_173);
    write_stub_parquet(&rel_dir.join("orgs.parquet"), Some(&embedded), "dummy orgs parquet content").unwrap();
    write_stub_parquet(&rel_dir.join("roles.parquet"), Some(&embedded), "dummy roles parquet content").unwrap();
    // NOTES.md sits in the release directory but is never a layer, proving `ods make oci` below
    // ignores everything but *.parquet.
    std::fs::write(rel_dir.join("NOTES.md"), b"# Release Notes\nTest release.").unwrap();

    // Create Cargo.toml and git repo
    std::fs::write(
        tmp.path().join("Cargo.toml"),
        format!("[package]\nname = \"ods\"\nversion = \"{}\"\n", env!("CARGO_PKG_VERSION")),
    )
    .unwrap();
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    std::fs::write(tmp.path().join("src").join("main.rs"), "fn main() {}\n").unwrap();

    let _ = git_cmd(tmp.path()).args(["init", "-b", "main"]).output();
    let _ = git_cmd(tmp.path()).args(["add", "."]).output();
    let _ = git_cmd(tmp.path())
        .args(["commit", "-m", "initial", "--no-gpg-sign"])
        .output();
    let tool_tag = format!("v{}", env!("CARGO_PKG_VERSION"));
    let _ = git_cmd(tmp.path()).args(["tag", "--no-sign", &tool_tag]).output();

    ods::provenance::write_trud_archive_package(
        &rel_dir,
        "2026-07-31",
        "hscorgrefdataxml_data_7.0.0_20260731000001.zip",
        &zip_sha256,
        37_983_173,
        &[],
    )
    .unwrap();

    // Create data/releases.v2.json in repo
    std::fs::create_dir_all(tmp.path().join("data")).unwrap();
    let init_index = empty_index();
    std::fs::write(
        tmp.path().join("data").join("releases.v2.json"),
        init_index.to_json_pretty().unwrap(),
    )
    .unwrap();

    // Generate OCI layout first via make oci
    ods::commands::make_oci::run(ods::commands::make_oci::Args {
        input: Some(rel_dir.clone()),
        ..Default::default()
    })
    .unwrap();

    (tmp, rel_dir)
}

#[allow(dead_code)]
pub fn setup_test_release_for_cite(withdrawn_reason: Option<&str>) -> (TempDir, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let rel_dir = tmp.path().join("releases").join("2026-08-31");
    let trud_dir = rel_dir.join("trud");
    std::fs::create_dir_all(&trud_dir).unwrap();

    let outer_zip_path = trud_dir.join("hscorgrefdataxml_data_7.0.0_20260831000001.zip");
    {
        let outer_file = std::fs::File::create(&outer_zip_path).unwrap();
        let mut outer_zip = zip::ZipWriter::new(outer_file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .last_modified_time(zip::DateTime::from_date_and_time(2026, 8, 31, 0, 0, 0).unwrap());
        outer_zip.start_file("dummy.txt", options).unwrap();
        std::io::Write::write_all(&mut outer_zip, b"dummy source zip").unwrap();
        outer_zip.finish().unwrap();
    }
    let zip_sha256 = ods::provenance::compute_file_sha256(&outer_zip_path).unwrap();

    // The file carries the release's provenance at dataset "1.0.1", not this build's own
    // `DATASET_VERSION`, as a release a later ods published would.
    let embedded = ods::provenance::TrudArchivePackage::for_trud_release(
        "2026-08-31",
        "hscorgrefdataxml_data_7.0.0_20260831000001.zip",
        &zip_sha256,
        37_983_173,
        &[],
    )
    .unwrap()
    .embedded("1.0.1")
    .unwrap();
    write_stub_parquet(&rel_dir.join("orgs.parquet"), Some(&embedded), "dummy orgs content").unwrap();

    let (manifest, _) = ods::commands::make_oci::build_manifest_from_dir(&rel_dir).unwrap();
    let manifest_digest = manifest.digest().unwrap();

    let mut index = make_v1_index(&[(
        "2026-08-31",
        &zip_sha256,
        1_000_000,
        &[("1.0.1", &manifest_digest)],
    )]);
    // The ods that built this dataset, as its index row records it
    index.releases[0].datasets[0].tool_version = "0.4.3".to_string();
    index.releases[0].datasets[0].tool_git_sha = "ab4332f4d75bfdc01814e03458d9dc4db20494cb".to_string();
    if let Some(reason) = withdrawn_reason {
        index.releases[0].datasets[0].withdrawn = Some(reason.to_string());
    }
    let index_bytes = serde_json::to_vec_pretty(&index).unwrap();
    ods::index::OdsReleaseIndex::save_to_workspace_bytes(&index_bytes, tmp.path()).unwrap();

    // Prevent day-count staleness nudge in snapshots and tests by ensuring
    // 2026-08-31 is not the newest local release in the workspace
    let future_rel = tmp.path().join("releases").join("2099-01-01");
    std::fs::create_dir_all(&future_rel).unwrap();

    (tmp, rel_dir)
}

/// Records known source issues on the first release row of the workspace cache at `workspace`,
/// as a maintainer adds them to `data/releases.v2.json` by hand.
#[allow(dead_code)]
pub fn add_source_issues(workspace: &Path, issues: &[&str]) {
    let mut index = ods::index::OdsReleaseIndex::load_from_workspace(workspace).unwrap().unwrap();
    index.releases[0].source.issues = issues.iter().map(|i| i.to_string()).collect();
    ods::index::OdsReleaseIndex::save_to_workspace_bytes(index.to_json_pretty().unwrap().as_bytes(), workspace).unwrap();
}

/// A release directory holding NHS's four files for `date`, in the shape `ods trud pull` leaves
/// them, with a `trud/datapackage.json` that agrees with the zip: everything a source bundle checks.
/// The bytes are fixed by `date`, so two calls for one date give the same files.
#[allow(dead_code)]
pub fn create_source_release(workspace: &Path, date: &str) -> PathBuf {
    create_source_release_stamped(workspace, date, &date.replace('-', ""))
}

/// As `create_source_release`, but the zip's filename carries `stamp` (`YYYYMMDD`) where TRUD's
/// release date is `date`: NHS's filename date and TRUD's release date don't always agree.
#[allow(dead_code)]
pub fn create_source_release_stamped(workspace: &Path, date: &str, stamp: &str) -> PathBuf {
    use base64::Engine;
    use sha1::Digest as _;

    let release_dir = workspace.join("releases").join(date);
    let trud_dir = release_dir.join("trud");
    std::fs::create_dir_all(&trud_dir).unwrap();

    let compact = stamp;
    let zip_name = format!("hscorgrefdataxml_data_7.0.0_{compact}000001.zip");
    let zip_bytes = format!("zip bytes for {date}").into_bytes();
    std::fs::write(trud_dir.join(&zip_name), &zip_bytes).unwrap();

    let sha1 = base64::engine::general_purpose::STANDARD.encode(sha1::Sha1::digest(&zip_bytes));
    std::fs::write(
        trud_dir.join(format!("trud_hscorgrefdataxml_data_7.0.0_{compact}000001.xml")),
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<FCIV>\n<FILE_ENTRY><name>{zip_name}</name><SHA1>{sha1}</SHA1></FILE_ENTRY></FCIV>"
        ),
    )
    .unwrap();
    let signature = trud_dir.join(format!("trud_hscorgrefdataxml_data_7.0.0_{compact}000001.xml.asc"));
    std::fs::write(&signature, format!("signature bytes for {date}")).unwrap();
    let key = trud_dir.join("trud-public-key-2013-04-01.pgp");
    std::fs::write(&key, b"NHS's public key bytes").unwrap();

    ods::provenance::write_trud_archive_package(
        &release_dir,
        date,
        &zip_name,
        &ods::provenance::compute_file_sha256(&trud_dir.join(&zip_name)).unwrap(),
        zip_bytes.len() as u64,
        &[
            ("checksum", "application/xml", trud_dir.join(format!("trud_hscorgrefdataxml_data_7.0.0_{compact}000001.xml"))),
            ("signature", "application/pgp-signature", signature),
            ("key", "application/pgp-keys", key),
        ],
    )
    .unwrap();
    release_dir
}

#[allow(dead_code)]
pub fn setup_cite_case_workspace(case_variant: &str) -> (TempDir, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let ws_root = tmp.path().join("ods_data");
    let rel_dir = ws_root.join("releases").join("2026-08-28");
    std::fs::create_dir_all(&rel_dir).unwrap();

    // Prevent day-count staleness notice
    let future_rel = ws_root.join("releases").join("2099-01-01");
    std::fs::create_dir_all(&future_rel).unwrap();

    let pub_archive_sha = "ABDD194B1569D5FF3CDD81D618847F05642BD43C5B15D6CD43D8289B7466D801";

    let this_archive_sha = match case_variant {
        "B" => "1111111111111111111111111111111111111111111111111111111111111111",
        _ => pub_archive_sha,
    };

    let this_dataset_version = match case_variant {
        "C" => "0.3.0",
        _ => "0.1.0",
    };

    // The object each case's files carry; `no_prov` is a `--force` build's.
    let embedded_at = |sha: &str, version: &str| {
        ods::provenance::TrudArchivePackage::for_trud_release("2026-08-28", "archive.zip", sha, 38064419, &[])
            .unwrap()
            .embedded(version)
            .unwrap()
    };
    let embedded = match case_variant {
        "no_prov" => None,
        _ => Some(embedded_at(this_archive_sha, this_dataset_version)),
    };
    let orgs_content = match case_variant {
        "F" => "different orgs content for F",
        _ => "dummy orgs content",
    };
    write_stub_parquet(&rel_dir.join("orgs.parquet"), embedded.as_ref(), orgs_content).unwrap();
    // Case D: a second file carrying a different object, so the files don't agree on what
    // release they are.
    if case_variant == "D" {
        write_stub_parquet(
            &rel_dir.join("roles.parquet"),
            Some(&embedded_at(pub_archive_sha, "9.9.9")),
            "dummy roles content",
        )
        .unwrap();
    }

    // Reference published directory to compute published manifest digest
    let ref_dir = tmp.path().join("ref_dir");
    std::fs::create_dir_all(&ref_dir).unwrap();
    write_stub_parquet(&ref_dir.join("orgs.parquet"), Some(&embedded_at(pub_archive_sha, "0.1.0")), "dummy orgs content").unwrap();
    let (ref_manifest, _) = ods::commands::make_oci::build_manifest_from_dir(&ref_dir).unwrap();
    let published_manifest_digest = ref_manifest.digest().unwrap();

    let mut index = make_v1_index(&[(
        "2026-08-28",
        pub_archive_sha,
        1_000_000,
        &[("0.1.0", &published_manifest_digest)],
    )]);
    index.releases[0].datasets[0].tool_version = "0.2.0".to_string();

    if case_variant == "A" {
        index.releases.clear();
    }

    let index_bytes = serde_json::to_vec_pretty(&index).unwrap();
    ods::index::OdsReleaseIndex::save_to_workspace_bytes(&index_bytes, &ws_root).unwrap();

    (tmp, rel_dir)
}

/// The bytes of a stub Parquet file carrying the object `ods make` embeds for a release of
/// `date`, built from an archive with SHA-256 `sha`, at dataset `version`; `content` makes the
/// bytes differ between files.
#[allow(dead_code)]
pub fn fixture_parquet_bytes(date: &str, sha: &str, version: &str, content: &str) -> Vec<u8> {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("stub.parquet");
    write_fixture_parquet(&path, date, sha, version, content);
    std::fs::read(&path).unwrap()
}

/// Writes `fixture_parquet_bytes`' file to `path`.
#[allow(dead_code)]
pub fn write_fixture_parquet(path: &Path, date: &str, sha: &str, version: &str, content: &str) {
    let embedded = ods::provenance::TrudArchivePackage::for_trud_release(date, "archive.zip", sha, 37_983_173, &[])
        .unwrap()
        .embedded(version)
        .unwrap();
    write_stub_parquet(path, Some(&embedded), content).unwrap();
}
