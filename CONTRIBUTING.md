# Contributing

For an introduction to the shared core, desktop and CLI workflow, and source
ownership, read the [contributor workflow guide](docs/contributor-workflow.md).

Keep Rust code easy to follow. Use clear names, keep functions focused, and explain behavior a reader cannot infer from the code. Add an abstraction when it gives the code a clearer job.

For a Rust change, these checks run with the standard Rust toolchain.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Read your diff before asking for review. In the pull request, say what changed and how you checked it. Include any important case you could not verify.

We use [Rust Coding Standards](https://github.com/zevarix/rust-coding-standards/blob/main/docs/standards.md) for new and changed Rust. The [maintainer and agent guide](AGENTS.md) covers the checks and review record used before merging.
