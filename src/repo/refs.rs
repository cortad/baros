//! Branches, tags, runs and remote-tracking branches: files under `refs/` that name commits.

use std::fs;
use std::io;

use anyhow::{Context, Result, bail};

use super::Repo;
use crate::fs::{TEMP_PREFIX, files_below, write_atomic_in};
use crate::id::Id;

impl Repo {
    /// The commit a ref points at, or None when there is no such ref. A branch or tag name must
    /// be spelled as it is on disk: a case-insensitive disk would open `main` for `Main`.
    pub fn read_ref(&self, name: &str) -> Result<Option<Id>> {
        if !name.starts_with("refs/runs/") && !self.spelled_as_on_disk(name)? {
            return Ok(None);
        }
        self.read_listed_ref(name)
    }

    /// Like [`Repo::read_ref`], for a name that came from a directory listing and so is spelled
    /// as on disk already.
    fn read_listed_ref(&self, name: &str) -> Result<Option<Id>> {
        let text = match fs::read_to_string(self.common.join(name)) {
            Ok(text) => text,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::IsADirectory
                        | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e).with_context(|| format!("cannot read {name}")),
        };
        Id::parse(text.trim_end())
            .map(Some)
            .with_context(|| format!("{name} is corrupt"))
    }

    fn spelled_as_on_disk(&self, name: &str) -> Result<bool> {
        let mut dir = self.common.clone();
        for (depth, part) in name.split('/').enumerate() {
            if depth >= 2 {
                let entries = match fs::read_dir(&dir) {
                    Ok(entries) => entries,
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                        ) =>
                    {
                        return Ok(false);
                    }
                    Err(e) => return Err(e).with_context(|| format!("cannot read {name}")),
                };
                if !entries
                    .filter_map(|entry| entry.ok())
                    .any(|entry| entry.file_name() == part)
                {
                    return Ok(false);
                }
            }
            dir.push(part);
        }
        Ok(true)
    }

    /// Refuses a new branch or tag named `HEAD` or containing `..`, which read as revisions, or
    /// whose name cannot sit beside the refs under `prefix`, such as `refs/heads`: one it would
    /// replace, contain or sit inside, or one it differs from only in case.
    pub fn check_new_ref(&self, prefix: &str, name: &str) -> Result<()> {
        let kind = if prefix == "refs/tags" {
            "tag"
        } else {
            "branch"
        };
        if name == "HEAD" || name.contains("..") {
            bail!("{name} cannot be a {kind} name: it reads as a revision, so choose another");
        }
        for (full, _) in self.refs(prefix)? {
            let existing = &full[prefix.len() + 1..];
            if existing == name {
                bail!("a {kind} named {name} already exists");
            }
            if clashes(existing, name) {
                bail!("{name} cannot sit beside the {kind} {existing}; choose another name");
            }
        }
        Ok(())
    }

    /// Points `name` at `id`. Callers hold [`Repo::lock`] across the read that decided the update.
    pub fn write_ref(&self, name: &str, id: &Id) -> Result<()> {
        self.store.persist()?;
        write_atomic_in(&self.common.join(name), format!("{id}\n").as_bytes(), true)
            .with_context(|| format!("cannot update {name}"))
    }

    /// Deletes a ref and the directories it leaves empty, so that `a/b` going away lets a
    /// branch named `a` exist again.
    pub fn delete_ref(&self, name: &str) -> Result<()> {
        let path = self.common.join(name);
        fs::remove_file(&path).with_context(|| format!("cannot delete {name}"))?;
        let mut dir = path.parent();
        while let Some(d) =
            dir.filter(|d| d.parent().is_some_and(|p| p != self.common.join("refs")))
        {
            if fs::remove_dir(d).is_err() {
                break;
            }
            dir = d.parent();
        }
        Ok(())
    }

    /// Every ref under `prefix` (such as `refs/heads`), sorted by name.
    pub fn refs(&self, prefix: &str) -> Result<Vec<(String, Id)>> {
        let mut out = Vec::new();
        for name in files_below(&self.common, prefix)? {
            if let Some(id) = self.read_listed_ref(&name)? {
                out.push((name, id));
            }
        }
        Ok(out)
    }
}

/// Whether two ref names cannot both exist as files: one is a directory of the other, or they
/// differ only in case, which case-insensitive disks treat as the same name.
pub fn clashes(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    a == b || a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
}

/// A branch or tag name that is safe as a path under `refs/`: components of letters, digits,
/// `.`, `_` and `-`, none empty or starting with a dot, joined by single slashes.
pub fn check_ref_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 200
        && !name.contains(TEMP_PREFIX)
        && name.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.starts_with('-')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        });
    if !ok {
        bail!("{name:?} is not a valid name: use letters, digits, '.', '_', '-' and '/'");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ref_names() {
        for good in ["main", "ana/lr-sweep", "v1.2", "exp_3"] {
            check_ref_name(good).unwrap();
        }
        for bad in ["", "a//b", "../x", ".hidden", "-f", "a b", "x/", "HEAD:1"] {
            assert!(check_ref_name(bad).is_err(), "{bad}");
        }
    }
}
