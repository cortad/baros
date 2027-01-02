//! The files `baros run -o` keeps with a run.

use std::fs::Metadata;

use anyhow::{Result, bail};

use super::scan::{Ignores, scan_with};
use super::{IGNORE_FILE, Spec, deltas, store};
use crate::index::{Index, is_exec};
use crate::output::clean;
use crate::pool;
use crate::repo::Repo;
use crate::snapshot::{Leaf, Snapshot};

/// What `-o` kept, and what it left out that the run should mention.
pub struct Outputs {
    pub files: Snapshot,
    /// Files left out because they are named as credentials are.
    pub credentials: Vec<String>,
    /// Whether `-o .` met a `.barosignore`, whose rules it follows.
    pub ignoring: bool,
}

/// Stores the files under `specs` as they are on disk, tracked or not, without touching the
/// index. A path `-o` names is kept whole, ignored or not: checkpoints are ignored to keep them
/// out of commits, and `-o` asks for them. `-o .` follows the ignore rules, or it would take every
/// virtual environment and cache in the tree. Files named the way credentials are, such as
/// `.env` or a private key, are left out unless `-o` names the file itself, since a push sends
/// outputs to the remote whole.
pub fn stored(repo: &Repo, specs: &[Spec]) -> Result<Outputs> {
    let index = Index::load(repo)?;
    let (whole, named): (Vec<Spec>, Vec<Spec>) =
        specs.iter().cloned().partition(|spec| spec.is_empty());
    let mut found = scan_with(repo, &index, &named, Ignores::Skip)?;
    if !whole.is_empty() {
        found.extend(scan_with(repo, &index, &whole, Ignores::Follow)?);
    }
    if found.is_empty() {
        bail!("none of the outputs {} exist", clean(&specs.join(", ")));
    }
    let ignoring = !whole.is_empty()
        && found
            .keys()
            .any(|path| path.rsplit('/').next() == Some(IGNORE_FILE));
    let credentials: Vec<String> = found
        .keys()
        .filter(|path| is_credential(path) && !specs.contains(path))
        .cloned()
        .collect();
    for path in &credentials {
        found.remove(path);
    }

    let deltas = deltas(repo)?;
    let files: Vec<(&String, &Metadata)> = found.iter().collect();
    let leaves = pool::map(pool::cores(), &files, |&(path, meta)| -> Result<Leaf> {
        let was = index
            .entries
            .get(path)
            .map(|e| e.leaf.content)
            .filter(|_| deltas);
        Ok(Leaf {
            content: store(repo, path, meta, was)?,
            exec: is_exec(meta),
        })
    });
    let files = files
        .iter()
        .zip(leaves)
        .map(|(&(path, _), leaf)| Ok((path.clone(), leaf?)))
        .collect::<Result<_>>()?;
    Ok(Outputs {
        files,
        credentials,
        ignoring,
    })
}

const CREDENTIAL_DIRS: [&str; 3] = [".aws", ".ssh", ".gnupg"];
const CREDENTIAL_FILES: [&str; 9] = [
    ".env",
    ".netrc",
    ".pgpass",
    ".pypirc",
    ".npmrc",
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
];
const CREDENTIAL_EXTENSIONS: [&str; 4] = ["pem", "key", "p12", "pfx"];

/// Whether `path` is named as credentials usually are: environment files, private keys and
/// certificates, the files of tools that keep tokens, and the directories of the AWS CLI, ssh
/// and GnuPG.
fn is_credential(path: &str) -> bool {
    let mut parts = path.rsplit('/');
    let name = parts.next().unwrap_or_default().to_ascii_lowercase();
    parts.any(|dir| CREDENTIAL_DIRS.contains(&dir))
        || CREDENTIAL_FILES.contains(&name.as_str())
        || name.starts_with(".env.")
        || name.contains("credentials")
        || name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| CREDENTIAL_EXTENSIONS.contains(&ext))
}

#[cfg(test)]
mod tests {
    use super::is_credential;

    #[test]
    fn credentials_are_known_by_their_names() {
        for path in [
            ".env",
            "app/.env.production",
            "id_ed25519",
            "deploy/server.PEM",
            "tls.key",
            ".aws/config",
            "home/.ssh/known_hosts",
            "gcp-credentials.json",
            ".netrc",
        ] {
            assert!(is_credential(path), "{path}");
        }
        for path in [
            "checkpoints/step-1000.pt",
            "id_to_label.json",
            "id_ed25519.pub",
            "environment.yaml",
            "keys.txt",
            "monkey.png",
            "data/aws/shard.jsonl",
        ] {
            assert!(!is_credential(path), "{path}");
        }
    }
}
