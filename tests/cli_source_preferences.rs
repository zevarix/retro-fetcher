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

    let fresh = download(&approval, &absent)?;
    assert!(!fresh.status.success());
    assert!(String::from_utf8_lossy(&fresh.stderr).contains("disabled in Sources"));
    assert!(!workspace.exists());

    fs::write(
        &preferences,
        br#"{"schema_version":1,"sources":[{"id":"internet_archive_items","enabled":true}]}"#,
    )?;
    let allowed = download(&approval, &preferences)?;
    assert!(
        allowed.status.success(),
        "{}",
        String::from_utf8_lossy(&allowed.stderr)
    );
    let report = String::from_utf8_lossy(&allowed.stdout);
    assert!(
        report.contains("0 verified, 0 skipped, 0 unresolved, 1 needing review, 0 failed"),
        "{report}"
    );
    let preview = Command::new(env!("CARGO_BIN_EXE_retro-fetcher"))
        .arg("preview")
        .arg(&plan)
        .output()?;
    assert!(preview.status.success());
    let review = String::from_utf8_lossy(&preview.stdout);
    assert!(
        review.contains("0 selected, 0 skipped, 0 unresolved, 1 needing review"),
        "{review}"
    );
    assert!(
        review.contains("0 known bytes across 0 transfers"),
        "{review}"
    );
    assert!(workspace.is_dir());
    assert_eq!(fs::read(&plan)?, bytes);
    Ok(())
}

#[test]
fn cli_selects_a_tied_https_manifest_candidate_by_its_exact_ids() -> io::Result<()> {
    use serde_json::{Value, json};

    let directory = tempfile::tempdir()?;
    let dat = directory.path().join("catalog.dat");
    let plan = directory.path().join("review.json");
    let selected = directory.path().join("selected.json");
    let sources = directory.path().join("sources.json");
    let first = directory.path().join("local-first-manifest.json");
    let second = directory.path().join("local-second-manifest.json");
    let digest = hex::encode(Sha256::digest(b"test"));
    fs::write(
        &dat,
        format!(
            r#"<datafile><game name="Sample"><rom name="sample.gb" size="4" sha256="{digest}"/></game></datafile>"#
        ),
    )?;
    let asset = |id: &str, name: &str, size| {
        json!({"id": id, "name": name, "size": size, "sha256": digest,
               "url": format!("https://downloads.example.test/{id}?sig=temporary-secret")})
    };
    fs::write(
        &first,
        serde_json::to_vec(&json!({"schema_version": 1, "id": "first",
            "files": [asset("shared", "sample.gb", 4)]}))?,
    )?;
    fs::write(
        &second,
        serde_json::to_vec(&json!({"schema_version": 1, "id": "second",
            "files": [asset("also-ranked", "sample.gb", 4), asset("shared", "sample.gb", 4),
                      asset("lower-ranked", "Sample.zip", 64), asset("wrong-size", "sample.gb", 5)]}))?,
    )?;
    let write_settings = |enabled| {
        let host = ["downloads.example.test"];
        let settings = json!({"schema_version": 1, "sources": [{
            "id": "custom_https", "enabled": enabled, "scope": {"https_manifests": [
                {"id": "first", "path": first, "hosts": host},
                {"id": "second", "path": second, "hosts": host}
            ]}
        }]});
        fs::write(&sources, serde_json::to_vec(&settings)?)
    };
    write_settings(true)?;
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_retro-fetcher"));
        command.env("RETRO_FETCHER_SOURCE_PREFERENCES", &sources);
        command
    };
    let opened = command().arg("plan").arg(&dat).arg(&plan).output()?;
    assert!(
        opened.status.success(),
        "{}",
        String::from_utf8_lossy(&opened.stderr)
    );
    let original = fs::read(&plan)?;
    let compared = command().arg("compare").arg(&plan).arg("1").output()?;
    assert!(
        compared.status.success(),
        "{}",
        String::from_utf8_lossy(&compared.stderr)
    );
    let compared = String::from_utf8_lossy(&compared.stdout);
    assert_eq!(compared.matches("Manifest asset shared").count(), 2);
    assert!(compared.contains("Manifest asset also-ranked"));
    assert!(!compared.contains("temporary-secret"));

    // Explicit selection can still work if an unrelated catalog stops being readable.
    fs::remove_file(&first)?;
    let select = |destination: &Path, manifest: &str, asset: &str| {
        command()
            .arg("select")
            .arg(&plan)
            .arg(destination)
            .args(["--choose-manifest", "1", manifest, asset])
            .output()
    };
    let accepted = select(&selected, "second", "shared")?;
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    assert!(!String::from_utf8_lossy(&accepted.stdout).contains("\"first\""));
    let saved = fs::read_to_string(&selected)?;
    assert!(!saved.contains("local-second-manifest.json"));
    assert!(!saved.contains("downloads.example.test"));
    assert!(!saved.contains("temporary-secret"));
    let saved: Value = serde_json::from_str(&saved)?;
    let row = &saved["sets"][0]["roms"][0];
    assert_eq!(
        row["source"],
        json!({"https_manifest": {"manifest_id": "second", "asset_id": "shared",
            "name": "sample.gb", "size": 4, "sha256": digest}})
    );
    assert_eq!(row["evidence"], "sha256");

    let rejected_plan = directory.path().join("rejected.json");
    for (manifest, asset, reason) in [
        ("absent", "shared", "not configured in Sources"),
        ("second", "absent", "not among the ranked candidates"),
        ("second", "lower-ranked", "not among the ranked candidates"),
        ("second", "wrong-size", "not among the ranked candidates"),
    ] {
        let rejected = select(&rejected_plan, manifest, asset)?;
        assert!(!rejected.status.success(), "accepted {manifest}/{asset}");
        assert!(
            String::from_utf8_lossy(&rejected.stderr).contains(reason),
            "{manifest}/{asset}: {}",
            String::from_utf8_lossy(&rejected.stderr)
        );
        assert!(!rejected_plan.exists());
    }
    write_settings(false)?;
    let disabled = select(&rejected_plan, "second", "shared")?;
    assert!(!disabled.status.success());
    assert!(String::from_utf8_lossy(&disabled.stderr).contains("disabled in Sources"));
    assert!(!rejected_plan.exists());
    assert_eq!(fs::read(&plan)?, original);
    Ok(())
}
