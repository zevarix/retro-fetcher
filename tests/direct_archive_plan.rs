use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Output};

fn cli(arguments: &[&Path]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_retro-fetcher"))
        .args(arguments)
        .output()
}

#[test]
fn direct_archive_plans_keep_exact_locators_when_files_are_skipped_and_restored() -> io::Result<()>
{
    let temp = tempfile::tempdir()?;
    let plan = temp.path().join("preview.json");
    let reviewed = temp.path().join("reviewed.json");
    fs::write(
        &plan,
        r#"{"schema_version":3,"kind":"archive_files",
        "catalog":{"sha256":"0000000000000000000000000000000000000000000000000000000000000000","header":{"name":"sample"}},
        "sets":[{"name":"sample","roms":[{"name":"nested/Example.zip","size":4,"hashes":{},"skipped":true,
        "source":{"internet_archive":{"item_id":"sample","file_path":"nested/Example.zip","file_size":4,"file_md5":"098f6bcd4621d373cade4e832627b4f6"}}}]}]}"#,
    )?;
    let output = cli(&[
        Path::new("select"),
        &plan,
        &reviewed,
        Path::new("--restore"),
        Path::new("1"),
    ])?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let preview = cli(&[Path::new("preview"), &reviewed])?;
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let summary = String::from_utf8_lossy(&preview.stdout);
    assert!(summary.contains("Archive files"), "{summary}");
    assert!(summary.contains("nested/Example.zip"), "{summary}");
    assert!(
        summary.contains("1 selected, 0 skipped, 0 unresolved"),
        "{summary}"
    );
    assert!(
        summary.contains("listed MD5 098f6bcd4621d373cade4e832627b4f6"),
        "{summary}"
    );
    assert!(!summary.contains("DAT SHA-256"), "{summary}");
    Ok(())
}

#[test]
fn ordinary_file_selection_refuses_colliding_portable_paths_before_saving() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let plan = temp.path().join("preview.json");
    let reviewed = temp.path().join("reviewed.json");
    for names in [
        ["nested/A.bin", "nested/a.bin"],
        ["nested/File", "nested/file/child"],
    ] {
        let rows = names.map(|name| {
            serde_json::json!({
                "name": name, "size": 4, "hashes": {}, "skipped": true,
                "source": {"internet_archive": {
                    "item_id": "sample", "file_path": name, "file_size": 4,
                    "file_md5": "098f6bcd4621d373cade4e832627b4f6"
                }}
            })
        });
        let data = serde_json::json!({
            "schema_version": 3, "kind": "archive_files",
            "catalog": {"sha256":"0".repeat(64),"header":{"name":"sample"}},
            "sets":[{"name":"sample","roms":rows}]
        });
        fs::write(&plan, serde_json::to_vec(&data).map_err(io::Error::other)?)?;
        let selection = cli(&[
            Path::new("select"),
            &plan,
            &reviewed,
            Path::new("--keep"),
            Path::new("1,2"),
        ])?;
        assert!(!selection.status.success());
        assert!(String::from_utf8_lossy(&selection.stderr).contains("output paths conflict"));
        assert!(!reviewed.exists());
    }
    Ok(())
}
