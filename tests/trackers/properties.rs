//! Properties of what the tracker links read: `--wandb`, tracking URIs, the helper's replies and
//! the link lines of run records.

use proptest::prelude::*;

use baros::object::{Link, Tracker, check_tracker_name, check_url};
use baros::tracker::{Project, Reply, web_base};

fn tracker_name() -> impl Strategy<Value = String> {
    "[A-Za-z0-9][A-Za-z0-9_.-]{0,20}"
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn a_tracking_uri_never_gives_its_password_to_the_page_address(
        scheme in prop_oneof![Just("http"), Just("https"), Just("HTTPS")],
        user in "[a-z]{1,8}",
        password in "\\PC{1,16}",
        host in "[a-z0-9][a-z0-9.-]{0,15}(:[0-9]{1,5})?",
        path in "(/[A-Za-z0-9._~-]{1,8}){0,3}/?",
        tail in "(\\?[a-z=&]{0,8})?(#[a-z/]{0,8})?",
    ) {
        let uri = format!("{scheme}://{user}:{password}@{host}{path}{tail}");
        let base = web_base(&uri);
        // A `/`, `?` or `#` in the password ends the authority early, so the `@` after it is
        // in the path, and nothing is given; otherwise the host is found after the last `@`.
        if password.contains(['/', '?', '#']) {
            prop_assert_eq!(base, None, "{}", uri);
        } else {
            let expected = format!("{}://{host}{}", scheme.to_ascii_lowercase(), path.trim_end_matches('/'));
            prop_assert!(check_url(&expected).is_ok());
            prop_assert_eq!(base, Some(expected));
        }
    }

    #[test]
    fn any_text_gives_a_checked_page_address_or_none(uri in "\\PC{0,64}") {
        if let Some(base) = web_base(&uri) {
            prop_assert!(check_url(&base).is_ok() && !base.contains('@'), "{uri} gave {base}");
        }
    }

    #[test]
    fn a_wandb_project_is_two_url_segments(spec in "[A-Za-z0-9_./?#%@ -]{0,12}/[A-Za-z0-9_./?#%@ -]{0,12}") {
        if let Ok(Project { entity, project }) = Project::parse(&spec) {
            prop_assert_eq!(format!("{entity}/{project}"), spec);
            let url = format!("https://wandb.ai/{entity}/{project}/runs/x");
            prop_assert!(check_url(&url).is_ok());
            for name in [&entity, &project] {
                prop_assert!(!name.chars().all(|c| c == '.'));
                prop_assert!(!name.contains(['/', '?', '#', '%', '@', ' ']));
            }
        }
    }

    #[test]
    fn links_decode_to_what_was_encoded(
        mlflow in any::<bool>(),
        names in prop::collection::vec(tracker_name(), 3),
        base in prop::option::of("https?://[a-z0-9.-]{1,12}(:[0-9]{2,5})?(/[a-z]{1,6})?"),
    ) {
        let (tracker, id) = if mlflow {
            (Tracker::Mlflow, names[0].clone())
        } else {
            (Tracker::Wandb, names.join("/"))
        };
        let url = base.map(|b| format!("{b}/#/runs/{}", names[2]));
        let link = Link { tracker, id, url };
        prop_assert_eq!(Link::decode(&link.encode()).unwrap(), link);
    }

    #[test]
    fn a_link_line_decodes_only_as_written(line in "(wandb|mlflow|comet) \\PC{0,48}") {
        if let Ok(link) = Link::decode(&line) {
            prop_assert_eq!(link.encode(), line);
            prop_assert!(link.check().is_ok());
        }
    }

    #[test]
    fn a_started_reply_names_only_safe_runs(run in "\\PC{0,20}", experiment in "\\PC{0,8}") {
        let reply = serde_json::json!({
            "started": {"run": run, "experiment": experiment, "tracking_uri": "http://127.0.0.1"}
        });
        let parsed = Reply::parse(reply.to_string().as_bytes());
        let safe = check_tracker_name(&run).is_ok() && check_tracker_name(&experiment).is_ok();
        prop_assert_eq!(parsed.is_ok(), safe);
    }
}
