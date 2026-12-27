use std::ffi::OsStr;
use std::process::{Command, Output};

use anyhow::{Context, Result, bail};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::json;

/// A terminal pane, which Rex calls a block.
#[derive(Default, Deserialize)]
pub struct Pane {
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
    pub columns: usize,
    /// What the program last reported, which every agent that Rex supports does
    /// with the Program Status Protocol.
    pub status: Option<Status>,
    /// The screen and scrollback, with escape sequences for its styles.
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

pub fn panes() -> Result<Vec<Pane>> {
    let output = run(&["do", "-e", include_str!("terminals.lua")])?;
    if output.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(&output).context("unexpected output from rex do")
}

/// Shows a pane in the Rex app that `REX_CLIENT` names.
pub fn jump(pane: &Pane) -> Result<()> {
    let focus = json!({ "block_id": pane.block_id }).to_string();
    let session = &pane.session_id;
    run(&["api", "call", "-s", session, "session.focus_block", &focus])?;

    let session = format!("session_id={session}");
    let window = format!("window_id={}", pane.window_id);
    run(&["do", "session.select", &session, &window])?;
    Ok(())
}

fn run(args: &[&str]) -> Result<String> {
    let output = output(args)?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        bail!("{}", error.trim().trim_start_matches("Error: "));
    }
    Ok(String::from_utf8(output.stdout)?)
}

/// Runs the rex command. It fails when no server is running, instead of starting
/// one.
pub fn output(args: &[impl AsRef<OsStr>]) -> Result<Output> {
    Command::new("rex")
        .arg("--autostart=false")
        .args(args)
        .output()
        .context("couldn't run the rex command")
}
