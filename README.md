# Retro Fetcher

Retro Fetcher is a free, open-source Rust app for finding, downloading, and verifying missing files in retro game collections. It will take a DAT or FixDAT through one reviewable download queue and can share that queue as a portable plan.

Retro Distro users will be able to open a FixDAT export in Retro Fetcher and bring the verified files back for import. Internet Archive is the first planned built-in provider.

## Development

Install stable Rust. To preview a UTF-8 Logiqx DAT or Retro Distro FixDAT, save it as a portable plan, and reopen that plan, run these commands from the repository root.

```sh
cargo run --locked -- preview-dat collection.dat
cargo run --locked -- plan collection.dat plan.json
cargo run --locked -- preview plan.json
```

A plan records the input catalog fingerprint, expected files, and their metadata. Preview shows unresolved sources and entries that need review. Save each plan to a new filename. DAT and plan files can be up to 64 MiB and contain up to 500,000 set and component records in total.

See the [design](docs/superpowers/specs/2026-12-02-retro-fetcher-design.md) for the download workflow and [Contributing](CONTRIBUTING.md) for the development checks.
