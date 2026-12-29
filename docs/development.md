# Development guide

## Build and test

Use a Mac with [Rex](https://www.superlogical.com/rex), stable Rust (including Cargo, rustfmt and Clippy) and Make. Run these commands from the repository root.

```sh
make build
make check
```

`make check` checks formatting and lints, then runs the tests. [The integration tests](../tests/rex.rs) start a Rex server of their own in a temporary folder and don't touch your sessions or settings. To run the checks before each commit and push, run `pre-commit install`.

To try a build in Rex, run `target/release/rex-search install`. The shortcut then runs that file. To go back, run `rex-search install`.

## Publish a release

A release also updates the formula in the [Homebrew tap](https://github.com/2ykwang/homebrew-2ykwang). That needs a `HOMEBREW_TAP_TOKEN` repository secret: a fine-grained token with read and write access to Contents in that tap only.

1. Set the version in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, and commit both.
2. Push a `vMAJOR.MINOR.PATCH` tag with the same version.

After CI passes, the [release workflow](../.github/workflows/release.yml) builds archives for Apple silicon and Intel, publishes them on GitHub Releases, then updates the formula with their SHA-256 checksums. If a step fails, fix the cause and choose **Re-run failed jobs**. Files that are already uploaded stay.
