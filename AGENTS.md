# Rex

- Use only the `rex` command and the Lua API that Rex documents. Don't read the files that Rex or a coding agent keeps. Their formats change without notice.
- Try a Rex function before relying on it. The online docs can describe a newer version than the one that is installed.
- Set `REX_SERVER` for a test server when you start it, not only for the commands you send it. Its panes inherit the variable, and without it `rex` in a pane reaches the user's own server.
- Test going to a pane with the stand-in for the app in `tests/app.lua`. `session.select` on the user's server changes what's on their screen.

# Compatibility

- Keep the program working with the `rex-search.lua` of earlier versions. An upgrade replaces the program, but not the plugin that an earlier `rex-search install` wrote.

# Interface

- Use the colors at the top of `src/ui.rs` instead of a theme's. They can be read on light and dark backgrounds.
- When you add or change a key, update `App::handle_key` and the hints in `ui::footer` together.

# Checks

- Run `make check` before you finish.
