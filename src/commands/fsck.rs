use anyhow::{Result, bail};

use crate::output::{clean, count, size};
use crate::repo::Repo;

pub fn fsck(repo: &Repo, full: bool) -> Result<()> {
    let report = crate::fsck::fsck(repo, full)?;
    for problem in &report.problems {
        println!("{}", clean(problem));
    }
    println!(
        "checked {}, {} and {} of file contents",
        count(report.refs, "ref"),
        count(report.objects, "object"),
        size(report.bytes)
    );
    let (chunks, bytes) = report.not_downloaded;
    if chunks > 0 {
        println!(
            "{} ({}) not downloaded: a checkout brings them in from the remote, and --full counts them as missing",
            count(chunks, "chunk"),
            size(bytes)
        );
    }
    if !report.problems.is_empty() {
        bail!("found {}", count(report.problems.len(), "problem"));
    }
    Ok(())
}
