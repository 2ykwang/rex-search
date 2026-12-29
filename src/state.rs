use std::path::PathBuf;
use std::{env, fs, io};

use anyhow::{Context, Result};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Returns the default when there is no readable file.
pub fn load<T: DeserializeOwned + Default>(file: &str) -> T {
    let read = || -> Result<T> {
        let content = fs::read(folder()?.join(file))?;
        Ok(serde_json::from_slice(&content)?)
    };
    read().unwrap_or_default()
}

pub fn save(file: &str, value: &impl Serialize) -> Result<()> {
    let folder = folder()?;
    fs::create_dir_all(&folder)?;
    fs::write(folder.join(file), serde_json::to_vec(value)?)?;
    Ok(())
}

pub fn delete() -> Result<()> {
    match fs::remove_dir_all(folder()?) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

fn folder() -> Result<PathBuf> {
    let state = match env::var_os("XDG_STATE_HOME").filter(|state| !state.is_empty()) {
        Some(state) => PathBuf::from(state),
        None => env::home_dir()
            .context("no home directory")?
            .join(".local/state"),
    };
    Ok(state.join("rex-search"))
}
