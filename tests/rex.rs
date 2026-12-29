//! Runs rex-search with a Rex server of its own. Rex has to be installed, but the
//! user's sessions and configuration aren't involved.

use std::ffi::OsStr;
use std::fs::{self, File, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, thread};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tempfile::TempDir;

const REX_SEARCH: &str = env!("CARGO_BIN_EXE_rex-search");
const LOAD: &str = "require(\"rex-search\").setup()\n";
const APP: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/app.lua");

struct Rex {
    root: TempDir,
    server: Child,
    app: Option<Child>,
}

impl Drop for Rex {
    fn drop(&mut self) {
        for process in self.app.iter_mut().chain([&mut self.server]) {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

impl Rex {
    fn start() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let program = env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .map(|folder| folder.join("rex"))
            .find(|file| file.is_file())
            .context("these tests need Rex, from https://www.superlogical.com/rex")?;
        let server = isolated(&root, program)
            .args(["server", "run", "--listen", &address(&root), "--state-dir"])
            .arg(root.path().join("server"))
            // The Rex app starts its server with only these.
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let rex = Self {
            root,
            server,
            app: None,
        };
        wait_for("the server", || Ok(rex.run(&["server", "status"]).ok()))?;
        fs::create_dir_all(rex.config().with_file_name(""))?;
        Ok(rex)
    }

    fn config(&self) -> PathBuf {
        self.root.path().join("config/rex/init.lua")
    }

    fn module(&self) -> PathBuf {
        self.config().with_file_name("rex-search.lua")
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        output(
            isolated(&self.root, "rex")
                .arg("--autostart=false")
                .args(args),
        )
    }

    fn json(&self, args: &[&str]) -> Result<Value> {
        Ok(serde_json::from_str(&self.run(args)?)?)
    }

    fn rex_search(&self, command: &str) -> Result<String> {
        output(isolated(&self.root, REX_SEARCH).arg(command))
    }

    fn failed_install(&self) -> Result<String> {
        match self.rex_search("install") {
            Ok(output) => bail!("installed: {output}"),
            Err(error) => Ok(error.to_string()),
        }
    }

    /// Presses the shortcut, but without an app to go to a pane in.
    fn press(&self, session: &str) -> Result<()> {
        self.run(&["do", "-s", session, "rex_search"])?;
        Ok(())
    }

    /// Replaces the query and waits for the number of panes that match it.
    fn query(&self, session: &str, search: &str, query: &str, count: &str) -> Result<()> {
        let keys = format!("\u{15}{query}");
        self.run(&["send", "-s", session, "-b", search, &keys])?;
        wait_for(&format!("{count} for {query}"), || {
            let screen = self.run(&["capture", "-s", session, "-b", search])?;
            let input = screen.lines().nth(1).unwrap_or_default();
            Ok((input.contains(query) && input.contains(count)).then_some(()))
        })
    }

    /// Opens the search in a terminal that is tall enough to list several panes.
    fn open(&self, session: &str) -> Result<String> {
        self.press(session)?;
        let search = self.open_search(session)?.context("no search")?;
        let size = json!({
            "session_id": session,
            "block_id": search,
            "args": { "columns": 80, "rows": 60 },
        });
        let resize = "com.superlogical.terminal.resize";
        self.run(&["api", "call", resize, &size.to_string()])?;
        Ok(search)
    }

    /// Waits until the list has just these items, given by how they start.
    fn wait_for_list(&self, session: &str, search: &str, list: &[&str]) -> Result<()> {
        wait_for(&list.join(","), || {
            let screen = self.run(&["capture", "-s", session, "-b", search])?;
            let rows = screen.lines().skip(3);
            let rows = rows.take_while(|row| !row.starts_with('╭'));
            // Without the rows below the titles.
            let items: Vec<_> = rows.filter(|row| row.contains(['▪', '★'])).collect();
            let mut pairs = items.iter().zip(list);
            let same =
                items.len() == list.len() && pairs.all(|(row, start)| row.starts_with(start));
            Ok(same.then_some(()))
        })
    }

    /// The keys that open the search.
    fn shortcuts(&self) -> Result<Vec<Value>> {
        let keymap = self.json(&["keymap", "--json"])?;
        let bindings = keymap["bindings"].as_array().context("no bindings")?;
        Ok(bindings
            .iter()
            .filter(|binding| binding["action"] == "rex_search")
            .map(|binding| binding["keys"][0].clone())
            .collect())
    }

    /// Creates a session with a pane that shows the text.
    fn session(&self, label: &str, text: &str) -> Result<String> {
        let script = "printf '%s\\n' \"$1\"; exec cat";
        let new = ["new", label, "--json", "--", "sh", "-c", script, "sh", text];
        let session = self.json(&new)?;
        let id = session["session_id"].as_str().context("no session")?;
        Ok(id.to_owned())
    }

    fn blocks(&self, session: &str) -> Result<Vec<Value>> {
        let blocks = self.json(&["api", "call", "-s", session, "session.list_blocks"])?;
        Ok(blocks["blocks"].as_array().context("no blocks")?.clone())
    }

    /// Starts a stand-in for the Rex app, which presses the shortcut in the
    /// session. Returns the pane of the search.
    fn search_from_app(&mut self, session: &str, remote_control: bool) -> Result<String> {
        let app = isolated(&self.root, "rex")
            .args(["do", APP, "--all"])
            .arg(format!("remote_control={remote_control}"))
            .arg(format!("session={session}"))
            .stdout(File::create(self.root.path().join("app.log"))?)
            .stderr(Stdio::null())
            .spawn()?;
        self.app = Some(app);
        wait_for("the search", || self.open_search(session))
    }

    fn open_search(&self, session: &str) -> Result<Option<String>> {
        let blocks = self.blocks(session)?;
        let mut searches = blocks.iter().filter(|block| block["label"] == "rex-search");
        let search = searches.next().and_then(|block| block["block_id"].as_str());
        ensure!(searches.next().is_none(), "two searches are open");
        Ok(search.map(str::to_owned))
    }

    fn wait_for_text(&self, session: &str, block: &str, text: &str) -> Result<()> {
        let mut screen = String::new();
        wait_for(text, || {
            screen = self.run(&["capture", "-s", session, "-b", block])?;
            Ok(screen.contains(text).then_some(()))
        })
        .with_context(|| screen.clone())
    }
}

/// A command that only sees the server and the files in the folder.
fn isolated(root: &TempDir, program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", env::var_os("PATH").unwrap_or_default())
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("XDG_STATE_HOME", root.path().join("state"))
        .env("REX_SERVER", address(root))
        .env("SHELL", "/bin/sh")
        .env("TERM", "xterm-256color")
        .stdin(Stdio::null());
    command
}

fn address(root: &TempDir) -> String {
    format!("unix://{}", root.path().join("rex.sock").display())
}

fn output(command: &mut Command) -> Result<String> {
    let output = command.output()?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr));
    }
    Ok(String::from_utf8(output.stdout)?)
}

