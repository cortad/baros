use super::*;

const OID: &str = "4bf5122f344554c53bde2ebb8cd2b7e3d1600ad631c385a5d7cce23c7785459a";

fn asked(size: u64) -> Vec<(String, u64)> {
    vec![(OID.to_owned(), size)]
}

#[test]
fn encodes_base64_as_rfc_4648_does() {
    for (plain, encoded) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(base64(plain.as_bytes()), encoded);
    }
    assert_eq!(base64(&[0xfb, 0xff]), "+/8=");
}

#[test]
fn reads_upload_modes_in_the_order_asked() {
    let body = br#"{"files":[{"path":"b.bin","uploadMode":"lfs","shouldIgnore":false},
        {"path":"a.json","uploadMode":"regular"},{"path":"c","uploadMode":"lfs","shouldIgnore":true}]}"#;
    let modes = upload_modes(body, &["a.json", "b.bin", "c"]).unwrap();
    assert_eq!(modes, [Mode::Regular, Mode::Lfs, Mode::Ignored]);
    let b = r#"{"path":"b.bin","uploadMode":"lfs"}"#;
    for bad in [
        format!(r#"{{"files":[{b}]}}"#),
        format!(r#"{{"files":[{b},{{"path":"a.json","uploadMode":"xet"}}]}}"#),
        format!(r#"{{"files":[{b},{{"path":"x","uploadMode":"regular"}}]}}"#),
        format!(r#"{{"files":[{b},{b},{{"path":"a.json","uploadMode":"regular"}}]}}"#),
        "not json".to_owned(),
    ] {
        assert!(
            upload_modes(bad.as_bytes(), &["a.json", "b.bin"]).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn reads_whole_and_present_uploads() {
    let body = format!(
        r#"{{"objects":[{{"oid":"{OID}","size":5,"actions":{{
            "upload":{{"href":"https://s3.example.com/up?X-Sig=1","header":{{"x-amz-acl":"private"}}}},
            "verify":{{"href":"https://huggingface.co/a/b.git/info/lfs/objects/verify"}}}}}}]}}"#
    );
    let actions = batch(body.as_bytes(), &asked(5)).unwrap();
    assert_eq!(
        actions[0].upload,
        Upload::Whole(Link {
            href: "https://s3.example.com/up?X-Sig=1".into(),
            header: vec![("x-amz-acl".into(), "private".into())],
        })
    );
    assert!(actions[0].verify.is_some());
    let present = format!(r#"{{"objects":[{{"oid":"{OID}","size":5}}]}}"#);
    assert_eq!(
        batch(present.as_bytes(), &asked(5)).unwrap()[0].upload,
        Upload::Present
    );
}

#[test]
fn reads_multipart_uploads() {
    let body = format!(
        r#"{{"objects":[{{"oid":"{OID}","size":25,"actions":{{"upload":{{
            "href":"https://huggingface.co/complete","header":{{"chunk_size":"10",
            "00002":"https://s3.example.com/2","00001":"https://s3.example.com/1","00003":"https://s3.example.com/3"}}}}}}}}]}}"#
    );
    let Upload::Parts {
        chunk,
        parts,
        complete,
    } = batch(body.as_bytes(), &asked(25)).unwrap()[0]
        .upload
        .clone()
    else {
        panic!("not a multipart upload");
    };
    assert_eq!(chunk, 10);
    assert_eq!(
        parts,
        [
            "https://s3.example.com/1",
            "https://s3.example.com/2",
            "https://s3.example.com/3"
        ]
    );
    assert_eq!(complete, "https://huggingface.co/complete");
    for header in [
        r#""chunk_size":10,"00001":"https://s3.example.com/1""#,
        r#""chunk_size":0,"00001":"https://s3.example.com/1""#,
        r#""chunk_size":1,"00001":"https://s3.example.com/1""#,
        r#""chunk_size":"10","00001":"https://s3.example.com/1","00002":"https://s3.example.com/2","00004":"https://s3.example.com/4""#,
        r#""chunk_size":"10","1":"https://a/1","01":"https://a/1","3":"https://a/3""#,
        r#""chunk_size":"10","+1":"https://a/1","2":"https://a/2","3":"https://a/3""#,
        r#""chunk_size":"10","1":"http://s3.example.com/1","2":"https://a/2","3":"https://a/3""#,
    ] {
        let body = format!(
            r#"{{"objects":[{{"oid":"{OID}","size":25,"actions":{{"upload":{{"href":"https://h/c","header":{{{header}}}}}}}}}]}}"#
        );
        assert!(batch(body.as_bytes(), &asked(25)).is_err(), "{header}");
    }
}

#[test]
fn refuses_answers_that_do_not_match_the_request() {
    let other = "0".repeat(64);
    for body in [
        format!(r#"{{"objects":[{{"oid":"{other}","size":5}}]}}"#),
        format!(r#"{{"objects":[{{"oid":"{OID}","size":6}}]}}"#),
        r#"{"objects":[]}"#.to_owned(),
        format!(r#"{{"objects":[{{"oid":"{OID}","size":5}},{{"oid":"{OID}","size":5}}]}}"#),
        format!(
            r#"{{"objects":[{{"oid":"{OID}","size":5,"error":{{"code":422,"message":"no"}}}}]}}"#
        ),
        format!(
            r#"{{"objects":[{{"oid":"{OID}","size":5,"actions":{{"upload":{{"href":"http://example.com/up"}}}}}}]}}"#
        ),
        format!(
            r#"{{"objects":[{{"oid":"{OID}","size":5,"actions":{{"upload":{{"href":"https://a/up","header":{{"host":"b"}}}}}}}}]}}"#
        ),
        format!(
            r#"{{"objects":[{{"oid":"{OID}","size":5,"actions":{{"upload":{{"href":"https://a/up","header":{{"x":"a\r\nb"}}}}}}}}]}}"#
        ),
    ] {
        assert!(batch(body.as_bytes(), &asked(5)).is_err(), "{body}");
    }
}

#[test]
fn sends_in_the_clear_only_to_this_machine() {
    for good in [
        "https://huggingface.co/api",
        "https://s3.example.com:8443/x?y=1",
        "http://127.0.0.1:8080/x",
        "http://localhost/x",
        "http://[::1]:9/x",
    ] {
        assert!(usable(good), "{good}");
    }
    for bad in [
        "http://example.com/x",
        "http://127.0.0.1.example.com/x",
        "http://127.0.0.1@example.com/x",
        "https://user@example.com/x",
        "http://[::1]x/y",
        "http://127.0.0.1:80:1/x",
        "ftp://example.com/x",
        "https:///x",
        "https://example.com/a b",
        "https://example.com/\u{e9}",
    ] {
        assert!(!usable(bad), "{bad}");
    }
}

#[test]
fn reads_commit_answers_and_errors() {
    let oid = "a".repeat(40);
    assert_eq!(
        commit_oid(format!(r#"{{"commitOid":"{oid}"}}"#).as_bytes()),
        Some(oid)
    );
    assert_eq!(commit_oid(br#"{"commitOid":"../x"}"#), None);
    assert_eq!(
        error_text(b"{\"error\":\"Repository not found\\u001b[2J\"}"),
        "Repository not found\u{fffd}[2J"
    );
    assert_eq!(error_text(b"<html>"), "");
    assert_eq!(
        error_text(format!(r#"{{"error":"{}"}}"#, "x".repeat(1000)).as_bytes()).len(),
        MAX_ERROR_TEXT
    );
}
