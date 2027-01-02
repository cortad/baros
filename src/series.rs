//! Reading back every value a run reported, which its record keeps as a file of
//! `step<TAB>name<TAB>value` lines.

use anyhow::{Context, Result, bail};

use crate::history::chunks;
use crate::object::{Run, check_metric_name};
use crate::remote;
use crate::repo::Repo;
use crate::snapshot::{Leaf, Snapshot};

pub struct Point {
    pub step: u64,
    pub name: String,
    /// The value as the series stores it, which parses back to exactly the value reported.
    pub text: String,
    pub value: f64,
}

/// Every value `run` reported, in the order it reported them, downloading the series first when
/// a fetch left it on a remote.
pub fn read(repo: &Repo, run: &Run) -> Result<Vec<Point>> {
    let Some(series) = run.series else {
        return Ok(Vec::new());
    };
    let wanted = Snapshot::from([(
        format!("the metrics of run {}", run.id),
        Leaf {
            content: series,
            exec: false,
        },
    )]);
    remote::fill(repo, &wanted)?;
    let mut bytes = Vec::new();
    let mut buf = Vec::new();
    for (id, _) in chunks(repo, &series)? {
        repo.store.read_into(&id, &mut buf)?;
        bytes.extend_from_slice(&buf);
    }
    let text = String::from_utf8(bytes).context("the metric series is not text")?;
    text.lines()
        .map(|line| {
            parse(line).with_context(|| format!("run {} has a malformed metric series", run.id))
        })
        .collect()
}

fn parse(line: &str) -> Result<Point> {
    let mut fields = line.split('\t');
    let (Some(step), Some(name), Some(text), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        bail!("a line is not step, name and value");
    };
    check_metric_name(name)?;
    Ok(Point {
        step: step.parse()?,
        name: name.to_owned(),
        text: text.to_owned(),
        value: text.parse()?,
    })
}

/// The smallest value of `name` in `points`, or the largest when `largest` holds, leaving NaN out.
pub fn best(points: &[Point], name: &str, largest: bool) -> Option<f64> {
    let values = points
        .iter()
        .filter(|p| p.name == name && !p.value.is_nan())
        .map(|p| p.value);
    if largest {
        values.max_by(f64::total_cmp)
    } else {
        values.min_by(f64::total_cmp)
    }
}
