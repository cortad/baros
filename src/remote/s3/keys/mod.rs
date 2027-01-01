//! Who is asking: the keys requests are signed with, found in the order the AWS tools look for
//! them, and fetched again before they expire so a long push outlives them.

mod metadata;
mod process;
mod sha1;
mod sso;
mod sts;
#[cfg(test)]
mod test_server;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use ureq::http::Response;
use ureq::{Agent, Body};

use super::config::{Aws, check_profile, env, profile_value};
use super::tags;
use crate::repo::now_ms;

/// Temporary keys are fetched again this long before they expire, or halfway through their
/// lifetime when that is shorter.
const AHEAD: i64 = 300;

/// When fetching new keys fails while the current ones still work, the next try waits this long.
const RETRY_FETCH: i64 = 30;

const NONE: &str = "no S3 credentials: set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY, or configure the active profile in ~/.aws";
const NO_ROLE: &str = "no S3 credentials: set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY, configure the active profile in ~/.aws, or run on an EC2 instance with a role";

#[derive(Clone)]
pub(super) struct Credentials {
    pub(super) access: String,
    pub(super) secret: String,
    pub(super) token: Option<String>,
    /// Unix seconds when the keys stop working, for temporary ones.
    expires: Option<i64>,
}

impl Credentials {
    /// Checks keys from a source before they go into request headers.
    fn new(
        access: String,
        secret: String,
        token: Option<String>,
        expires: Option<i64>,
        from: &str,
    ) -> Result<Credentials> {
        let usable = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic());
        if !usable(&access) || !usable(&secret) || token.as_deref().is_some_and(|t| !usable(t)) {
            bail!("{from} gave malformed S3 credentials");
        }
        if expires.is_some_and(|t| t <= now()) {
            bail!("{from} gave S3 credentials that have already expired");
        }
        Ok(Credentials {
            access,
            secret,
            token,
            expires,
        })
    }

    /// Reads keys out of a JSON reply. `names` are the fields of the access key, secret,
    /// session token and expiry time, which each source spells its own way.
    fn from_json(value: &Value, names: [&str; 4], from: &str) -> Result<Credentials> {
        let text = |name: &str| value.get(name).and_then(Value::as_str).map(str::to_owned);
        let required = |name: &str| text(name).with_context(|| format!("{from} gave no {name}"));
        let expires = text(names[3])
            .map(|time| {
                unix_time(&time).with_context(|| format!("{from} gave no usable {}", names[3]))
            })
            .transpose()?;
        Credentials::new(
            required(names[0])?,
            required(names[1])?,
            text(names[2]),
            expires,
            from,
        )
    }
}

/// Where the keys come from, with what it takes to fetch them again.
enum Source {
    Fixed(Credentials),
    Process(String),
    Sso(sso::Sso),
    WebIdentity(sts::WebIdentity),
    Container(metadata::Container),
    Instance(String),
}

/// The keys in use, shared by every thread of a transfer.
pub(super) struct Keys {
    source: Source,
    agent: Agent,
    held: Mutex<Held>,
}

struct Held {
    keys: Arc<Credentials>,
    refresh_at: i64,
}

impl Held {
    fn new(keys: Credentials, now: i64) -> Held {
        let refresh_at = match keys.expires {
            Some(expires) => expires - ((expires - now) / 2).min(AHEAD),
            None => i64::MAX,
        };
        Held {
            keys: Arc::new(keys),
            refresh_at,
        }
    }
}

impl Keys {
    /// Finds the keys the AWS tools would use: the environment's static keys, then the active
    /// profile's static keys, `credential_process` and SSO login, then a web identity token,
    /// container credentials, and last the EC2 instance role. The last two are the machine's
    /// own keys, and are used only when `aws` says the bucket is on AWS.
    pub(super) fn load(region: &str, aws: bool) -> Result<Keys> {
        let agent = agent();
        let source = source(region, aws)?;
        let keys = match (&source, fetch(&source, &agent)) {
            (Source::Instance(_), keys) => keys.context(NO_ROLE)?,
            (_, keys) => keys?,
        };
        Ok(Keys {
            source,
            agent,
            held: Mutex::new(Held::new(keys, now())),
        })
    }

