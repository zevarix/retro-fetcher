# Retro Fetcher

Retro Fetcher is a free, open-source Rust app for finding, downloading, and verifying missing files in retro game collections. It will take a DAT or FixDAT through one reviewable download queue and can share that queue as a portable plan.

Retro Distro users will be able to open a FixDAT export in Retro Fetcher and bring the verified files back for import. Internet Archive is the first planned built-in provider.

## Development

This repository starts with a small Cargo scaffold. Install stable Rust, then run the binary from the repository root.

```sh
cargo run --locked
```

The scaffold prints the app name and package version. See the [design](docs/superpowers/specs/2026-12-02-retro-fetcher-design.md) for the planned workflow and [Contributing](CONTRIBUTING.md) for the development checks.
