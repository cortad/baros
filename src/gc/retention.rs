//! Which runs a retention rule keeps. Only runs that kept outputs take space worth reclaiming,
//! so runs without outputs are always kept.

use anyhow::Result;

use crate::compare::rank;
use crate::object::Run;

/// Keep the newest `last` runs with outputs, and for each metric in `best` the run with outputs
/// that did best by it: smallest first, or largest first when the name starts with `-`.
#[derive(Clone, Debug, Default)]
pub struct Retention {
    pub last: Option<usize>,
    pub best: Vec<String>,
}

/// A run with outputs the rule keeps, with each reason it is kept.
pub struct Kept<'a> {
    pub run: &'a Run,
    pub why: Vec<String>,
}

impl Retention {
    /// Whether the rule deletes nothing.
    pub fn is_empty(&self) -> bool {
        self.last.is_none() && self.best.is_empty()
    }

    /// Splits the runs with outputs among `runs`, which are newest first, into those the rule
    /// keeps and those it deletes. An empty rule keeps them all.
    pub fn split<'a>(&self, runs: &'a [Run]) -> Result<(Vec<Kept<'a>>, Vec<&'a Run>)> {
        let outputs: Vec<&Run> = runs.iter().filter(|r| r.output.is_some()).collect();
        let mut why = vec![Vec::new(); outputs.len()];
        if self.is_empty() {
            why.iter_mut()
                .for_each(|w| w.push("no rule given".to_owned()));
        }
        if let Some(last) = self.last {
            for reasons in why.iter_mut().take(last) {
                reasons.push(format!("one of the last {last}"));
            }
        }
        for spec in &self.best {
            let mut ranked = outputs.clone();
            let name = rank(&mut ranked, spec)?;
            let order = if spec.starts_with('-') {
                "largest"
            } else {
                "smallest"
            };
            let best = ranked[0];
            let at = outputs
                .iter()
                .position(|r| std::ptr::eq(*r, best))
                .expect("ranking keeps every run");
            why[at].push(format!("{order} {name}"));
        }
        let mut kept = Vec::new();
        let mut doomed = Vec::new();
        for (run, why) in outputs.into_iter().zip(why) {
            if why.is_empty() {
                doomed.push(run);
            } else {
                kept.push(Kept { run, why });
            }
        }
        Ok((kept, doomed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::collection::vec;
    use proptest::option;
    use proptest::prelude::*;

    use crate::id::Id;
    use crate::object::{Outcome, Signature};

    fn run(id: &str, started: i64, output: bool, loss: Option<f64>) -> Run {
        Run {
            id: id.into(),
            version: None,
            snapshot: Id::of(b"s"),
            output: output.then(|| Id::of(id.as_bytes())),
            author: Signature {
                name: "Ana Diaz".into(),
                email: String::new(),
                time: 0,
            },
            host: String::new(),
            started,
            ended: started,
            outcome: Outcome::Exited(0),
            command: vec!["true".into()],
            params: Vec::new(),
            metrics: loss.map(|l| ("loss".to_owned(), l)).into_iter().collect(),
            series: None,
            message: String::new(),
        }
    }

    fn ids(runs: &[&Run]) -> Vec<String> {
        runs.iter().map(|r| r.id.clone()).collect()
    }

    #[test]
    fn keeps_the_newest_and_the_best_and_every_run_without_outputs() {
        let runs = [
            run("r6", 6, true, Some(0.9)),
            run("r5", 5, false, Some(0.01)),
            run("r4", 4, true, Some(0.5)),
            run("r3", 3, true, Some(0.2)),
            run("r2", 2, true, None),
            run("r1", 1, true, Some(f64::NAN)),
        ];
        let rule = Retention {
            last: Some(1),
            best: vec!["loss".into(), "-loss".into()],
        };
        let (kept, doomed) = rule.split(&runs).unwrap();
        let kept: Vec<(String, Vec<String>)> = kept
            .into_iter()
            .map(|k| (k.run.id.clone(), k.why))
            .collect();
        assert_eq!(
            kept,
            [
                (
                    "r6".to_owned(),
                    vec!["one of the last 1".to_owned(), "largest loss".to_owned()]
                ),
                ("r3".to_owned(), vec!["smallest loss".to_owned()]),
            ]
        );
        assert_eq!(ids(&doomed), ["r4", "r2", "r1"]);
    }

    fn history() -> impl Strategy<Value = Vec<Run>> {
        vec((any::<bool>(), option::of(-1e3f64..1e3)), 1..24).prop_map(|specs| {
            let mut runs: Vec<Run> = specs
                .into_iter()
                .enumerate()
                .map(|(i, (output, loss))| run(&format!("r{i:02}"), i as i64, output, loss))
                .collect();
            runs.reverse();
            runs
        })
    }

    proptest! {
        #[test]
        fn a_rule_keeps_the_newest_and_the_best_and_deletes_only_the_rest(
            runs in history(),
            last in option::of(0usize..6),
            best in any::<bool>(),
        ) {
            let rule = Retention {
                last,
                best: if best { vec!["-loss".into()] } else { Vec::new() },
            };
            let reported = runs.iter().any(|r| r.output.is_some() && r.metric("loss").is_some());
            let Ok((kept, doomed)) = rule.split(&runs) else {
                prop_assert!(best && !reported);
                return Ok(());
            };
            let outputs: Vec<&Run> = runs.iter().filter(|r| r.output.is_some()).collect();
            prop_assert_eq!(kept.len() + doomed.len(), outputs.len());
            let kept: Vec<&str> = kept.iter().map(|k| k.run.id.as_str()).collect();
            for run in &doomed {
                prop_assert!(run.output.is_some());
                prop_assert!(!kept.contains(&run.id.as_str()));
            }
            if rule.is_empty() {
                prop_assert!(doomed.is_empty());
            }
            for newest in outputs.iter().take(last.unwrap_or(0)) {
                prop_assert!(kept.contains(&newest.id.as_str()));
            }
            if best {
                let top = outputs
                    .iter()
                    .filter_map(|r| r.metric("loss"))
                    .max_by(f64::total_cmp)
                    .unwrap();
                let kept_top = outputs
                    .iter()
                    .any(|r| r.metric("loss") == Some(top) && kept.contains(&r.id.as_str()));
                prop_assert!(kept_top);
            }
        }
    }

    #[test]
    fn an_empty_rule_keeps_everything_and_an_unreported_metric_is_refused() {
        let runs = [run("a", 2, true, None), run("b", 1, true, None)];
        let (kept, doomed) = Retention::default().split(&runs).unwrap();
        assert_eq!(kept.len(), 2);
        assert!(doomed.is_empty());
        let best = Retention {
            last: None,
            best: vec!["loss".into()],
        };
        let refused = best.split(&runs).err().unwrap();
        assert!(format!("{refused:#}").contains("no run here reported loss"));
    }
}
