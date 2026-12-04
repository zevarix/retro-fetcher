use std::path::Path;
use std::process::Command;

fn main() {
    for path in [
        "build.rs",
        "assets/retro-fetcher.rc",
        "assets/retro-fetcher.ico",
        "src",
        "Cargo.toml",
        "../src",
        "../Cargo.toml",
        "../Cargo.lock",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    println!("cargo:rerun-if-env-changed=RETRO_FETCHER_BUILD_REVISION");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/retro-fetcher.rc", embed_resource::NONE)
            .manifest_required()
            .expect("could not embed the Retro Fetcher desktop icon");
    }

    let repository = Path::new("..");
    let (revision, dirty) = if repository.join(".git").exists() {
        let branch = git_output(repository, &["symbolic-ref", "--quiet", "HEAD"]);
        for name in ["HEAD", "index", "packed-refs"]
            .into_iter()
            .chain(branch.as_deref())
        {
            if let Some(path) = git_output(
                repository,
                &["rev-parse", "--path-format=absolute", "--git-path", name],
            ) && (Path::new(&path).exists() || name.starts_with("refs/"))
            {
                println!("cargo:rerun-if-changed={path}");
            }
        }
        (
            git_output(repository, &["rev-parse", "HEAD"]),
            git_output(
                repository,
                &["status", "--porcelain", "--untracked-files=normal"],
            )
            .is_some_and(|status| !status.is_empty()),
        )
    } else {
        (std::env::var("RETRO_FETCHER_BUILD_REVISION").ok(), false)
    };

    let revision = revision
        .as_deref()
        .filter(|revision| {
            revision.len() == 40 && revision.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        .unwrap_or("unknown");
    println!("cargo:rustc-env=RETRO_FETCHER_BUILD_REVISION={revision}");
    println!("cargo:rustc-env=RETRO_FETCHER_BUILD_DIRTY={dirty}");
}

fn git_output(repository: &Path, arguments: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .current_dir(repository)
        .arg("--no-optional-locks")
        .args(arguments)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout)
        .ok()
        .map(|value| value.trim().to_owned())
}