    /// The keys to sign with now. One thread fetches new ones when they are due while the rest
    /// wait for it; if that fails while the current keys still work, they stay in use.
    pub(super) fn current(&self) -> Result<Arc<Credentials>> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let now = now();
        if now < held.refresh_at {
            return Ok(held.keys.clone());
        }
        match fetch(&self.source, &self.agent) {
            Ok(keys) => *held = Held::new(keys, now),
            Err(error) if held.keys.expires.is_some_and(|t| now + RETRY_FETCH < t) => {
                eprintln!("warning: cannot renew the S3 credentials yet: {error:#}");
                held.refresh_at = now + RETRY_FETCH;
            }
            Err(error) => return Err(error.context("the S3 credentials expired")),
        }
        Ok(held.keys.clone())
    }
}

fn source(region: &str, aws: bool) -> Result<Source> {
    if let (Some(access), Some(secret)) = (env("AWS_ACCESS_KEY_ID"), env("AWS_SECRET_ACCESS_KEY")) {
        let token = env("AWS_SESSION_TOKEN");
        let keys = Credentials::new(access, secret, token, None, "the environment")?;
        return Ok(Source::Fixed(keys));
    }
    check_profile()?;
    let key = |name| profile_value(Aws::Credentials, name);
    if let (Some(access), Some(secret)) = (key("aws_access_key_id"), key("aws_secret_access_key")) {
        let token = key("aws_session_token");
        let keys = Credentials::new(access, secret, token, None, "~/.aws/credentials")?;
        return Ok(Source::Fixed(keys));
    }
    let command = profile_value(Aws::Config, "credential_process")
        .or_else(|| profile_value(Aws::Credentials, "credential_process"));
    if let Some(command) = command {
        return Ok(Source::Process(command));
    }
    if let Some(sso) = sso::Sso::configured()? {
        return Ok(Source::Sso(sso));
    }
    if let Some(web) = sts::WebIdentity::configured(region)? {
        return Ok(Source::WebIdentity(web));
    }
    if !aws {
        bail!(NONE);
    }
    if let Some(container) = metadata::Container::configured()? {
        return Ok(Source::Container(container));
    }
    if env("AWS_EC2_METADATA_DISABLED").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
        bail!(NONE);
    }
    Ok(Source::Instance(metadata::instance_endpoint()?))
}

/// The client credentials are fetched with. The metadata addresses either answer at once or
/// do not exist, so waiting long to connect only delays the error on machines without them.
fn agent() -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(2)))
        .timeout_global(Some(Duration::from_secs(20)))
        .max_redirects(0)
        .build()
        .new_agent()
}

fn fetch(source: &Source, agent: &Agent) -> Result<Credentials> {
    match source {
        Source::Fixed(keys) => Ok(keys.clone()),
        Source::Process(command) => process::run(command),
        Source::Sso(sso) => sso.fetch(agent),
        Source::WebIdentity(web) => web.fetch(agent),
        Source::Container(container) => container.fetch(agent),
        Source::Instance(endpoint) => metadata::instance(endpoint, agent),
    }
}

/// The body of a reply from a credential endpoint, or an error naming `from` when it refused.
/// An error reports the status and, for AWS's XML errors, their code and message, but never
/// the rest of a body, since a body can hold keys.
fn body(reply: Result<Response<Body>, ureq::Error>, from: &str) -> Result<String> {
    let mut reply = reply.with_context(|| format!("cannot reach {from}"))?;
    let status = reply.status();
    let text = reply
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_string()
        .with_context(|| format!("cannot read the reply from {from}"))?;
    if !status.is_success() {
        let code = tags(&text, "Code").next().unwrap_or_default();
        let message = tags(&text, "Message").next().unwrap_or_default();
        let detail = format!("{status} {code} {message}");
        bail!("{from} answered {}", detail.trim_end());
    }
    Ok(text)
}

fn now() -> i64 {
    now_ms() / 1000
}

/// The message of a fetch that should have failed. Credentials have no `Debug`, so that keys
/// can never end up in a log, which rules out `unwrap_err`.
#[cfg(test)]
fn refusal(result: Result<Credentials>) -> String {
    match result {
        Ok(_) => panic!("the keys were accepted"),
        Err(error) => format!("{error:#}"),
    }
}

