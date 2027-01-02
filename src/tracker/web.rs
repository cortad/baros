//! Where a tracker run's page is, from the address its client talks to.

use crate::object::check_url;

/// The web address of the server `uri` names: http or https only, without the user, password,
/// query or fragment a tracking URI can carry. None when it names no web server or cannot be
/// read with certainty, as when an `@` follows the host, so a password is never kept by mistake.
pub fn web_base(uri: &str) -> Option<String> {
    let (scheme, rest) = uri.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, after) = rest.split_at(end);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host_ok = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b));
    if !host_ok || after.contains('@') {
        return None;
    }
    let path = after[..after.find(['?', '#']).unwrap_or(after.len())].trim_end_matches('/');
    let base = format!("{scheme}://{host}{path}");
    check_url(&base).ok().map(|()| base)
}

/// The W&B app for the server `WANDB_BASE_URL` names: wandb.ai for W&B's own API server or
/// when it is unset, the server itself when it is self-hosted.
pub fn wandb_app(base_url: Option<&str>) -> Option<String> {
    match base_url.filter(|b| !b.is_empty()).map(web_base) {
        None => Some("https://wandb.ai".to_owned()),
        Some(Some(base)) if base == "https://api.wandb.ai" => Some("https://wandb.ai".to_owned()),
        Some(base) => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_address_keeps_no_credentials() {
        for (uri, base) in [
            ("http://127.0.0.1:5000", Some("http://127.0.0.1:5000")),
            (
                "HTTPS://mlflow.example.com/",
                Some("https://mlflow.example.com"),
            ),
            (
                "https://ana:hunter2@mlflow.example.com/team/?x=1#y",
                Some("https://mlflow.example.com/team"),
            ),
            (
                "https://ana:hun@ter2@mlflow.example.com",
                Some("https://mlflow.example.com"),
            ),
            ("https://ana:hun#ter2@mlflow.example.com", None),
            ("https://ana:hun/ter2@mlflow.example.com", None),
            ("databricks", None),
            ("file:///tmp/mlruns", None),
            ("sqlite:///mlflow.db", None),
            ("https://", None),
        ] {
            assert_eq!(web_base(uri).as_deref(), base, "{uri}");
        }
    }

    #[test]
    fn wandb_pages_are_on_the_app_server() {
        assert_eq!(wandb_app(None).unwrap(), "https://wandb.ai");
        assert_eq!(wandb_app(Some("")).unwrap(), "https://wandb.ai");
        assert_eq!(
            wandb_app(Some("https://api.wandb.ai")).unwrap(),
            "https://wandb.ai"
        );
        assert_eq!(
            wandb_app(Some("https://wandb.example.com/")).unwrap(),
            "https://wandb.example.com"
        );
        assert_eq!(wandb_app(Some("ftp://x")), None);
    }
}
