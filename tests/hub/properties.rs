//! Properties of what `baros export` reads from the user and from the Hub, for any input.

use proptest::collection::{btree_map, vec};
use proptest::prelude::*;
use serde_json::{Value, json};

use baros::hub::target::RepoId;
use baros::hub::wire::{MAX_PARTS, Upload, base64, batch, usable};

const OID: &str = "4bf5122f344554c53bde2ebb8cd2b7e3d1600ad631c385a5d7cce23c7785459a";

fn href() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("https://s3.example.com/up?X-Amz-Signature=1".to_owned()),
        Just("http://127.0.0.1:9/up".to_owned()),
        Just("http://example.com/up".to_owned()),
        Just("http://127.0.0.1.example.com/up".to_owned()),
        Just("https://user@example.com/up".to_owned()),
        Just("http://[::1]x/up".to_owned()),
        "\\PC{0,24}",
    ]
}

/// An answer for one object shaped like the Hub's, with every field free to be wrong.
fn answer(size: u64) -> impl Strategy<Value = Value> {
    let oid = prop_oneof![Just(OID.to_owned()), "[0-9a-f]{64}", "\\PC{0,8}"];
    let sizes = prop_oneof![Just(size), any::<u64>()];
    let chunk = prop_oneof![
        Just(Value::Null),
        (0u64..40).prop_map(Value::from),
        "[0-9]{1,3}".prop_map(Value::from)
    ];
    let header = btree_map("0{0,4}[0-9]{1,2}|[a-z-]{1,10}", href(), 0..6);
    (
        oid,
        sizes,
        href(),
        chunk,
        header,
        proptest::option::of(href()),
    )
        .prop_map(|(oid, size, upload, chunk, header, verify)| {
            let mut header: serde_json::Map<String, Value> = header
                .into_iter()
                .map(|(k, v)| (k, Value::from(v)))
                .collect();
            if !chunk.is_null() {
                header.insert("chunk_size".to_owned(), chunk);
            }
            let mut actions = json!({"upload": {"href": upload, "header": header}});
            if let Some(verify) = verify {
                actions["verify"] = json!({ "href": verify });
            }
            json!({"objects": [{"oid": oid, "size": size, "actions": actions}]})
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn a_repository_id_that_parses_is_safe_in_a_url_path(
        id in prop_oneof!["\\PC{0,24}", "[a-zA-Z0-9._/@%?#-]{0,24}"],
    ) {
        if let Ok(parsed) = RepoId::parse(&format!("hf://{id}")) {
            for part in [&parsed.namespace, &parsed.name] {
                prop_assert!(!part.is_empty() && !part.contains(".."), "{}", part);
                prop_assert!(part.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)));
            }
            prop_assert_eq!(RepoId::parse(&format!("hf://{parsed}")).unwrap(), parsed);
        }
    }

    #[test]
    fn every_id_the_hub_would_make_parses(
        namespace in "[a-zA-Z0-9]([a-zA-Z0-9_]{0,20}[a-zA-Z0-9])?",
        name in "[a-zA-Z0-9]([a-zA-Z0-9._-]{0,40}[a-zA-Z0-9])?"
            .prop_filter("no doubled separators", |n| !n.contains("--") && !n.contains("..")),
    ) {
        let parsed = RepoId::parse(&format!("hf://{namespace}/{name}")).unwrap();
        prop_assert_eq!((parsed.namespace, parsed.name), (namespace, name));
    }

    #[test]
    fn base64_is_four_letters_for_every_three_bytes(head in vec(any::<u8>(), 0..30), tail in vec(any::<u8>(), 0..30)) {
        let head = &head[..head.len() / 3 * 3];
        let joined = [head, &tail].concat();
        prop_assert_eq!(base64(&joined), base64(head) + &base64(&tail));
        prop_assert_eq!(base64(&tail).len(), tail.len().div_ceil(3) * 4);
    }

    #[test]
    fn an_answer_baros_accepts_sends_only_where_it_should(
        (size, body) in (1u64..200).prop_flat_map(|size| (Just(size), answer(size))),
    ) {
        let Ok(actions) = batch(body.to_string().as_bytes(), &[(OID.to_owned(), size)]) else {
            return Ok(());
        };
        prop_assert_eq!(actions.len(), 1);
        if let Some(verify) = &actions[0].verify {
            prop_assert!(usable(&verify.href));
        }
        match &actions[0].upload {
            Upload::Present => {}
            Upload::Whole(link) => prop_assert!(usable(&link.href)),
            Upload::Parts { chunk, parts, complete } => {
                prop_assert!(usable(complete));
                prop_assert_eq!(parts.len() as u64, size.div_ceil(*chunk));
                prop_assert!(parts.len() as u64 <= MAX_PARTS);
                prop_assert!(parts.iter().all(|p| usable(p)));
            }
        }
    }

    #[test]
    fn only_https_or_this_machine_is_usable(
        url in prop_oneof!["\\PC{0,40}", "(https?|ftp)://[a-z0-9.@:\\[\\]-]{0,20}(/[a-z]{0,5})?"],
    ) {
        if usable(&url) {
            prop_assert!(url.starts_with("https://") || url.starts_with("http://"));
            let authority = url.split('/').nth(2).unwrap();
            prop_assert!(!authority.contains('@'));
            if url.starts_with("http://") {
                let host = authority.trim_start_matches('[');
                prop_assert!(["localhost", "127.0.0.1", "::1"].iter().any(|h| host.starts_with(h)), "{}", url);
            }
        }
    }
}