fn wait_for<T>(what: &str, mut check: impl FnMut() -> Result<Option<T>>) -> Result<T> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30) {
        if let Some(result) = check()? {
            return Ok(result);
        }
        thread::sleep(Duration::from_millis(20));
    }
    bail!("timed out waiting for {what}")
}

#[test]
fn installs_with_one_line_and_uninstalls_without_a_trace() -> Result<()> {
    let rex = Rex::start()?;
    let original = "-- My settings\nrex.bind(\"cmd+e\", \"pane.zoom\")\n";
    let target = rex.root.path().join("dotfiles.lua");
    fs::write(&target, original)?;
    symlink(&target, rex.config())?;

    rex.rex_search("install")?;
    assert_eq!(fs::read_to_string(&target)?, format!("{original}{LOAD}"));
    assert!(rex.config().is_symlink());
    assert!(fs::read_to_string(rex.module())?.contains(REX_SEARCH));
    assert_eq!(rex.shortcuts()?, ["shift+cmd+f"]);

    rex.rex_search("install")?;
    assert_eq!(fs::read_to_string(&target)?, format!("{original}{LOAD}"));

    rex.rex_search("uninstall")?;
    assert_eq!(fs::read_to_string(&target)?, original);
    assert!(rex.config().is_symlink());
    assert_eq!(fs::read_dir(rex.config().with_file_name(""))?.count(), 1);
    assert!(rex.shortcuts()?.is_empty());
    Ok(())
}

