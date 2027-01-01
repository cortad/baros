use anyhow::{Context, Result, bail};

use crate::repo::Repo;

pub fn config(repo: &Repo, key: &str, value: Option<&str>) -> Result<()> {
    let valid = key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if !valid || !key.contains('.') || key.starts_with('.') || key.ends_with('.') {
        bail!("config keys look like section.name, such as user.name");
    }
    if key.starts_with("remote.") && value.is_some() {
        bail!(
            "remotes change with `baros remote add` and `baros remote remove`, which also prepare the location and forget what this repository knew of the old one"
        );
    }
    match value {
        Some(value) => {
            if value.contains('\n') {
                bail!("config values are one line");
            }
            let _lock = repo.lock()?;
            let mut config = repo.config()?;
            config.set(key, value);
            config.save(repo)?;
        }
        None => println!(
            "{}",
            repo.config()?
                .get(key)
                .with_context(|| format!("{key} is not set"))?
        ),
    }
    Ok(())
}
