//! Command lines inside an argument, as `sh -c` takes them.

use super::*;

#[test]
fn shell_command_lines_are_checked_word_by_word() {
    let shell = |line: &str| {
        let argv: Vec<String> = ["sh", "-c", line].map(str::to_owned).to_vec();
        redact(&argv, Vec::new()).command[2].clone()
    };
    let cases = [
        (
            "HF_TOKEN=abc python train.py --api-key sk-1 --lr 3e-4",
            "HF_TOKEN=*** python train.py --api-key *** --lr 3e-4",
        ),
        (
            r#"curl -H "Authorization: Bearer hf_abc" https://huggingface.co/api/whoami-v2"#,
            r#"curl -H "Authorization:***" https://huggingface.co/api/whoami-v2"#,
        ),
        (
            "python train.py --hf-token hf_abc --run-name 'exp: baseline'",
            "python train.py --hf-token *** --run-name 'exp: baseline'",
        ),
        (
            "python train.py --api-key  sk-1",
            "python train.py --api-key  ***",
        ),
        (
            "python train.py --auth-header 'Bearer hf_abc'",
            "python train.py --auth-header ***",
        ),
        (
            "python train.py --api-key=sk-1 --note 'a: b'",
            "python train.py --api-key=*** --note 'a: b'",
        ),
        (
            "python generate.py --prompt \"what's new\"",
            "python generate.py --prompt \"what's new\"",
        ),
        (
            "python train.py --note='a b'",
            "python train.py --note='a b'",
        ),
        (
            r#"curl -H "Authorization:Bearer hf_abc" url"#,
            r#"curl -H "Authorization:***" url"#,
        ),
        ("app \"--api-key\" sk-1", "app \"--api-key\" ***"),
    ];
    for (given, kept) in cases {
        assert_eq!(shell(given), kept, "{given}");
    }
}

#[test]
fn escapes_and_unclosed_quotes_do_not_hide_flags() {
    let shell = |line: &str| {
        let argv: Vec<String> = vec!["bash".into(), "-c".into(), line.into()];
        redact(&argv, Vec::new()).command[2].clone()
    };
    assert_eq!(
        shell("python gen.py --prompt 'what'\\''s new' --hf-token hf_abc"),
        "python gen.py --prompt 'what'\\''s new' --hf-token ***"
    );
    assert_eq!(shell("--note it's --hf-token hf_abc"), "***");
    assert_eq!(
        shell("echo \"a \\\" b\" --api-key sk-1"),
        "echo \"a \\\" b\" --api-key ***"
    );
    assert_eq!(
        shell("python train.py --extra-args \"--note it's --auth-header \\\"Bearer sk-1\\\"\""),
        "python train.py --extra-args \"***\""
    );
    let argv: Vec<String> = [
        "python",
        "train.py",
        "--extra-args",
        "--note it's --auth-header \"Bearer sk-1\"",
    ]
    .map(str::to_owned)
    .to_vec();
    assert_eq!(redact(&argv, Vec::new()).command[3], "***");
    assert_eq!(
        shell("--note it's -H \"Authorization: Bearer sk-1\""),
        "***"
    );
    assert_eq!(
        shell("python gen.py --prompt \"it's\" --lr 1"),
        "python gen.py --prompt \"it's\" --lr 1"
    );
    assert_eq!(
        shell("python train.py --extra-args=\"--hf-token hf_abc\" out/"),
        "python train.py --extra-args=\"--hf-token ***\" out/"
    );
    assert_eq!(
        shell("python train.py --extra-args='--hf-token hf_abc'"),
        "python train.py --extra-args='--hf-token ***'"
    );
    assert_eq!(
        shell("python train.py --extra-args=\"--note it's --auth-header \\\"Bearer sk-1\\\"\""),
        "python train.py --extra-args=\"***\""
    );
    assert_eq!(
        shell("cd data && curl -b \"sid=abc\" url"),
        "cd data && curl -b *** url"
    );
    assert_eq!(shell("curl -bsid=abc url"), "curl -b*** url");
    let notice = redact(
        &[
            "sh".into(),
            "-c".into(),
            "app --extra-args=\"--hf-token hf_abc\" out/".into(),
        ],
        Vec::new(),
    )
    .masked;
    assert_eq!(notice, ["--hf-token"]);
    let argv: Vec<String> = ["sh", "-c", "app --prompt=monkey out.txt"]
        .map(str::to_owned)
        .to_vec();
    let kept = redact(&argv, Vec::new());
    assert_eq!(
        (kept.command[2].as_str(), kept.masked.len()),
        ("app --prompt=monkey out.txt", 0)
    );
    let cases = [
        (
            "python train.py --hf-token hf_abc --run-name=\"baseline\"",
            "python train.py --hf-token *** --run-name=\"baseline\"",
        ),
        (
            "curl -u ana:pw https://host --data q=\"v\"",
            "curl -u ana:*** https://host --data q=\"v\"",
        ),
        (
            "\"./prep.sh\" && curl --hf-token tok \"url\"",
            "\"./prep.sh\" && curl --hf-token *** \"url\"",
        ),
        (
            "cd x && app --extra-args=\"--hf-token hf_abc\"",
            "cd x && app --extra-args=\"--hf-token ***\"",
        ),
        (
            "app --extra-args=--hf-token hf_abc out/",
            "app --extra-args=--hf-token *** out/",
        ),
        (
            "sudo docker run -u 1000:1000 img",
            "sudo docker run -u 1000:1000 img",
        ),
        (
            "env X=1 docker run -u 1000:1000 img",
            "env X=1 docker run -u 1000:1000 img",
        ),
        ("cd data; curl -b sid=abc url", "cd data; curl -b *** url"),
    ];
    for (line, kept) in cases {
        let argv: Vec<String> = ["sh", "-c", line].map(str::to_owned).to_vec();
        let redacted = redact(&argv, Vec::new());
        assert_eq!(redacted.command[2], kept, "{line}");
        let notice = redacted.masked.join(" ");
        assert!(
            !["hf_abc", "tok ", "pw", "sid=abc"]
                .iter()
                .any(|v| notice.contains(v)),
            "{line}: {notice}"
        );
    }
    let curl: Vec<String> = ["curl", "-b", "sessionid=abc", "url"]
        .map(str::to_owned)
        .to_vec();
    assert_eq!(redact(&curl, Vec::new()).command[2], "***");
    let cookie: Vec<String> = vec!["curl".into(), "-H".into(), "Cookie: sessionid=abc".into()];
    assert_eq!(redact(&cookie, Vec::new()).command[2], "Cookie:***");
}

