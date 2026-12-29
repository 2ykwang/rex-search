use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::state;

const FILE: &str = "bookmarks.json";

#[derive(Default, Deserialize, Serialize)]
pub struct Bookmarks {
    /// Block IDs, with the newest bookmark first. A pane keeps its ID until it
    /// closes, also when Rex restarts. The IDs of closed panes stay, because a pane
    /// that isn't listed can still be open.
    pub panes: Vec<String>,
    pub expanded: bool,
}

impl Bookmarks {
    pub fn load() -> Self {
        state::load(FILE)
    }

    pub fn save(&self) -> Result<()> {
        state::save(FILE, self)
    }
}
