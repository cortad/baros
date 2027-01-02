//! Where `baros export` writes: a model repository on the Hub and one of its branches. Both go
//! into URL paths, so both are held to the Hub's own rules before anything is sent.

use std::fmt;

use anyhow::{Result, bail};

/// The longest namespace or name the Hub accepts.
const MAX_PART: usize = 96;

/// A model repository, `namespace/name`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoId {
    pub namespace: String,
    pub name: String,
}

impl RepoId {
    /// Reads `hf://namespace/name`. Each part is ASCII letters, digits, `-`, `_` and `.`,
    /// starts and ends with a letter or digit, and holds no `--` or `..`.
    pub fn parse(url: &str) -> Result<RepoId> {
        let Some(id) = url.strip_prefix("hf://") else {
            bail!("name the model repository as hf://namespace/name (got {url:?})");
        };
        let id = id.strip_suffix('/').unwrap_or(id);
        match id.split_once('/') {
            Some((namespace, name))
                if is_part(namespace) && is_part(name) && !name.ends_with(".git") =>
            {
                Ok(RepoId {
                    namespace: namespace.to_owned(),
                    name: name.to_owned(),
                })
            }
            _ => bail!("{id:?} is not a Hub repository id such as hf://namespace/name"),
        }
    }
}

impl fmt::Display for RepoId {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}/{}", self.namespace, self.name)
    }
}

fn is_part(part: &str) -> bool {
    let bytes = part.as_bytes();
    (1..=MAX_PART).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(b))
        && !part.contains("--")
        && !part.contains("..")
}

/// Checks a Hub branch name: ASCII letters, digits, `-`, `_`, `.` and `/` between components,
/// with no component empty or starting with `.`, and no `.lock` at the end, as git requires.
pub fn check_revision(revision: &str) -> Result<()> {
    let usable = (1..=255).contains(&revision.len())
        && revision
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
        && revision
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.'))
        && !revision.contains("..")
        && !revision.ends_with(".lock");
    if !usable {
        bail!("{revision:?} is not a branch name the Hub accepts");
    }
    Ok(())
}

/// A checked revision as one URL path segment.
pub fn revision_segment(revision: &str) -> String {
    revision.replace('/', "%2F")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_repository_ids() {
        let id = RepoId::parse("hf://cortad/gpt-small.v2").unwrap();
        assert_eq!(
            (id.namespace.as_str(), id.name.as_str()),
            ("cortad", "gpt-small.v2")
        );
        assert_eq!(RepoId::parse("hf://a/b/").unwrap().to_string(), "a/b");
        for bad in [
            "cortad/gpt",
            "s3://cortad/gpt",
            "hf://gpt",
            "hf://cortad/",
            "hf:///gpt",
            "hf://cortad/gpt/extra",
            "hf://cortad/../gpt",
            "hf://cortad/a..b",
            "hf://cortad/a--b",
            "hf://cortad/-gpt",
            "hf://cortad/gpt.",
            "hf://cortad/gpt.git",
            "hf://cortad/gpt?x=1",
            "hf://cortad/gpt%2F..",
            "hf://cortad/g\u{e9}pt",
            "hf://user@cortad/gpt",
        ] {
            assert!(RepoId::parse(bad).is_err(), "{bad}");
        }
        let long = format!("hf://a/{}", "b".repeat(MAX_PART + 1));
        assert!(RepoId::parse(&long).is_err());
    }

    #[test]
    fn checks_revisions() {
        for good in ["main", "v1.0", "release/2027-01", "refs/pr/3"] {
            assert!(check_revision(good).is_ok(), "{good}");
        }
        for bad in [
            "", "/main", "main/", "a//b", ".hidden", "a/.b", "a..b", "x.lock", "a b", "a?b",
            "a%2Fb",
        ] {
            assert!(check_revision(bad).is_err(), "{bad}");
        }
        assert_eq!(revision_segment("refs/pr/3"), "refs%2Fpr%2F3");
    }
}
