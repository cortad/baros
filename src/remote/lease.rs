//! The lease a gc holds on a remote while it deletes. A push looks at it before it sends and
//! again once its refs are written: a gc that started in between may have read the refs before
//! the push wrote them and deleted objects the push relied on, so the push waits for that gc to
//! finish and puts back whatever is missing.

use std::io::Write;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use super::Remote;
use crate::output::date;
use crate::repo::now_ms;
use crate::run::hostname;

const KEY: &str = "gc";
const POLL: Duration = Duration::from_secs(2);

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Lease {
    /// No gc is running; this many have finished.
    Idle(u64),
    /// A gc is running, started at `started` (ms since the epoch) on `host`; it finishes as
    /// the `generation`th.
    Running {
        generation: u64,
        started: i64,
        host: String,
    },
}

impl Lease {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Lease::Idle(generation) => format!("idle {generation}\n"),
            Lease::Running {
                generation,
                started,
                host,
            } => format!("running {generation} {started} {host}\n"),
        }
        .into_bytes()
    }

    /// Parses a lease, accepting only what [`Lease::encode`] writes. Anyone who can write to
    /// the remote can write this key, so anything else is refused rather than guessed at.
    pub fn parse(bytes: &[u8]) -> Result<Lease> {
        let lease = std::str::from_utf8(bytes)
            .ok()
            .and_then(|text| text.strip_suffix('\n'))
            .and_then(|line| match line.split(' ').collect::<Vec<_>>()[..] {
                ["idle", generation] => Some(Lease::Idle(generation.parse().ok()?)),
                ["running", generation, started, host] if is_host(host) => Some(Lease::Running {
                    generation: generation.parse().ok()?,
                    started: started.parse().ok()?,
                    host: host.to_owned(),
                }),
                _ => None,
            })
            .filter(|lease| lease.encode() == bytes);
        lease.context(
            "the remote's gc lease is corrupt; nothing was sent or deleted, and \
             `baros gc --remote <name> --apply --take-over` replaces it",
        )
    }

    fn describe(&self) -> String {
        match self {
            Lease::Idle(_) => "no gc".to_owned(),
            Lease::Running { started, host, .. } => {
                format!(
                    "a gc started on {host} at {}",
                    date(started.div_euclid(1000))
                )
            }
        }
    }
}

fn is_host(host: &str) -> bool {
    (1..=253).contains(&host.len())
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// The lease as it is stored, and what it says. A remote that never had a gc has none.
fn read(remote: &dyn Remote) -> Result<(Option<Vec<u8>>, Lease)> {
    let raw = remote.get(KEY)?;
    let lease = match &raw {
        Some(bytes) => Lease::parse(bytes)?,
        None => Lease::Idle(0),
    };
    Ok((raw, lease))
}

/// A lease this process holds on a remote.
pub struct Held<'a> {
    remote: &'a dyn Remote,
    name: String,
    mine: Lease,
}

/// Takes the lease on `remote`, or refuses while another gc holds it. `take_over` takes it
/// from a gc that was stopped before it let go, or replaces one that is corrupt; taking it
/// from one still running lets a push lose objects. Generations wrap, so that every lease
/// taken differs from the one before it, which is all a push compares.
pub fn take<'a>(remote: &'a dyn Remote, name: &str, take_over: bool) -> Result<Held<'a>> {
    let raw = remote.get(KEY)?;
    let lease = raw.as_deref().map(Lease::parse).transpose();
    let generation = match lease {
        Ok(None) => 1,
        Ok(Some(Lease::Idle(done))) => done.wrapping_add(1),
        Ok(Some(Lease::Running { generation, .. })) if take_over => generation.wrapping_add(1),
        Err(_) if take_over => 1,
        Ok(Some(running)) => bail!(
            "{} holds {name}. Wait for it to finish; if it was stopped, `--take-over` takes its lease",
            running.describe()
        ),
        Err(corrupt) => return Err(corrupt),
    };
    let host: String = hostname()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .take(253)
        .collect();
    let mine = Lease::Running {
        generation,
        started: now_ms(),
        host,
    };
    if !remote.swap(KEY, raw.as_deref(), &mine.encode())? {
        bail!("another gc took {name} at the same moment; nothing was deleted");
    }
    Ok(Held {
        remote,
        name: name.to_owned(),
        mine,
    })
}

impl Held<'_> {
    /// Lets go of the lease, which tells pushes that ran meanwhile to check what they sent.
    pub fn release(self) -> Result<()> {
        let Lease::Running { generation, .. } = self.mine else {
            unreachable!("a held lease is running")
        };
        let done = Lease::Idle(generation).encode();
        if !self.remote.swap(KEY, Some(&self.mine.encode()), &done)? {
            bail!(
                "another gc took over {}'s lease while this one ran; pushes made meanwhile may lack objects, and pushing them again restores those",
                self.name
            );
        }
        Ok(())
    }
}

/// The lease as a push finds it before sending anything, refusing while a gc runs.
pub fn before_push(remote: &dyn Remote, name: &str) -> Result<Option<Vec<u8>>> {
    let (raw, lease) = read(remote)?;
    if matches!(lease, Lease::Running { .. }) {
        bail!(
            "{} is deleting what nothing reaches on {name}; push once it finishes",
            lease.describe()
        );
    }
    Ok(raw)
}