#[test]
fn installs_without_a_configuration_file() -> Result<()> {
    let rex = Rex::start()?;
    rex.rex_search("install")?;
    assert_eq!(fs::read_to_string(rex.config())?, LOAD);
    assert_eq!(rex.shortcuts()?, ["shift+cmd+f"]);
    Ok(())
}

#[test]
fn keeps_settings_that_already_load_it() -> Result<()> {
    let rex = Rex::start()?;
    let settings = "require(\"rex-search\").setup{\n  key = \"cmd+p\",\n}\n";
    fs::write(rex.config(), settings)?;
    rex.rex_search("install")?;
    assert_eq!(fs::read_to_string(rex.config())?, settings);
    assert_eq!(rex.shortcuts()?, ["cmd+p"]);

    Ok(())
}

#[test]
fn takes_out_only_lines_that_nothing_else_needs() -> Result<()> {
    let rex = Rex::start()?;
    let zoom = "rex.bind(\"cmd+e\", \"pane.zoom\")\n";
    for line in [
        "require(\"rex-search\").setup{ key = \"cmd+p\" }",
        "  require(\"rex-search\").setup({ key = false }) -- no shortcut",
        "require('rex-search').setup();",
    ] {
        fs::write(rex.config(), format!("{zoom}{line}\n{zoom}"))?;
        rex.rex_search("install")?;
        rex.rex_search("uninstall")?;
        assert_eq!(fs::read_to_string(rex.config())?, format!("{zoom}{zoom}"));
    }

    rex.rex_search("install")?;
    for settings in [
        "require(\"rex-search\").setup{\n  key = \"cmd+p\",\n}\n",
        // Half a table is an error, but so is the key.
        "require(\"rex-search\").setup{\n  key = \"cmd+shfit+p\",\n}\n",
        // Rex doesn't get past the first line.
        "require(\"missing\")\nrequire(\"rex-search\").setup{\n  key = \"cmd+p\",\n}\n",
        "require('missing')\nrequire('rex-search').setup{\n  key = 'cmd+p',\n}\n",
        "require(\"rex-search\").setup() --[[\nrex.bind(\"cmd+k\", \"pane.split\")\n--]]\n",
        "require(\"rex-search\").setup() rex.bind(\"cmd+k\", \"pane.split\")\n",
    ] {
        fs::write(rex.config(), settings)?;
        assert!(rex.rex_search("uninstall").is_err(), "{settings}");
        assert_eq!(fs::read_to_string(rex.config())?, settings);
        assert!(rex.module().exists());
    }
    Ok(())
}

#[test]
fn says_which_shortcut_it_replaces() -> Result<()> {
    let rex = Rex::start()?;
    fs::write(rex.config(), "rex.bind(\"cmd+shift+f\", \"pane.zoom\")\n")?;
    let output = rex.rex_search("install")?;
    assert!(output.contains("It ran pane.zoom before."), "{output}");
    Ok(())
}

#[test]
fn adds_only_the_action_when_the_key_is_off() -> Result<()> {
    let rex = Rex::start()?;
    fs::write(
        rex.config(),
        "require(\"rex-search\").setup{ key = false }\n",
    )?;
    rex.rex_search("install")?;
    assert!(rex.shortcuts()?.is_empty());
    let actions = rex.json(&["actions", "--json"])?;
    assert_eq!(actions["actions"][0]["name"], "rex_search");
    Ok(())
}

#[test]
fn leaves_a_file_alone_that_the_line_would_not_work_in() -> Result<()> {
    let rex = Rex::start()?;
    for settings in ["return {}\n", "rex.bind(\n"] {
        fs::write(rex.config(), settings)?;
        let error = rex.failed_install()?;
        assert!(error.contains("syntax error"), "{error}");
        assert!(error.contains(LOAD.trim_end()), "{error}");
        assert!(!error.contains("draft"), "{error}");
        assert_eq!(fs::read_to_string(rex.config())?, settings);
    }
    Ok(())
}