/// Unix seconds of an RFC 3339 time such as `2027-01-01T12:00:00Z`, the way the AWS tools
/// write expiry times. Fractions of a second are dropped.
fn unix_time(text: &str) -> Option<i64> {
    let (date, time) = text.split_once(['T', 't', ' '])?;
    let (clock, offset) = match time.strip_suffix(['Z', 'z']).or(time.strip_suffix("UTC")) {
        Some(clock) => (clock, 0),
        None => zoned(time)?,
    };
    let [year, month, day] = numbers(date, '-')?;
    let whole = clock.split_once('.').map_or(clock, |(whole, _)| whole);
    let [hour, minute, second] = numbers(whole, ':')?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// A time of day ending in an offset such as `+02:00`, split into the clock and the offset in
/// seconds east of UTC.
fn zoned(time: &str) -> Option<(&str, i64)> {
    let (clock, zone) = time.split_at(time.rfind(['+', '-'])?);
    let (hours, minutes) = zone[1..].split_once(':')?;
    let seconds = (digits(hours)? * 60 + digits(minutes)?) * 60;
    let offset = if zone.starts_with('-') {
        -seconds
    } else {
        seconds
    };
    Some((clock, offset))
}

fn numbers(text: &str, separator: char) -> Option<[i64; 3]> {
    let mut parts = text.split(separator).map(digits);
    let out = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(out)
}

fn digits(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// Days since 1970-01-01 of a date in the proleptic Gregorian calendar.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year.rem_euclid(400);
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::civil_date;

    #[test]
    fn reads_expiry_times_as_the_aws_tools_write_them() {
        assert_eq!(unix_time("2015-08-30T12:36:00Z"), Some(1_440_938_160));
        assert_eq!(unix_time("2015-08-30T12:36:00.123Z"), Some(1_440_938_160));
        assert_eq!(unix_time("2015-08-30T12:36:00UTC"), Some(1_440_938_160));
        assert_eq!(unix_time("2015-08-30T14:36:00+02:00"), Some(1_440_938_160));
        assert_eq!(unix_time("2015-08-30T07:36:00-05:00"), Some(1_440_938_160));
        assert_eq!(unix_time("1970-01-01T00:00:00Z"), Some(0));
        for bad in [
            "",
            "2015-08-30",
            "2015-13-30T12:36:00Z",
            "2015-08-30T12:36Z",
            "x",
        ] {
            assert_eq!(unix_time(bad), None, "{bad}");
        }
        for days in [-1, 0, 59, 60, 11_016, 20_819, 100_000] {
            let (y, m, d) = civil_date(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }

    #[test]
    fn temporary_keys_are_renewed_ahead_of_expiry() {
        let now = now();
        let keys = |expires| Credentials::new("A".into(), "S".into(), None, expires, "test");
        let renewal = |lifetime| Held::new(keys(Some(now + lifetime)).unwrap(), now).refresh_at;
        assert_eq!(renewal(3600), now + 3600 - AHEAD);
        assert_eq!(renewal(120), now + 60);
        assert_eq!(Held::new(keys(None).unwrap(), now).refresh_at, i64::MAX);
        assert!(keys(Some(now - 1)).is_err());
        assert!(Credentials::new("A\r\n".into(), "S".into(), None, None, "test").is_err());
    }

    fn due(command: &str, held: Credentials) -> Keys {
        Keys {
            source: Source::Process(command.into()),
            agent: agent(),
            held: Mutex::new(Held {
                keys: Arc::new(held),
                refresh_at: 0,
            }),
        }
    }

    #[test]
    fn renews_due_keys_and_keeps_working_ones_when_renewal_fails() {
        let now = now();
        let old = Credentials::new("OLD".into(), "S".into(), None, Some(now + 100), "test");
        let old = old.unwrap();
        let json = r#"{"Version": 1, "AccessKeyId": "NEW", "SecretAccessKey": "S", "Expiration": "2100-01-01T00:00:00Z"}"#;
        let renewing = due(&format!("echo '{json}'"), old.clone());
        assert_eq!(renewing.current().unwrap().access, "NEW");
        assert_eq!(renewing.current().unwrap().access, "NEW");

        let failing = due("exit 1", old.clone());
        assert_eq!(failing.current().unwrap().access, "OLD");
        assert!(failing.held.lock().unwrap().refresh_at > now);

        let ending = Credentials {
            expires: Some(now + RETRY_FETCH / 2),
            ..old
        };
        assert!(due("exit 1", ending).current().is_err());
    }
}
