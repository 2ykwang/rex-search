# rex-search

Search all your local Rex sessions and jump to a matching pane.

![Browsing the panes, scrolling up a log, searching every pane for "idempotency", and going to the coding agent that fixed double charges](docs/demo.gif)

## Installation

Requires macOS and [Rex](https://www.superlogical.com/rex) 1.0.1 or later.

1. Run these in a Rex terminal.

   ```sh
   brew install 2ykwang/2ykwang/rex-search
   rex-search install
   ```

2. To jump to panes, turn on **Remote Control** in Rex, under Settings > General > Client Info.

3. Press <kbd>Shift</kbd> + <kbd>Cmd</kbd> + <kbd>F</kbd> to search.

## Change the shortcut

Edit the line that `rex-search install` added to `~/.config/rex/init.lua`, then run `rex config reload`.

```lua
require("rex-search").setup{ key = "cmd+j" }
```

## Uninstall

```sh
rex-search uninstall
brew uninstall rex-search
```

## License

[MIT](LICENSE). Includes nucleo-matcher ([source](https://github.com/helix-editor/nucleo), [MPL 2.0](https://www.mozilla.org/MPL/2.0/)).