#[test]
fn says_what_to_add_to_a_file_that_it_cannot_write() -> Result<()> {
    let rex = Rex::start()?;
    let settings = "-- My settings\n";
    fs::write(rex.config(), settings)?;
    fs::set_permissions(rex.config(), Permissions::from_mode(0o444))?;
    let error = rex.failed_install()?;
    assert!(error.contains("Permission denied"), "{error}");
    assert!(error.ends_with(LOAD), "{error}");
    assert_eq!(fs::read_to_string(rex.config())?, settings);

    // The module is there for whoever adds the line.
    fs::set_permissions(rex.config(), Permissions::from_mode(0o644))?;
    fs::write(rex.config(), format!("{settings}{LOAD}"))?;
    rex.run(&["config", "reload"])?;
    assert_eq!(rex.shortcuts()?, ["shift+cmd+f"]);
    Ok(())
}

#[test]
fn finds_a_pane_by_its_screen_and_goes_to_it() -> Result<()> {
    let mut rex = Rex::start()?;
    rex.rex_search("install")?;
    let api = rex.session("api", "redis: connection timed out")?;
    let pane = rex.blocks(&api)?.remove(0);
    let pane_id = pane["block_id"].as_str().context("no pane")?;
    rex.run(&["split", "-s", &api, "--", "cat"])?;
    rex.session("web", "ready in 120 ms")?;
    let home = rex.session("home", "")?;

    let search = rex.search_from_app(&home, true)?;
    rex.query(&home, &search, "redis", "1/4")?;
    // The keys arrive together, so Enter has to wait for the search.
    rex.run(&["send", "-s", &home, "-b", &search, "\u{15}timed redis\r"])?;
    wait_for("the search to close", || {
        Ok((rex.blocks(&home)?.len() == 1).then_some(()))
    })?;

    let asked = fs::read_to_string(rex.root.path().join("app.log"))?;
    let window = pane["window_id"].as_str().context("no window")?;
    assert_eq!(asked.trim(), format!("session.select\t{api}\t{window}"));
    let view = rex.run(&["api", "call", "-s", &api, "session.view"])?;
    assert!(
        view.contains(&format!("\"focused_block_id\":\"{pane_id}\"")),
        "{view}"
    );
    let visits = fs::read(rex.root.path().join("state/rex-search/visits.json"))?;
    let visits: Value = serde_json::from_slice(&visits)?;
    assert_eq!(visits[0][0], json!(pane_id));
    assert_eq!(visits[1][0], rex.blocks(&home)?[0]["block_id"]);

    rex.rex_search("uninstall")?;
    assert!(!rex.root.path().join("state/rex-search").exists());
    Ok(())
}

#[test]
fn explains_why_the_app_refuses() -> Result<()> {
    let mut rex = Rex::start()?;
    rex.rex_search("install")?;
    rex.session("api", "")?;
    let home = rex.session("home", "")?;
    let search = rex.search_from_app(&home, false)?;
    rex.wait_for_text(&home, &search, "2/2")?;
    rex.run(&["send-key", "-s", &home, "-b", &search, "enter"])?;
    rex.wait_for_text(&home, &search, "Turn on Remote Control.")
}

#[test]
fn closes_the_search_with_the_same_shortcut() -> Result<()> {
    let rex = Rex::start()?;
    rex.rex_search("install")?;
    let home = rex.session("home", "")?;
    rex.press(&home)?;
    let search = rex.open_search(&home)?.context("no search")?;
    rex.wait_for_text(&home, &search, "1/1")?;
    rex.press(&home)?;
    assert_eq!(rex.open_search(&home)?, None);
    rex.press(&home)?;
    assert!(rex.open_search(&home)?.is_some());
    Ok(())
}

