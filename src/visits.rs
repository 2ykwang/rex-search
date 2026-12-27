use std::path::{Path, PathBuf};
use std::{env, fs, io};

use anyhow::{Context, Result};
use jiff::Timestamp;

const MAX_VISITS: usize = 500;

/// The panes visited through this program, latest first: block IDs and Unix
/// times. Rex doesn't say when a pane was last used.
#[derive(Default)]
pub struct Visits(Vec<(String, i64)>);

impl Visits {
    /// Starts empty when there is no readable file.
    pub fn load() -> Self {
        let visits = path().and_then(|path| Ok(serde_json::from_slice(&fs::read(path)?)?));
        Self(visits.unwrap_or_default())
    }

    /// Adds a visit that happens now. When it can't be saved, only the order of
    /// the list suffers.
    pub fn record(block_id: &str) -> Self {
        let mut visits = Self::load();
        visits.add(block_id, Timestamp::now());
        let _ = visits.save();
        visits
    }

    pub fn last(&self, block_id: &str) -> Option<Timestamp> {
        let (_, seconds) = self.0.iter().find(|(id, _)| id == block_id)?;
        Timestamp::from_second(*seconds).ok()
    }

    fn add(&mut self, block_id: &str, time: Timestamp) {
        self.0.retain(|(id, _)| id != block_id);
        self.0.insert(0, (block_id.to_owned(), time.as_second()));
        self.0.truncate(MAX_VISITS);
    }

    fn save(&self) -> Result<()> {
        let path = path()?;
        fs::create_dir_all(path.parent().unwrap_or(Path::new("")))?;
        fs::write(path, serde_json::to_vec(&self.0)?)?;
        Ok(())
    }

    /// Deletes the file and its folder.
    pub fn delete() -> Result<()> {
        let path = path()?;
        match fs::remove_dir_all(path.parent().unwrap_or(&path)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }
}

fn path() -> Result<PathBuf> {
    let state = match env::var_os("XDG_STATE_HOME").filter(|state| !state.is_empty()) {
        Some(state) => PathBuf::from(state),
        None => env::home_dir()
            .context("no home directory")?
            .join(".local/state"),
    };
    Ok(state.join("rex-search/visits.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_latest_visit_of_each_pane() -> Result<()> {
        let mut visits = Visits::default();
        visits.add("a", Timestamp::from_second(1)?);
        visits.add("b", Timestamp::from_second(2)?);
        visits.add("a", Timestamp::from_second(3)?);
        assert_eq!(visits.last("a"), Some(Timestamp::from_second(3)?));
        assert_eq!(visits.last("c"), None);
        assert_eq!(visits.0.len(), 2);
        Ok(())
    }
}
