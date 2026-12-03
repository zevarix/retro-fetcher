# Retro Fetcher repository bootstrap plan

**Goal**

Create the public `zevarix/retro-fetcher` repository and verify its initial Rust scaffold and contributor workflow.

**Design**

[Retro Fetcher design](../specs/2026-12-02-retro-fetcher-design.md)

## Scope and files

| Path | Purpose |
|---|---|
| `README.md` | Introduce the standalone app and explain how to run the scaffold. |
| `AGENTS.md` and `CONTRIBUTING.md` | Define project scope, readable Rust, and a short contributor self-review. |
| `.github/pull_request_template.md` | Ask contributors what changed, how they checked it, and whether they read the diff. |
| `Cargo.toml`, `Cargo.lock`, `src/main.rs` | Define one dependency-free Rust binary and read its version from Cargo metadata. |
| `.tailor.yml`, `LICENSE`, and `SECURITY.md` | Apply a reviewed set of repository settings and community files. |
| `docs/superpowers/specs/2026-12-02-retro-fetcher-design.md` | Record the approved standalone app design. |

## Review focus

- Verify the target owner, exact name, and public visibility through GitHub.
- Check the Tailor preview for license, settings, and workflow effects before applying it.
- Preserve the project’s contributor guidance and pull request template when applying Tailor.
- Compare the running binary’s version line with the package version.
- Review the entire candidate commit and confirm the published `main` and work queue match it.

## Initialize and qualify the repository

- [ ] Verify the GitHub identity and target, then create the public repository.
- [ ] Create the project files in a new checkout. The `retro-fetcher` binary prints its name and Cargo package version.
- [ ] Review the selected Tailor changes with `tailor baste`, then apply the reviewed preview.
- [ ] Check the first commit on the Windows Rust toolchain with `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, and `cargo run --locked`.
- [ ] Self-review the exact candidate against its design and the RCS revision consulted. Inspect the committed tree before pushing `main`.
- [ ] Verify GitHub readback and open the initial DAT and plan, Internet Archive discovery, transfer and verification, and desktop work items.

The first feature milestone has its own implementation work items. It starts with a shared plan that the built-in Internet Archive adapter can replay and verify on another installation.