#[test]
fn closes_a_search_that_failed() -> Result<()> {
    let rex = Rex::start()?;
    rex.rex_search("install")?;
    let home = rex.session("home", "")?;
    // Rex keeps the pane of a program that fails at once, as with this option.
    rex.run(&[
        "split",
        "-s",
        &home,
        "--keep-open",
        "--wait",
        "--label",
        "rex-search",
        "--",
        "true",
    ])?;
    assert!(rex.open_search(&home)?.is_some());
    rex.press(&home)?;
    assert_eq!(rex.open_search(&home)?, None);
    Ok(())
}

#[test]
fn keeps_other_panes_with_the_label_of_the_search() -> Result<()> {
    let rex = Rex::start()?;
    rex.rex_search("install")?;
    let home = rex.session("home", "work in progress")?;
    let pane = &rex.blocks(&home)?[0]["block_id"];
    let label = json!({ "block_id": pane, "label": "rex-search" }).to_string();
    rex.run(&[
        "api",
        "call",
        "-s",
        &home,
        "session.set_block_label",
        &label,
    ])?;
    for panes in [2, 1] {
        rex.press(&home)?;
        let blocks = rex.blocks(&home)?;
        assert_eq!(blocks.len(), panes);
        assert_eq!(&blocks[0]["block_id"], pane);
    }
    Ok(())
}

#[test]
fn does_not_open_in_a_session_on_another_host() -> Result<()> {
    let rex = Rex::start()?;
    rex.rex_search("install")?;
    let session = format!("session={}", rex.session("home", "")?);
    let app = rex.run(&["do", APP, "--all", &session, "host=studio"]);
    let error = app.err().context("it opened")?.to_string();
    assert!(error.contains("panes on this Mac"), "{error}");
    Ok(())
}

#[test]
fn searches_all_that_a_pane_has_shown() -> Result<()> {
    let rex = Rex::start()?;
    rex.rex_search("install")?;
    rex.session("wrapped", &format!("{}needle", "x".repeat(77)))?;
    rex.session("agent", "\u{1b}]7501;state=blocked\u{7}")?;
    rex.run(&["new", "finished", "--keep-open", "--", "echo", "boom"])?;
    // About 1.5 MB, of which the last 1 MB comes in two parts.
    let log = r#"BEGIN {
        word[4500] = "older"; word[5500] = "early"; word[14900] = "late"
        for (i = 0; i < 15000; i++) printf("%-97d %s\n", i, word[i])
        fflush(); system("cat")
    }"#;
    rex.run(&["new", "log", "--", "awk", log])?;

    let home = rex.session("home", "")?;
    wait_for("the log", || {
        Ok(rex
            .run(&["capture", "-s", "log"])?
            .contains("14999")
            .then_some(()))
    })?;
    rex.press(&home)?;
    let search = rex.open_search(&home)?.context("no search")?;
    for query in ["needle", "boom", "early late"] {
        rex.query(&home, &search, query, "1/5")?;
    }
    rex.query(&home, &search, "older", "0/5")?;
    rex.query(&home, &search, "agent", "1/5")?;
    rex.wait_for_text(&home, &search, "blocked")
}

#[test]
fn lists_unvisited_panes_in_the_order_of_their_sessions() -> Result<()> {
    let rex = Rex::start()?;
    rex.rex_search("install")?;
    let home = rex.session("home", "")?;
    let others = ["api", "web", "logs", "docs", "tests"];
    for label in others {
        rex.session(label, "")?;
    }
    let search = rex.open(&home)?;
    rex.wait_for_list(&home, &search, &[" ▪ "; 6])?;
    let screen = rex.run(&["capture", "-s", &home, "-b", &search])?;
    let rows = screen.lines().filter_map(|line| line.strip_prefix(" ▪ "));
    let listed: Vec<_> = rows.filter_map(|row| row.split(' ').next()).collect();
    // The pane that the search was opened from comes first.
    assert_eq!(listed[0], "home");
    assert_eq!(listed[1..], others);
    Ok(())
}