#[test]
fn command_lines_without_credentials_are_kept_byte_for_byte() {
    for script in [
        "import os\nfor f in os.listdir():\n    print(f)",
        "set -e\ncd data  &&  python prep.py\n\tpython train.py --lr 3e-4\n",
        "  python train.py --note \"a  b\"",
    ] {
        let argv: Vec<String> = vec!["sh".into(), "-c".into(), script.into()];
        assert_eq!(redact(&argv, Vec::new()).command[2], script);
    }
    let argv: Vec<String> = vec![
        "sh".into(),
        "-c".into(),
        "python train.py\n  --hf-token hf_abc\n".into(),
    ];
    assert_eq!(
        redact(&argv, Vec::new()).command[2],
        "python train.py\n  --hf-token ***\n"
    );
}

#[test]
fn the_notice_names_the_credential_alone() {
    for (script, name) in [
        ("curl -d '{\"user\":\"ana\",\"token\": \"t\"}' url", "token"),
        (
            "app --opts '{\"user\":\"ana\",\"password\": \"pw\"}'",
            "password",
        ),
    ] {
        let argv: Vec<String> = ["sh", "-c", script].map(str::to_owned).to_vec();
        let kept = redact(&argv, Vec::new());
        assert_eq!(kept.masked, [name], "{script}");
        assert!(!kept.command[2].contains("\"t\"") && !kept.command[2].contains("pw"));
    }
}

#[test]
fn cookies_and_programs_in_every_spelling() {
    for script in [
        "cd x&&curl -b sid=abc url",
        "(curl -b sid=abc url)",
        "if true; then curl -b sid=abc url; fi",
        "nice -n 10 curl -b sid=abc url",
        "sudo -u ana curl -b sid=abc url",
        "curl -sb sid=abc url",
        "cd data\ncurl -b sid=abc url",
        "cd x&&curl -bsid=abc url",
        "sudo -u ana curl -bsid=abc url",
        "nice -n 10 curl -bsid=abc url",
        "curl -sbsid=abc url",
        "sudo --user ana curl -bsid=abc url",
        "nice --adjustment 10 curl -bsid=abc url",
        "timeout 30 curl -bsid=abc url",
        "timeout -s KILL 1.5m curl -bsid=abc url",
        "curl -4bsid=abc url",
        "curl -0bsid=abc url",
        "sudo -Hu ana curl -bsid=abc url",
        "sudo -iu ana curl -bsid=abc url",
        "sudo -uroot curl -bsid=abc url",
        "sudo -uhadoop curl -bsid=abc url",
        "nice -n10 curl -bsid=abc url",
    ] {
        let argv: Vec<String> = ["sh", "-c", script].map(str::to_owned).to_vec();
        let kept = redact(&argv, Vec::new()).command[2].clone();
        assert!(
            !kept.contains("sid=abc") && kept.contains("url"),
            "{script}: {kept}"
        );
    }
    let argv: Vec<String> = ["curl", "https://h/?a=1&b=2", "-bsid=abc"]
        .map(str::to_owned)
        .to_vec();
    assert_eq!(redact(&argv, Vec::new()).command[2], "-b***");
    let argv: Vec<String> = ["sh", "-c", "curl --user='ana:pw' url"]
        .map(str::to_owned)
        .to_vec();
    assert_eq!(
        redact(&argv, Vec::new()).command[2],
        "curl --user='ana:***' url"
    );
    let argv: Vec<String> = ["sh", "-c", "curl --user 'ana:pw' url"]
        .map(str::to_owned)
        .to_vec();
    assert_eq!(
        redact(&argv, Vec::new()).command[2],
        "curl --user 'ana:***' url"
    );
    for kept in [
        "curl -dbatch=5 url",
        "curl -obuild=1.log url",
        "sudo -u ana docker run -u 1000:1000 img",
        "python train.py -b 32",
        "git checkout -b feature",
        "cd d\ndocker run -u 1000:1000 img",
        "app -bind=0.0.0.0",
    ] {
        let argv: Vec<String> = ["sh", "-c", kept].map(str::to_owned).to_vec();
        assert_eq!(redact(&argv, Vec::new()).command[2], kept);
    }
}

#[test]
fn a_continued_line_keeps_its_flag_and_value_together() {
    let script = "python train.py --hf-token \\\n    hf_abc --lr 1";
    let argv: Vec<String> = ["sh", "-c", script].map(str::to_owned).to_vec();
    assert_eq!(
        redact(&argv, Vec::new()).command[2],
        "python train.py --hf-token \\\n    *** --lr 1"
    );
}
