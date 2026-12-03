use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Output};

use sha2::{Digest, Sha256};

#[test]
fn cli_download_respects_local_source_settings_and_plan_approval() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let plan = directory.path().join("reviewed.json");
    // The row lacks a DAT digest, so a permitted run exercises workspace admission
    // and review reporting without making a network request.
    let bytes = br#"{
        "schema_version": 1,
        "catalog":{"sha256":"0000000000000000000000000000000000000000000000000000000000000000",
            "header":{"name":"Test","description":null,"version":null,"author":null}},
        "sets":[{"name":"Sample","description":null,"clone_of":null,"rom_of":null,
            "sample_of":null,"roms":[{"name":"sample.bin","size":4,"hashes":{},"merge":null,
            "status":null,"source":{"internet_archive":{"item_id":"public-item",
            "file_path":"Exact Folder/Sample.bin","file_size":4,
            "file_md5":"0123456789abcdef0123456789abcdef"}}}]}]
    }"#;
    fs::write(&plan, bytes)?;
    let approval = hex::encode(Sha256::digest(bytes));

    let preferences = directory.path().join("sources.json");
    let workspace = directory.path().join("workspace");
    let download = |approval: &str, preferences: &Path| -> io::Result<Output> {
        Command::new(env!("CARGO_BIN_EXE_retro-fetcher"))
            .env("RETRO_FETCHER_SOURCE_PREFERENCES", preferences)
            .arg("download")
            .arg(&plan)
            .arg("--workspace")
            .arg(&workspace)
            .arg("--approve")
            .arg(approval)
            .output()
    };
    fs::write(
        &preferences,
        br#"{"schema_version":1,"sources":[{"id":"internet_archive_items","enabled":false}]}"#,
    )?;
    let rejected = download(&approval, &preferences)?;
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("disabled in Sources"));
    assert!(!workspace.exists());

    let absent = directory.path().join("new-install-sources.json");
    let rejected = download("different-approval", &absent)?;
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("differs from the approval"));
    assert!(!workspace.exists());

    let allowed = download(&approval, &absent)?;
    assert!(
        allowed.status.success(),
        "{}",
        String::from_utf8_lossy(&allowed.stderr)
    );
    assert!(String::from_utf8_lossy(&allowed.stdout).contains("1 skipped"));
    assert!(workspace.is_dir());
    assert_eq!(fs::read(&plan)?, bytes);
    Ok(())
}
