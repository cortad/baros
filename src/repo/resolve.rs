//! Turning what a user types into a commit.

use std::fs;

use anyhow::{Context, Result, bail};

use super::{Repo, check_ref_name};
use crate::id::Id;
use crate::object::check_run_id;

impl Repo {
    /// Resolves a revision to a commit: a branch, tag, run, remote branch, `HEAD` or a hash
    /// prefix, followed by any number of `~N` and `^` steps to first parents.
    pub fn resolve(&self, rev: &str) -> Result<Id> {
        let base_len = rev.find(['~', '^']).unwrap_or(rev.len());
        let (base, mut steps) = rev.split_at(base_len);
        let mut id = self.resolve_base(base)?;
        while !steps.is_empty() {
            let digits_end = steps[1..].find(['~', '^']).map_or(steps.len(), |i| i + 1);
            let count = match (&steps[..1], &steps[1..digits_end]) {
                ("^", "") => 1,
                ("~", "") => 1,
                ("~", n) => n
                    .parse()
                    .with_context(|| format!("malformed revision {rev:?}"))?,
                _ => bail!("malformed revision {rev:?}"),
            };
            for _ in 0..count {
                id = *self
                    .commit(&id)?
                    .parents
                    .first()
                    .with_context(|| format!("{rev} goes past the first commit"))?;
            }
            steps = &steps[digits_end..];
        }
        Ok(id)
    }

    fn resolve_base(&self, base: &str) -> Result<Id> {
        if base == "HEAD" {
            return self.head_commit()?.context(
                "HEAD has no commits yet; record one with `baros add` and `baros commit`",
            );
        }
        if check_ref_name(base).is_ok() {
            let prefixes: &[&str] = if base.starts_with("refs/") {
                &[""]
            } else {
                &["refs/heads/", "refs/tags/", "refs/remotes/"]
            };
            for prefix in prefixes {
                if let Some(id) = self.read_ref(&format!("{prefix}{base}"))? {
                    return Ok(id);
                }
            }
        }
        if check_run_id(base).is_ok() && self.common.join("refs/runs").join(base).is_file() {
            let run = self.run(base)?;
            return run
                .output
                .or(run.version)
                .with_context(|| format!("run {base} has no version"));
        }
        self.resolve_prefix(base)
    }

    fn resolve_prefix(&self, prefix: &str) -> Result<Id> {
        let hex = prefix.len() >= 4
            && prefix
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !hex {
            bail!(unknown(prefix));
        }
        let dir = self.store.root().join(&prefix[..2]);
        let mut found = None;
        for entry in fs::read_dir(&dir).into_iter().flatten() {
            let name = format!("{}{}", &prefix[..2], entry?.file_name().to_string_lossy());
            let Some(id) = Id::parse(&name).filter(|_| name.starts_with(prefix)) else {
                continue;
            };
            if self.commit(&id).is_ok() {
                if found.is_some() {
                    bail!("{prefix} matches more than one commit");
                }
                found = Some(id);
            }
        }
        found.with_context(|| unknown(prefix))
    }
}

fn unknown(rev: &str) -> String {
    format!(
        "unknown revision or run {rev:?} (see `baros branch`, `baros tag`, `baros log` and `baros runs`)"
    )
}