/// Called once a push has written its refs, with the lease as [`before_push`] found it. Until
/// no gc has started since the last look, waits for the one running and calls `restore`, which
/// puts back what the push sent that the remote lacks and returns how many objects that was.
pub fn after_push(
    remote: &dyn Remote,
    name: &str,
    mut seen: Option<Vec<u8>>,
    restore: impl Fn() -> Result<usize>,
) -> Result<usize> {
    let mut restored = 0;
    let mut said = false;
    loop {
        let (raw, lease) = read(remote)?;
        if raw == seen {
            return Ok(restored);
        }
        if let Lease::Running { .. } = lease {
            if !said {
                let _ = writeln!(
                    std::io::stderr(),
                    "waiting for {} on {name} during this push, to put back what it removed",
                    lease.describe()
                );
                said = true;
            }
            thread::sleep(POLL);
            continue;
        }
        restored += restore()?;
        seen = raw;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn lease() -> impl Strategy<Value = Lease> {
        prop_oneof![
            any::<u64>().prop_map(Lease::Idle),
            (any::<u64>(), any::<i64>(), "[A-Za-z0-9._-]{1,253}").prop_map(
                |(generation, started, host)| Lease::Running {
                    generation,
                    started,
                    host,
                }
            ),
        ]
    }

    proptest! {
        #[test]
        fn every_lease_round_trips(lease in lease()) {
            prop_assert_eq!(Lease::parse(&lease.encode()).unwrap(), lease);
        }

        #[test]
        fn whatever_parses_is_exactly_what_encode_writes(bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
            if let Ok(lease) = Lease::parse(&bytes) {
                prop_assert_eq!(lease.encode(), bytes);
            }
        }

        #[test]
        fn near_misses_of_a_lease_parse_only_if_canonical(
            lease in lease(),
            at in any::<prop::sample::Index>(),
            byte in any::<u8>(),
        ) {
            let mut bytes = lease.encode();
            let i = at.index(bytes.len());
            bytes[i] = byte;
            if let Ok(parsed) = Lease::parse(&bytes) {
                prop_assert_eq!(parsed.encode(), bytes);
            }
        }
    }

    use std::cell::Cell;

    use super::super::dir::Dir;

    fn remote() -> (tempfile::TempDir, Dir) {
        let dir = tempfile::tempdir().unwrap();
        let remote = Dir::new(dir.path().to_str().unwrap());
        (dir, remote)
    }

    #[test]
    fn a_push_puts_back_what_a_gc_that_started_during_it_may_have_removed() {
        let (_dir, remote) = remote();
        let calls = Cell::new(0);
        let restore = || {
            calls.set(calls.get() + 1);
            Ok(1)
        };

        let seen = before_push(&remote, "origin").unwrap();
        assert_eq!(after_push(&remote, "origin", seen, restore).unwrap(), 0);
        assert_eq!(calls.get(), 0, "no gc ran, so nothing is checked");

        let seen = before_push(&remote, "origin").unwrap();
        take(&remote, "origin", false).unwrap().release().unwrap();
        assert_eq!(after_push(&remote, "origin", seen, restore).unwrap(), 1);
        assert_eq!(calls.get(), 1);

        let seen = before_push(&remote, "origin").unwrap();
        let held = take(&remote, "origin", false).unwrap();
        let refused = before_push(&remote, "origin").unwrap_err();
        assert!(
            format!("{refused:#}").contains("push once it finishes"),
            "{refused:#}"
        );
        let again = take(&remote, "origin", false).err().unwrap();
        assert!(format!("{again:#}").contains("--take-over"), "{again:#}");
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                held.release().unwrap();
            });
            assert_eq!(after_push(&remote, "origin", seen, restore).unwrap(), 1);
        });
        assert_eq!(
            calls.get(),
            2,
            "the push waited for the gc, then put back once"
        );
        assert_eq!(remote.get(KEY).unwrap().unwrap(), b"idle 2\n");
    }

    #[test]
    fn a_lease_taken_over_cannot_be_released_by_the_gc_that_lost_it() {
        let (_dir, remote) = remote();
        let stopped = take(&remote, "origin", false).unwrap();
        let taken = take(&remote, "origin", true).unwrap();
        let refused = stopped.release().unwrap_err();
        assert!(format!("{refused:#}").contains("took over"), "{refused:#}");
        taken.release().unwrap();
        assert_eq!(remote.get(KEY).unwrap().unwrap(), b"idle 2\n");
    }

    #[test]
    fn leases_round_trip_and_nothing_else_parses() {
        for lease in [
            Lease::Idle(0),
            Lease::Idle(u64::MAX),
            Lease::Running {
                generation: 3,
                started: 1_767_225_600_000,
                host: "gpu-7.cluster".into(),
            },
        ] {
            assert_eq!(Lease::parse(&lease.encode()).unwrap(), lease);
        }
        for bad in [
            &b""[..],
            b"idle 1",
            b"idle +1\n",
            b"idle 01\n",
            b"idle 1\n\n",
            b"running 1 2\n",
            b"running 1 2 a b\n",
            b"running 1 2 a/b\n",
            b"running 1 x host\n",
            b"stopped 1\n",
        ] {
            assert!(
                Lease::parse(bad).is_err(),
                "{:?}",
                String::from_utf8_lossy(bad)
            );
        }
    }
}
