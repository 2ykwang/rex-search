use jiff::Timestamp;

use crate::state;

const FILE: &str = "visits.json";
const MAX_VISITS: usize = 500;

/// The panes visited through this program, latest first: block IDs and Unix
/// times. Rex doesn't say when a pane was last used.
#[derive(Default)]
pub struct Visits(Vec<(String, i64)>);

impl Visits {
    pub fn load() -> Self {
        Self(state::load(FILE))
    }

    /// Adds a visit that happens now. When it can't be saved, only the order of
    /// the list suffers.
    pub fn record(block_id: &str) -> Self {
        let mut visits = Self::load();
        visits.add(block_id, Timestamp::now());
        let _ = state::save(FILE, &visits.0);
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
}

#[cfg(test)]
mod tests {
    use anyhow::Result;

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
