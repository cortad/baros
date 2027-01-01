use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use anyhow::{Context, Result};

use crate::fs::write_atomic_in;
use crate::repo::Repo;

/// A config section's name, and the quoted name after it when it has one.
type Section<'a> = (&'a str, Option<&'a str>);

/// The subset of git's config format baros writes: `[section]` or `[section "name"]` headers
/// and `key = value` lines, addressed as `section.key` or `section.name.key`.
#[derive(Default)]
pub struct Config {
    values: BTreeMap<String, String>,
}

impl Config {
    pub fn load(path: &Path) -> Result<Config> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(e).context("cannot read config"),
        };
        let mut values = BTreeMap::new();
        let mut section = String::new();
        for line in text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            if let Some(header) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = match header.split_once(' ') {
                    Some((name, sub)) => format!("{name}.{}", sub.trim().trim_matches('"')),
                    None => header.to_owned(),
                };
                continue;
            }
            let (key, value) = line
                .split_once('=')
                .with_context(|| format!("malformed config line {line:?}"))?;
            values.insert(format!("{section}.{}", key.trim()), value.trim().to_owned());
        }
        Ok(Config { values })
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    pub fn set(&mut self, key: &str, value: &str) {
        self.values.insert(key.to_owned(), value.to_owned());
    }

    pub fn remove_section(&mut self, section: &str) {
        let prefix = format!("{section}.");
        self.values.retain(|key, _| !key.starts_with(&prefix));
    }

    /// Keys under `section.` whose last part is `key`, with the part between: the remote names
    /// of `remote.<name>.url`, for example.
    pub fn names(&self, section: &str, key: &str) -> Vec<&str> {
        let suffix = format!(".{key}");
        self.values
            .keys()
            .filter_map(|k| {
                k.strip_prefix(section)?
                    .strip_prefix('.')?
                    .strip_suffix(suffix.as_str())
            })
            .collect()
    }

    pub fn save(&self, repo: &Repo) -> Result<()> {
        let mut sections: BTreeMap<Section, Vec<(&str, &str)>> = BTreeMap::new();
        for (key, value) in &self.values {
            let (head, leaf) = key.rsplit_once('.').context("config keys have a section")?;
            let section = match head.split_once('.') {
                Some((name, sub)) => (name, Some(sub)),
                None => (head, None),
            };
            sections.entry(section).or_default().push((leaf, value));
        }
        let mut text = String::new();
        for ((name, sub), entries) in sections {
            match sub {
                Some(sub) => text.push_str(&format!("[{name} \"{sub}\"]\n")),
                None => text.push_str(&format!("[{name}]\n")),
            }
            for (key, value) in entries {
                text.push_str(&format!("\t{key} = {value}\n"));
            }
        }
        write_atomic_in(&repo.common.join("config"), text.as_bytes(), true)
            .context("cannot write config")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        let mut config = repo.config().unwrap();
        config.set("user.name", "Ana Diaz");
        config.set("remote.origin.url", "s3://bucket/project");
        config.set("remote.backup.url", "/mnt/shared/project");
        config.save(&repo).unwrap();
        let config = repo.config().unwrap();
        assert_eq!(config.get("user.name"), Some("Ana Diaz"));
        assert_eq!(config.get("remote.origin.url"), Some("s3://bucket/project"));
        assert_eq!(config.names("remote", "url"), ["backup", "origin"]);
    }
}
