//! Links a run to the same run in W&B or MLflow, and sends that run the metrics baros recorded.
//! baros depends on neither tracker: it drives the tracker's own Python client through the
//! `python3` on PATH. Without the client, a W&B link is still recorded and nothing is sent;
//! MLflow makes the run's id, so `--mlflow` refuses to start the command.

mod helper;
mod web;

use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::object::{Link, Outcome, Tracker, check_text, check_tracker_name};
use crate::output::count;

pub use helper::Reply;
use web::wandb_app;
pub use web::web_base;

/// A W&B project, as `entity/project`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Project {
    pub entity: String,
    pub project: String,
}

impl Project {
    pub fn parse(spec: &str) -> Result<Project> {
        let (entity, project) = spec
            .split_once('/')
            .with_context(|| format!("--wandb takes entity/project (got {spec:?})"))?;
        check_tracker_name(entity).context("the W&B entity")?;
        check_tracker_name(project).context("the W&B project")?;
        Ok(Project {
            entity: entity.to_owned(),
            project: project.to_owned(),
        })
    }
}

/// The trackers `baros run` was asked to link: a W&B project and an MLflow experiment name.
#[derive(Default)]
pub struct Request {
    pub wandb: Option<Project>,
    pub mlflow: Option<String>,
}

/// The links a run records, and the environment that points the command's own tracker calls
/// at the same runs.
#[derive(Default)]
pub struct Linked {
    pub links: Vec<Link>,
    pub env: Vec<(&'static str, String)>,
}

/// Picks the tracker runs before the command starts. The W&B run takes the id in WANDB_RUN_ID,
/// as a sweep agent sets it, or else the baros run's own. MLflow opens its run here, in the
/// experiment named, so the command's `mlflow.start_run()` continues it.
pub fn start(request: &Request, run: &str) -> Result<Linked> {
    let mut linked = Linked::default();
    if let Some(Project { entity, project }) = &request.wandb {
        let id = match std::env::var("WANDB_RUN_ID") {
            Ok(id) => {
                check_tracker_name(&id).context("WANDB_RUN_ID")?;
                id
            }
            Err(_) => run.to_owned(),
        };
        let app = wandb_app(std::env::var("WANDB_BASE_URL").ok().as_deref());
        linked.links.push(Link {
            tracker: Tracker::Wandb,
            id: format!("{entity}/{project}/{id}"),
            url: app.map(|app| format!("{app}/{entity}/{project}/runs/{id}")),
        });
        linked.env.extend([
            ("WANDB_ENTITY", entity.clone()),
            ("WANDB_PROJECT", project.clone()),
            ("WANDB_RUN_ID", id),
        ]);
    }
    if let Some(experiment) = &request.mlflow {
        if experiment.is_empty() {
            bail!("--mlflow takes the name of an experiment");
        }
        check_text(experiment, false).context("the MLflow experiment name")?;
        let (id, experiment, tracking_uri) = match helper::call("mlflow-start", &[experiment, run])
            .context("cannot open an MLflow run; nothing ran")?
        {
            Reply::Started {
                run,
                experiment,
                tracking_uri,
            } => (run, experiment, tracking_uri),
            Reply::Missing => bail!(
                "--mlflow needs the mlflow package, and the python3 on PATH cannot import it; nothing ran"
            ),
            Reply::Failed(why) => bail!("MLflow did not open a run: {why}; nothing ran"),
            Reply::Exported(_) => bail!("cannot open an MLflow run: malformed reply; nothing ran"),
        };
        linked.links.push(Link {
            tracker: Tracker::Mlflow,
            url: web_base(&tracking_uri)
                .map(|base| format!("{base}/#/experiments/{experiment}/runs/{id}")),
            id: id.clone(),
        });
        linked
            .env
            .extend([("MLFLOW_RUN_ID", id), ("MLFLOW_EXPERIMENT_ID", experiment)]);
    }
    for link in &linked.links {
        link.check()?;
    }
    Ok(linked)
}

/// How a linked run ended, for the trackers.
pub struct Ending<'a> {
    pub run: &'a str,
    pub outcome: Outcome,
    /// Milliseconds since the Unix epoch.
    pub ended: i64,
    /// The run's metrics as `step<TAB>name<TAB>value` lines.
    pub series: &'a Path,
}

/// Sends each linked tracker run the metrics and how the run ended, and returns what to tell
/// the user. The record is written by then, so a tracker that fails costs only its own copy.
pub fn finish(links: &[Link], ending: &Ending) -> Vec<String> {
    links
        .iter()
        .map(|link| {
            let shown = link.url.as_deref().unwrap_or(&link.id);
            let (title, id) = (link.tracker.title(), &link.id);
            match send(link, ending) {
                Ok(Reply::Exported(n)) => {
                    format!("sent {} to {title}: {shown}", count(n as usize, "value"))
                }
                Ok(Reply::Missing) => format!(
                    "warning: the python3 on PATH cannot import {}, so {title} run {id} did not get the metrics",
                    link.tracker.as_str()
                ),
                Ok(Reply::Failed(why)) => {
                    format!("warning: {title} run {id} did not get the metrics: {why}")
                }
                Ok(Reply::Started { .. }) => {
                    format!("warning: {title} run {id} did not get the metrics: malformed reply")
                }
                Err(e) => format!("warning: {title} run {id} did not get the metrics: {e:#}"),
            }
        })
        .collect()
}

fn send(link: &Link, ending: &Ending) -> Result<Reply> {
    let series = ending
        .series
        .to_str()
        .context("the series path is not UTF-8")?;
    match link.tracker {
        Tracker::Wandb => {
            let mut path = link.id.split('/');
            let (Some(entity), Some(project), Some(id)) = (path.next(), path.next(), path.next())
            else {
                bail!("malformed W&B run {}", link.id);
            };
            let exit_code = match ending.outcome {
                Outcome::Exited(code) => code,
                Outcome::Signaled(signal) => 128 + signal,
            };
            let exit_code = exit_code.to_string();
            let args = [entity, project, id, ending.run, &exit_code, series];
            helper::call("wandb-finish", &args)
        }
        Tracker::Mlflow => {
            let status = match ending.outcome {
                Outcome::Exited(0) => "FINISHED",
                Outcome::Exited(_) => "FAILED",
                Outcome::Signaled(_) => "KILLED",
            };
            let ended = ending.ended.to_string();
            helper::call("mlflow-finish", &[&link.id, status, &ended, series])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wandb_project_is_entity_and_project() {
        let project = Project::parse("team/gpt-small").unwrap();
        assert_eq!(
            (project.entity.as_str(), project.project.as_str()),
            ("team", "gpt-small")
        );
        for bad in [
            "gpt",
            "team/",
            "/gpt",
            "team/gpt/x",
            "team/..",
            "te am/gpt",
            "team/gpt?x",
        ] {
            assert!(Project::parse(bad).is_err(), "{bad}");
        }
    }
}
