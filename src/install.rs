use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::{env, fs, io, path};

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::Deserialize;

use crate::rex;
use crate::visits::Visits;

/// The Lua module that defines the action and its shortcut.
const MODULE: &str = include_str!("plugin.lua");
const MODULE_NAME: &str = "rex-search.lua";
const DRAFT_NAME: &str = "rex-search-draft.lua";
const LOAD: &str = r#"require("rex-search").setup()"#;
const ACTION: &str = "rex_search";

/// A line that loads the module and does nothing else, so that nothing breaks
/// without it.
#[expect(clippy::unwrap_used, reason = "the pattern never changes")]
static LOAD_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"^require\(["']rex-search["']\)\.setup *(\( *\)|\{[^{}]*\}|\( *\{[^{}]*\} *\)) *;? *(--([^\[].*)?)?$"#,
    )
    .unwrap()
});

/// What Rex found in its configuration file.
#[derive(Deserialize)]
struct Config {
    path: PathBuf,
    actions: Vec<Action>,
    diagnostics: Vec<Diagnostic>,
}

/// What the server has from its configuration file.
#[derive(Deserialize)]
struct Keymap {
    actions: Vec<Action>,
    /// The ones that win come first.
    bindings: Vec<Binding>,
}

#[derive(Deserialize)]
struct Action {
    name: String,
}

#[derive(Deserialize)]
struct Binding {
    keys: Vec<String>,
    action: String,
}

#[derive(Deserialize)]
struct Diagnostic {
    severity: String,
    /// The file and the line, unless the message says it.
    source: Option<String>,
    message: String,
}

pub fn install() -> Result<()> {
    let config = Config::check(None)?;
    let file = config.path.display();
    if let Some(folder) = config.path.parent() {
        fs::create_dir_all(folder)?;
    }
    // Homebrew runs the program through a link that stays the same after an
    // upgrade, so don't resolve it.
    let program = path::absolute(env::current_exe()?)?;
    let quoted = serde_json::to_string(&program)?;
    let module = config.path.with_file_name(MODULE_NAME);
    fs::write(&module, MODULE.replace(r#""@PROGRAM@""#, &quoted))
        .with_context(|| format!("couldn't write {}", module.display()))?;

    // With the module in place, the file may already load it in its own way.
    let loaded = has_action(&Config::check(None)?.actions);
    if !loaded {
        config.add_module()?;
    }
    let keymap = reload()?;
    if keymap
        .as_ref()
        .is_some_and(|keymap| !has_action(&keymap.actions))
    {
        bail!(
            "{file} loads rex-search now, but the Rex server that is running doesn't read that \
             file. If it was started with REX_CONFIG, set that here too and run this again"
        );
    }
    if loaded {
        let program = program.display();
        println!("Rex already loads rex-search from {file}. It runs {program} now.");
        return Ok(());
    }
    let replaced = keymap.as_ref().and_then(Keymap::replaced);
    let before = replaced
        .map(|binding| format!(" It ran {} before.", binding.action))
        .unwrap_or_default();
    println!(
        "Added rex-search to {file}.\n\
         \n\
         1. Turn on Remote Control in Rex, under Settings > General > Client Info.\n   \
            It's off by default, and rex-search needs it to go to a pane.\n\
         2. Press Shift+Cmd+F in Rex.{before}"
    );
    Ok(())
}

pub fn uninstall() -> Result<()> {
    let config = Config::check(None)?;
    let file = config.path.display();
    config.remove_module()?;
    let module = config.path.with_file_name(MODULE_NAME);
    match fs::remove_file(&module) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(error).with_context(|| format!("couldn't delete {}", module.display()));
        }
        _ => {}
    }
    Visits::delete()?;
    reload()?;
    println!("Removed rex-search from {file}.");
    Ok(())
}

