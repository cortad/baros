//! A run's link to the same run in an experiment tracker, as the run record keeps it.

use anyhow::{Result, bail};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tracker {
    Wandb,
    Mlflow,
}

impl Tracker {
    pub fn as_str(self) -> &'static str {
        match self {
            Tracker::Wandb => "wandb",
            Tracker::Mlflow => "mlflow",
        }
    }

    /// The name people know the tracker by.
    pub fn title(self) -> &'static str {
        match self {
            Tracker::Wandb => "W&B",
            Tracker::Mlflow => "MLflow",
        }
    }

    fn parse(s: &str) -> Result<Tracker> {
        Ok(match s {
            "wandb" => Tracker::Wandb,
            "mlflow" => Tracker::Mlflow,
            _ => bail!("unknown tracker {s:?}"),
        })
    }
}

/// Which tracker run a baros run is, by the tracker's id and, where one is known, the page
/// that shows it. A W&B id is the run's path, `entity/project/run`; an MLflow id is the run id.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Link {
    pub tracker: Tracker,
    pub id: String,
    pub url: Option<String>,
}

impl Link {
    pub fn encode(&self) -> String {
        let id = format!("{} {}", self.tracker.as_str(), self.id);
        match &self.url {
            Some(url) => format!("{id} {url}"),
            None => id,
        }
    }

    pub fn decode(value: &str) -> Result<Link> {
        let mut fields = value.split(' ');
        let (Some(tracker), Some(id), url, None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            bail!("malformed link {value:?}");
        };
        let link = Link {
            tracker: Tracker::parse(tracker)?,
            id: id.to_owned(),
            url: url.map(str::to_owned),
        };
        link.check()?;
        Ok(link)
    }

    pub fn check(&self) -> Result<()> {
        match self.tracker {
            Tracker::Wandb => {
                let parts: Vec<&str> = self.id.split('/').collect();
                if parts.len() != 3 {
                    bail!("a W&B run is entity/project/run (got {:?})", self.id);
                }
                parts.into_iter().try_for_each(check_tracker_name)?;
            }
            Tracker::Mlflow => check_tracker_name(&self.id)?,
        }
        self.url.as_deref().map_or(Ok(()), check_url)
    }
}

/// A W&B entity, project or run id, or an MLflow run or experiment id: letters, digits and
/// `_ - .`, starting with a letter or digit, so that it is one safe segment of a URL path.
pub fn check_tracker_name(name: &str) -> Result<()> {
    let ok = name.len() <= 128
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b));
    if !ok {
        bail!(
            "tracker names are letters, digits and _ - ., starting with a letter or digit (got {name:?})"
        );
    }
    Ok(())
}

/// A tracker page: http or https, printable ASCII with none of the characters that need
/// quoting, and no `@`, so that it never carries a user or password.
pub fn check_url(url: &str) -> Result<()> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let ok = url.len() <= 1024
        && rest.is_some_and(|r| !r.is_empty() && !r.starts_with(['/', '#', '?']))
        && url
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"\"<>\\^`{|}@".contains(&b));
    if !ok {
        bail!("malformed tracker URL {url:?}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_decode_to_what_was_encoded() {
        for link in [
            Link {
                tracker: Tracker::Wandb,
                id: "team/gpt-small/k3x9p2mq".into(),
                url: Some("https://wandb.ai/team/gpt-small/runs/k3x9p2mq".into()),
            },
            Link {
                tracker: Tracker::Mlflow,
                id: "0f3c9a".into(),
                url: None,
            },
        ] {
            assert_eq!(Link::decode(&link.encode()).unwrap(), link);
        }
    }

    #[test]
    fn links_from_another_writer_are_checked() {
        for hostile in [
            "wandb team/gpt",
            "wandb team/../runs/x",
            "wandb team/gpt/x/y",
            "comet a/b/c",
            "mlflow run extra url",
            "mlflow 0f3c https://user:pw@mlflow.example.com/",
            "mlflow 0f3c javascript:alert(1)",
            "mlflow 0f3c https://x/\u{1b}[2J",
            "mlflow 0f3c https:///path",
            "mlflow .hidden",
            "mlflow 0f3c ",
        ] {
            assert!(Link::decode(hostile).is_err(), "{hostile:?}");
        }
    }
}
