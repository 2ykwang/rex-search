use std::ffi::OsStr;
use std::io::{self, BufRead, BufReader, Lines};
use std::panic::resume_unwind;
use std::process::{Child, ChildStdout, Command, ExitStatus, Output, Stdio};
use std::thread;

use anyhow::{Context, Result, ensure};
use jiff::Timestamp;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;

const SCRIPTS: usize = 4;

/// A terminal pane, which Rex calls a block.
#[derive(Default, Deserialize)]
pub struct Pane {
    /// Where the pane comes in the order that Rex lists them.
    pub position: usize,
    pub session_id: String,
    pub session_label: String,
    pub window_id: String,
    pub block_id: String,
    pub title: String,
    /// The first argument of the process in the foreground, such as `-zsh` or a
    /// full path.
    pub program: String,
    pub cwd: String,
    /// The width of the pane, or 0 when it isn't known.
    #[serde(default)]
    pub columns: usize,
    /// What the program last reported, which every agent that Rex supports does
    /// with the Program Status Protocol.
    pub status: Option<Status>,
    /// The screen and scrollback, with escape sequences for its styles. Empty until
    /// it has been read.
    #[serde(default)]
    pub screen: String,
}

#[derive(Deserialize)]
pub struct Status {
    pub state: State,
    pub updated_at: Timestamp,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Working,
    /// Waiting for the user.
    Blocked,
    Error,
    /// Done or idle. The protocol says to treat unknown states as idle.
    #[serde(other)]
    Stopped,
}

/// `list` gets all panes without their screens, which is quick. Then `show` gets
/// each again when its screen has been read, from several threads.
pub fn read_panes(
    list: impl FnOnce(Vec<Pane>) -> Result<()>,
    show: impl Fn(Pane) -> Result<()> + Sync,
) -> Result<()> {
    let scripts = (0..SCRIPTS).map(Script::start);
    let mut scripts = scripts.collect::<Result<Vec<_>>>()?;
    let mut panes = Vec::new();
    for script in &mut scripts {
        panes.extend(script.read::<Vec<Pane>>()?.unwrap_or_default());
    }
    panes.sort_by_key(|pane| pane.position);
    list(panes)?;

    let show = &show;
    thread::scope(|scope| {
        let read_screens = |mut script: Script| {
            scope.spawn(move || {
                while let Some(pane) = script.read()? {
                    show(pane)?;
                }
                Ok(())
            })
        };
        let threads: Vec<_> = scripts.into_iter().map(read_screens).collect();
        threads
            .into_iter()
            .try_for_each(|thread| thread.join().unwrap_or_else(|panic| resume_unwind(panic)))
    })
}

struct Script {
    process: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

impl Script {
    fn start(part: usize) -> Result<Self> {
        let [part, parts] = [format!("part={part}"), format!("parts={SCRIPTS}")];
        let mut process = command(&["do", "-e", include_str!("terminals.lua"), &part, &parts])
            // What the user types is for this program.
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("couldn't run the rex command")?;
        let output = process.stdout.take().context("no output from rex do")?;
        let lines = BufReader::new(output).lines();
        Ok(Self { process, lines })
    }

    fn read<T: DeserializeOwned>(&mut self) -> Result<Option<T>> {
        if let Some(line) = self.lines.next() {
            let value = serde_json::from_str(&line?).context("unexpected output from rex do")?;
            return Ok(Some(value));
        }
        let error = self.process.stderr.take().map(io::read_to_string);
        let error = error.transpose()?.unwrap_or_default();
        check(self.process.wait()?, &error)?;
        Ok(None)
    }
}

/// Shows a pane in the Rex app that `REX_CLIENT` names.
pub fn jump(pane: &Pane) -> Result<()> {
    let focus = json!({ "block_id": pane.block_id }).to_string();
    let session = &pane.session_id;
    run(&["api", "call", "-s", session, "session.focus_block", &focus])?;

    let session = format!("session_id={session}");
    let window = format!("window_id={}", pane.window_id);
    run(&["do", "session.select", &session, &window])
}

fn run(args: &[&str]) -> Result<()> {
    let output = output(args)?;
    check(output.status, &String::from_utf8_lossy(&output.stderr))
}

fn check(status: ExitStatus, error: &str) -> Result<()> {
    let error = error.trim().trim_start_matches("Error: ");
    ensure!(status.success(), "{error}");
    Ok(())
}

pub fn output(args: &[impl AsRef<OsStr>]) -> Result<Output> {
    let output = command(args).output();
    output.context("couldn't run the rex command")
}

/// The rex command. It fails when no server is running, instead of starting one.
fn command(args: &[impl AsRef<OsStr>]) -> Command {
    let mut command = Command::new("rex");
    command.arg("--autostart=false").args(args);
    command
}
