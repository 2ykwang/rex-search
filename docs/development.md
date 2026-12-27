# Development guide

## Build and test

Use a Mac with [Rex](https://www.superlogical.com/rex), stable Rust (including Cargo, rustfmt and Clippy) and Make. Run these commands from the repository root.

```sh
make build
make check
```

`make check` checks formatting and lints, then runs the tests. [The integration tests](../tests/rex.rs) start a Rex server of their own in a temporary folder and don't touch your sessions or settings. To run the checks before each commit and push, run `pre-commit install`.

To try a build in Rex, run `target/release/rex-search install`. The shortcut then runs that file. To go back, run `rex-search install`.

## How it works

1. `rex-search install` writes [the plugin](../src/plugin.lua) next to `init.lua` and adds the line that loads it. [The installer](../src/install.rs) tries the line in a copy first and leaves a file alone in which it wouldn't work.
2. The shortcut opens a floating pane that runs `rex-search`. `REX_SEARCH_FROM` says which pane it was pressed in, and `REX_CLIENT` in which app. With `key = false` in `setup`, only **Search Panes…** in the command palette opens it.
3. The program shows its window right away and [loads the panes](../src/terminals.lua) in the background: one `rex do` script returns the name, status, screen and scrollback of each.
4. Every key [searches](../src/search.rs) all of them again. A word in a name ranks above one on a screen. A name that only has the letters in that order, with others in between, comes last, because that can be chance.
5. `Enter` focuses the pane on the server and asks the app to show its session. The app refuses unless Remote Control is on.

Rex doesn't say when a pane was last used, so [visits](../src/visits.rs) through rex-search are saved in `~/.local/state/rex-search` to sort the list.

## Publish a release

A release also updates the formula in the [Homebrew tap](https://github.com/2ykwang/homebrew-2ykwang). That needs a `HOMEBREW_TAP_TOKEN` repository secret: a fine-grained token with read and write access to Contents in that tap only.

1. Set the version in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, and commit both.
2. Push a `vMAJOR.MINOR.PATCH` tag with the same version.

After CI passes, the [release workflow](../.github/workflows/release.yml) builds archives for Apple silicon and Intel, publishes them on GitHub Releases, then updates the formula with their SHA-256 checksums. If a step fails, fix the cause and choose **Re-run failed jobs**. Files that are already uploaded stay.
