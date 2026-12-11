# Contributing

For an introduction to the shared core, desktop and CLI workflow, and source
ownership, read the [contributor workflow guide](docs/contributor-workflow.md).

## Set up a source checkout

The desktop crate declares Rust **1.100** as its minimum in
[gui/Cargo.toml](gui/Cargo.toml). Use an installed toolchain that supports the
locked dependencies, and retain `Cargo.lock` when reproducing a build. Native
platform prerequisites and the launch command are in [Desktop](README.md#desktop).
For a distributable candidate with an exact source revision and executable
checksums, use [Build and check a candidate](docs/candidate-build.md).

Keep Rust code easy to follow. Use clear names, keep functions focused, and
explain behavior a reader cannot infer from the code. Add an abstraction when it
gives the code a clearer job.

## Check the affected packages

Run these commands from the repository root for shared-core and CLI changes:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

[Cargo.toml](Cargo.toml) sets `default-members = ["."]`. The default Clippy and
test commands cover the core/CLI package; they do not check the desktop crate.
Formatting with `--all` covers the workspace. For desktop changes, or shared
changes that affect a desktop call path, also run:

```sh
cargo clippy --locked -p retro-fetcher-desktop --all-targets -- -D warnings
cargo test --locked -p retro-fetcher-desktop
```

Use relevant focused tests while developing. The full desktop package includes
platform-specific tests, including a separate macOS picker/edit-menu harness.
Passing automated tests does not establish native layout, keyboard access, file
chooser behavior, or responsiveness. For a UI change, exercise the affected flow
in an identified native build and record the platforms and states actually
checked. Follow the owning issue's acceptance scope; the
[approved layout design](docs/design/2026-12-08-layout-alternatives/DESIGN.md)
records the current redesign direction.

## Optional verification proofs

With [Kani](https://model-checking.github.io/kani/install-guide.html) installed,
run this from the repository root. The command was tested with Kani 0.68.0
on x86-64 Linux.

```sh
kani proofs/verification.rs --output-format terse
```

Expect four successful [proofs](proofs/verification.rs). They import the
[production calculations](src/verification/bounds.rs) directly.

- `verification_read_limit` checks that reads fit the 64 KiB buffer and can
  probe for an extra byte even when the expected size has been reached.
- `verification_chunk_end` checks the next byte count before a chunk is
  hashed or written. The count must fit the read request and the expected size.
- `verification_zip_directory` checks the 32 MiB central directory limit and
  rejects positions before the directory start.
- `verification_seven_zip_visits` checks the number of metadata visits charged
  for a 7z block, including repeated file indexes.

These proofs cover arithmetic. Run `cargo test --locked` for reader behavior,
archive decoding, digest checks and publication. Ordinary builds and tests
do not require Kani.

## Review documentation and the final diff

For documentation changes, check link targets and verify command arguments and
behavior claims against their owning implementation. Keep editable diagram
sources with their exports and follow the
[diagram regeneration instructions](docs/contributor-workflow.md#maintain-the-diagram)
when changing the workflow visual. Identify screenshots by build and platform;
design studies and placeholders should remain labelled as such.

For a maintained page or site change, follow the
[documentation site instructions](website/README.md) and run `npm run build`
from `website/`. This builds the search index and checks generated local links,
assets, and anchors. Check affected site interactions in a browser as well.

Read your complete diff before asking for review. In the pull request, say what
changed and how you checked it. Include the source revision, relevant tools or
platforms, and any important case you could not verify.

We use [Rust Coding Standards](https://github.com/zevarix/rust-coding-standards/blob/main/docs/standards.md) for new and changed Rust. The [maintainer and agent guide](AGENTS.md) covers the checks and review record used before merging.
