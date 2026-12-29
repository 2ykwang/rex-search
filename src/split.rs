use serde::{Deserialize, Serialize};

use crate::state;

const FILE: &str = "split.json";

/// The share of the space that the list gets. The preview gets the rest.
#[derive(Deserialize, Serialize)]
pub struct Split {
    /// Of the width, when they are side by side.
    pub width: f32,
    /// Of the height, when the preview is under the list. A short list takes less.
    pub height: f32,
}

impl Default for Split {
    fn default() -> Self {
        Self {
            width: 0.42,
            height: 0.5,
        }
    }
}

impl Split {
    pub fn load() -> Self {
        state::load(FILE)
    }

    /// When it can't be saved, only the next search has the old size.
    pub fn save(&self) {
        let _ = state::save(FILE, self);
    }
}
