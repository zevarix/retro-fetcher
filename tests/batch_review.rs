use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Output};

fn run(paths: &[&Path], options: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_retro-fetcher"))
        .args(paths)
        .args(options)
        .output()
}

#[test]
fn selected_skipped_and_review_rows_survive_on_another_installation() -> io::Result<()> {
    let origin = tempfile::tempdir()?;
    let recipient = tempfile::tempdir()?;
    let saved = origin.path().join("original.json");
    let edited = origin.path().join("shared.json");
    fs::write(
        &saved,
        r#"{"schema_version":1,"catalog":{"sha256":"0000000000000000000000000000000000000000000000000000000000000000","header":{"name":"Example"}},"sets":[{"name":"Set","roms":[
            {"name":"Selected.bin","size":4,"hashes":{"md5":"098f6bcd4621d373cade4e832627b4f6"},"source":{"internet_archive":{"item_id":"example","file_path":"nested/Selected.bin","file_size":4,"file_md5":"098f6bcd4621d373cade4e832627b4f6"}}},
            {"name":"=Skipped.bin","size":4,"hashes":{}},
            {"name":"Unresolved.bin","size":8,"hashes":{}}
        ]}]}"#,
    )?;
    let original = fs::read(&saved)?;
    let selection = run(&[Path::new("select"), &saved, &edited], &["--skip", "2"])?;
    assert!(
        selection.status.success(),
        "{}",
        String::from_utf8_lossy(&selection.stderr)
    );
    assert_eq!(fs::read(&saved)?, original);

    let imported = recipient.path().join("received.json");
    fs::copy(edited, &imported)?;
    let preview = run(&[Path::new("preview"), &imported], &[])?;
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let review = String::from_utf8_lossy(&preview.stdout);
    assert!(review.contains("Plan version 2"), "{review}");
    assert!(review.contains("nested/Selected.bin"), "{review}");
    assert!(review.contains("Skipped by review"), "{review}");
    assert!(review.contains("Unresolved.bin"), "{review}");
    assert!(
        review.contains("1 selected, 1 skipped, 0 unresolved, 1 needing review"),
        "{review}"
    );

    let csv = recipient.path().join("review.csv");
    let export = run(&[Path::new("export-csv"), &imported, &csv], &[])?;
    assert!(
        export.status.success(),
        "{}",
        String::from_utf8_lossy(&export.stderr)
    );
    let report = fs::read_to_string(csv)?;
    assert!(report.contains("nested/Selected.bin"));
    assert!(report.contains("\"'=Skipped.bin\""));
    Ok(())
}

#[test]
fn csv_distinguishes_unverified_dat_rows_from_rows_that_need_a_source() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let dat = root.path().join("example.dat");
    let plan = root.path().join("example.json");
    let csv = root.path().join("example.csv");
    fs::write(
        &dat,
        r#"<datafile><game name="Example">
            <rom name="nodump.bin" size="4" md5="098f6bcd4621d373cade4e832627b4f6" status="nodump"/>
            <rom name="unselected.bin" size="4" md5="098f6bcd4621d373cade4e832627b4f6"/>
        </game></datafile>"#,
    )?;
    let saved = run(&[Path::new("plan"), &dat, &plan], &[])?;
    assert!(
        saved.status.success(),
        "{}",
        String::from_utf8_lossy(&saved.stderr)
    );
    let preview = run(&[Path::new("preview"), &plan], &[])?;
    assert!(preview.status.success());
    let review = String::from_utf8_lossy(&preview.stdout);
    assert!(
        review.contains("0 selected, 0 skipped, 1 unresolved, 1 needing review"),
        "{review}"
    );
    let exported = run(&[Path::new("export-csv"), &plan, &csv], &[])?;
    assert!(
        exported.status.success(),
        "{}",
        String::from_utf8_lossy(&exported.stderr)
    );
    let report = fs::read_to_string(csv)?;
    assert!(
        report.contains("\"nodump.bin\",\"4\",\"needs_review\""),
        "{report}"
    );
    assert!(
        report.contains("\"unselected.bin\",\"4\",\"unresolved\""),
        "{report}"
    );
    Ok(())
}