impl Config {
    /// Loads the account's configuration file, or another one, without applying
    /// it.
    fn check(path: Option<&Path>) -> Result<Self> {
        let mut arguments = vec!["config".as_ref(), "check".as_ref(), "--json".as_ref()];
        arguments.extend(path.map(Path::as_os_str));
        let output = rex::output(&arguments)?;
        serde_json::from_slice(&output.stdout)
            .with_context(|| String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }

    /// Tries other content for the file, which itself stays as it is.
    fn check_draft(&self, content: &str) -> Result<Self> {
        // Rex looks for modules beside the file that it loads.
        let draft = self.path.with_file_name(DRAFT_NAME);
        fs::write(&draft, content)
            .with_context(|| format!("couldn't write {}", draft.display()))?;
        let checked = Self::check(Some(&draft));
        fs::remove_file(&draft)?;
        checked
    }

    fn content(&self) -> Result<String> {
        match fs::read_to_string(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            content => content.with_context(|| format!("couldn't read {}", self.path.display())),
        }
    }

    fn errors(&self) -> impl Iterator<Item = &Diagnostic> {
        let errors = self.diagnostics.iter();
        errors.filter(|diagnostic| diagnostic.severity == "error")
    }

    fn add_module(&self) -> Result<()> {
        let content = self.content()?;
        let unfinished = !content.is_empty() && !content.ends_with('\n');
        let line = format!("{LOAD}\n");
        let addition = if unfinished {
            format!("\n{line}")
        } else {
            line
        };

        let file = self.path.display();
        let by_hand = format!("Add this line to {file} yourself: {LOAD}");
        let draft = self.check_draft(&format!("{content}{addition}"))?;
        if !has_action(&draft.actions) {
            let reason = match draft.errors().next() {
                Some(Diagnostic {
                    source: Some(source),
                    message,
                    ..
                }) => format!("{source}: {message}"),
                Some(Diagnostic { message, .. }) => message.clone(),
                None => "it doesn't get that far".to_owned(),
            };
            let name = self.path.file_name().unwrap_or_default().to_string_lossy();
            let reason = reason.replace(DRAFT_NAME, &name);
            bail!("couldn't add rex-search to the end of the file: {reason}\n{by_hand}");
        }
        let mut options = OpenOptions::new();
        let opened = options.create(true).append(true).open(&self.path);
        if let Err(error) = opened.and_then(|mut file| file.write_all(addition.as_bytes())) {
            bail!("couldn't write {file}: {error}\n{by_hand}");
        }
        Ok(())
    }

    fn remove_module(&self) -> Result<()> {
        let content = self.content()?;
        let kept: String = content
            .split_inclusive('\n')
            .filter(|line| !LOAD_LINE.is_match(line.trim()))
            .collect();
        let changed = kept != content;
        let draft = if changed {
            &self.check_draft(&kept)?
        } else {
            self
        };
        // An error can keep Rex from getting to the rest of the file.
        let name = Regex::new(r#"["'\[]rex-search["'\]]"#)?;
        let mentioned = kept
            .lines()
            .any(|line| name.is_match(line) && !line.trim_start().starts_with("--"));
        let broken = draft.errors().any(|error| {
            let mut known = self.errors();
            known.all(|known| known.message != error.message)
        });
        let file = self.path.display();
        if mentioned || broken || has_action(&draft.actions) {
            bail!("take the lines that load rex-search out of {file}, then run this again");
        }
        if changed {
            fs::write(&self.path, kept).with_context(|| format!("couldn't write {file}"))?;
        }
        Ok(())
    }
}

impl Keymap {
    /// Finds what the shortcut did before.
    fn replaced(&self) -> Option<&Binding> {
        let (search, others): (Vec<_>, Vec<_>) = self
            .bindings
            .iter()
            .partition(|binding| binding.action == ACTION);
        let keys = &search.first()?.keys;
        others.into_iter().find(|binding| &binding.keys == keys)
    }
}

/// Applies the configuration. Returns what the server has now, or nothing when it
/// isn't running.
fn reload() -> Result<Option<Keymap>> {
    rex::output(&["config", "reload"])?;
    let output = rex::output(&["keymap", "--json"])?;
    // It also fails when the file has errors, but prints the rest.
    Ok(serde_json::from_slice(&output.stdout).ok())
}

fn has_action(actions: &[Action]) -> bool {
    actions.iter().any(|action| action.name == ACTION)
}
