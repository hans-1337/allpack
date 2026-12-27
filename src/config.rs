// SPDX-License-Identifier: GPL-3.0-only

//! The settings, and texts in English and Czech.
//!
//! All settings are described in `share/rusty-desktop/apps/allpack.toml`, which
//! the Settings of Rusty Desktop read as well.

use std::{env, path::PathBuf, sync::OnceLock};

use toml::{Table, Value};

static CZECH: OnceLock<bool> = OnceLock::new();

pub fn t(english: &'static str, czech: &'static str) -> &'static str {
    match CZECH.get() {
        Some(true) => czech,
        _ => english,
    }
}

#[derive(Clone, Debug, Default)]
pub struct Config(Table);

pub fn path() -> PathBuf {
    let folder = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let folder = folder.or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".config")));
    folder
        .unwrap_or_else(|| "/etc".into())
        .join("allpack/config.toml")
}

impl Config {
    pub fn read() -> Self {
        let text = std::fs::read_to_string(path()).unwrap_or_default();
        let config = match text.parse::<Table>() {
            Ok(table) => Config(table),
            Err(err) => {
                eprintln!("{}: {err}", path().display());
                Config::default()
            }
        };
        let system = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(|name| env::var(name).ok().filter(|value| !value.is_empty()));
        let czech = match config.text("look.language") {
            "czech" => true,
            "english" => false,
            _ => system.is_some_and(|language| language.starts_with("cs")),
        };
        let _ = CZECH.set(czech);
        config
    }

    fn get(&self, key: &str) -> Option<&Value> {
        let (table, name) = key.split_once('.')?;
        self.0.get(table)?.get(name)
    }

    pub fn text(&self, key: &str) -> &str {
        self.get(key).and_then(Value::as_str).unwrap_or("")
    }

    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Everything is on until somebody switches it off.
    pub fn on(&self, key: &str) -> bool {
        self.get(key).and_then(Value::as_bool).unwrap_or(true)
    }

    pub fn set(&mut self, key: &str, value: Value) -> std::io::Result<()> {
        let Some((table, name)) = key.split_once('.') else {
            return Ok(());
        };
        let place = self.0.entry(table).or_insert_with(|| Table::new().into());
        if let Some(table) = place.as_table_mut() {
            table.insert(name.into(), value);
        }
        let path = path();
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(path, self.0.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        let config = Config(
            "[sources]\nsnap = false\n[look]\naccent = '#ff0000'"
                .parse()
                .unwrap(),
        );
        assert!(!config.on("sources.snap") && config.on("sources.pacman"));
        assert_eq!(config.text("look.accent"), "#ff0000");
        assert_eq!(config.text("look.nothing"), "");
    }

    #[test]
    fn description_knows_all_sources() {
        let text = include_str!("../share/rusty-desktop/apps/allpack.toml");
        assert!(text.parse::<Table>().is_ok());
        for source in crate::sources::all() {
            let key = format!("key = \"sources.{}\"", source.id());
            assert!(text.contains(&key), "{key}");
        }
    }
}
