//! Runs deleted on a remote. Each leaves a marker, so that a push from a clone that still has
//! the run does not send it back and a fetch does not bring it in.

use std::collections::HashSet;

use anyhow::Result;

use super::Remote;
use super::graph::names;
use crate::id::Id;
use crate::object::check_run_id;

const PREFIX: &str = "deleted/runs/";

/// The runs deleted on `remote`.
pub fn runs(remote: &dyn Remote) -> Result<HashSet<String>> {
    Ok(names(remote.list(PREFIX)?, PREFIX)
        .into_iter()
        .filter(|run| check_run_id(run).is_ok())
        .collect())
}

/// Marks `run`, whose record is `record`, as deleted on `remote`. Comes before the run's ref
/// is deleted, so a gc stopped in between leaves a run that fetches and pushes already skip.
pub fn mark(remote: &dyn Remote, run: &str, record: &Id) -> Result<()> {
    remote.swap(
        &format!("{PREFIX}{run}"),
        None,
        format!("{record}\n").as_bytes(),
    )?;
    Ok(())
}