#[test]
fn keeps_bookmarks_until_the_pane_closes() -> Result<()> {
    let rex = Rex::start()?;
    rex.rex_search("install")?;
    let home = rex.session("home", "")?;
    for label in ["api", "web", "docs"] {
        rex.session(label, "")?;
    }
    let open = || rex.open(&home);
    let press = |search: &str, keys: &[&str]| {
        rex.run(&[&["send-key", "-s", &home, "-b", search], keys].concat())
    };
    let send = |search: &str, text: &str| rex.run(&["send", "-s", &home, "-b", search, text]);
    let wait_for_list = |search: &str, list: &[&str]| rex.wait_for_list(&home, search, list);

    // Cmd+B and Ctrl+U while the Korean input method is on.
    let korean_cmd_b = format!("\u{1b}[{};9u", u32::from('ㅠ'));
    let korean_ctrl_u = format!("\u{1b}[{};5u", u32::from('ㅕ'));

    let search = open()?;
    wait_for_list(&search, &[" ▪ home", " ▪ api", " ▪ web", " ▪ docs"])?;
    rex.query(&home, &search, "web", "1/4")?;
    send(&search, &korean_cmd_b)?;
    wait_for_list(&search, &[" ★ web"])?;
    send(&search, &korean_ctrl_u)?;
    let collapsed = [" ★ Bookmarks ▸", " ▪ home", " ▪ api", " ▪ docs"];
    wait_for_list(&search, &collapsed)?;
    rex.press(&home)?;

    let search = open()?;
    wait_for_list(&search, &collapsed)?;
    press(&search, &["down", "cmd+b"])?;
    let both = [
        " ★ Bookmarks ▾",
        "   ▪ api",
        "   ▪ web",
        " ▪ home",
        " ▪ docs",
    ];
    wait_for_list(&search, &both)?;
    press(&search, &["cmd+b"])?;
    let web = [" ★ Bookmarks ▾", "   ▪ web", " ▪ home", " ▪ api", " ▪ docs"];
    wait_for_list(&search, &web)?;
    // The same pane is still selected.
    press(&search, &["cmd+b"])?;
    wait_for_list(&search, &both)?;
    rex.press(&home)?;

    rex.run(&["session", "kill", "web"])?;
    let search = open()?;
    let api = [" ★ Bookmarks ▾", "   ▪ api", " ▪ home", " ▪ docs"];
    wait_for_list(&search, &api)?;
    send(&search, "\u{1b}[<0;9;4M")?;
    wait_for_list(&search, &[" ★ Bookmarks ▸", " ▪ home", " ▪ docs"])?;
    press(&search, &["enter"])?;
    wait_for_list(&search, &api)
}

#[test]
fn keeps_the_size_that_the_list_is_dragged_to() -> Result<()> {
    let rex = Rex::start()?;
    rex.rex_search("install")?;
    let home = rex.session("home", "")?;
    for label in ["api", "web", "docs"] {
        rex.session(label, "")?;
    }
    let open = || rex.open(&home);

    let search = open()?;
    rex.wait_for_list(&home, &search, &[" ▪ home", " ▪ api", " ▪ web", " ▪ docs"])?;
    // Presses the divider under the list, moves it up by two panes and lets go.
    let drag = "\u{1b}[<0;9;12M\u{1b}[<32;9;8M\u{1b}[<0;9;8m";
    rex.run(&["send", "-s", &home, "-b", &search, drag])?;
    let shorter = [" ▪ home", " ▪ api"];
    rex.wait_for_list(&home, &search, &shorter)?;
    rex.press(&home)?;

    let search = open()?;
    rex.wait_for_list(&home, &search, &shorter)
}

#[test]
fn goes_to_the_pane_that_is_clicked_twice() -> Result<()> {
    let mut rex = Rex::start()?;
    rex.rex_search("install")?;
    let api = rex.session("api", "redis")?;
    let home = rex.session("home", "redis")?;
    let search = rex.search_from_app(&home, true)?;
    // The pane that was in front is first, so the other one is in the sixth row.
    rex.query(&home, &search, "redis", "2/2")?;
    for _ in 0..2 {
        rex.run(&["send", "-s", &home, "-b", &search, "\u{1b}[<0;9;6M"])?;
    }
    wait_for("the app", || {
        let asked = fs::read_to_string(rex.root.path().join("app.log"))?;
        Ok(asked.contains(&api).then_some(()))
    })
}
