//! Single arguments and parameters: names, flags, URLs and token shapes.

use super::*;

#[test]
fn credentials_stay_out_of_run_records() {
    let cases = [
        (
            "python train.py --hf-token hf_abc --lr 3e-4",
            "python train.py --hf-token *** --lr 3e-4",
        ),
        (
            "python train.py --api-key=sk-1 --epochs 2",
            "python train.py --api-key=*** --epochs 2",
        ),
        (
            "env HF_TOKEN=hf_abc python train.py",
            "env HF_TOKEN=*** python train.py",
        ),
        (
            "load --db postgres://ana:pw@db.internal:5432/runs",
            "load --db postgres://***@db.internal:5432/runs",
        ),
        ("curl --hf-token -Xq7 x", "curl --hf-token *** x"),
        ("curl -H Authorization:Bearer", "curl -H Authorization:***"),
        (
            "wget --header=Authorization:Bearer",
            "wget --header=Authorization:***",
        ),
        ("run --env=HF_TOKEN=abc", "run --env=HF_TOKEN=***"),
        ("run --header=X-Api-Key:abc", "run --header=X-Api-Key:***"),
        ("run --use_auth_token --lr 1", "run --use_auth_token --lr 1"),
        (
            "env HF_TOKEN_2=hf_abc python train.py",
            "env HF_TOKEN_2=*** python train.py",
        ),
        (
            "run OPENAI_API_KEY_PROD=sk-x API_KEY2=sk-y",
            "run OPENAI_API_KEY_PROD=*** API_KEY2=***",
        ),
        (
            "run --auth-header Bearer --token-value x --password-plain y",
            "run --auth-header *** --token-value *** --password-plain ***",
        ),
        ("curl -u ana:pw https://x", "curl -u ana:*** https://x"),
        (
            "curl --user=ana:pw https://x",
            "curl --user=ana:*** https://x",
        ),
        ("python -u train.py", "python -u train.py"),
        (
            "get https://acct.blob.core.windows.net/c/f?sv=1&sig=abc",
            "get https://acct.blob.core.windows.net/c/f?sv=1&sig=***",
        ),
        (
            "run AWS_SECRET_ACCESS_KEY=x PGPASSWORD=y",
            "run AWS_SECRET_ACCESS_KEY=*** PGPASSWORD=***",
        ),
        (
            "run --apikey a --oauth b PRIVATEKEY=c --signing-key d",
            "run --apikey *** --oauth *** PRIVATEKEY=*** --signing-key ***",
        ),
    ];
    for (given, kept) in cases {
        assert_eq!(line(given), kept, "{given}");
    }
}

#[test]
fn a_header_without_a_space_is_masked_to_its_end() {
    for header in [
        "Authorization:Bearer hf_abc",
        "Authorization:\tBearer hf_abc",
    ] {
        let argv: Vec<String> = vec!["curl".into(), "-H".into(), header.into(), "url".into()];
        assert_eq!(redact(&argv, Vec::new()).command[2], "Authorization:***");
    }
    let argv: Vec<String> = vec!["wget".into(), "--header=Authorization:Bearer hf_abc".into()];
    assert_eq!(
        redact(&argv, Vec::new()).command[1],
        "--header=Authorization:***"
    );
}

#[test]
fn user_and_password_flags() {
    let cases = [
        ("curl -uana:pw x", "curl -uana:*** x"),
        ("curl -U ana:pw x", "curl -U ana:*** x"),
        ("curl --proxy-user ana:pw x", "curl --proxy-user ana:*** x"),
        ("wget --http-user=ana:pw x", "wget --http-user=ana:*** x"),
        ("sort -u file", "sort -u file"),
        (
            "docker run -u 1000:1000 image",
            "docker run -u 1000:1000 image",
        ),
        ("curl -u 1000:4821 x", "curl -u 1000:*** x"),
        (
            "pip install -U git+https://github.com/org/repo",
            "pip install -U git+https://github.com/org/repo",
        ),
        ("curl -u ana://Xk2q x", "curl -u ana:*** x"),
    ];
    for (given, kept) in cases {
        assert_eq!(line(given), kept, "{given}");
    }
}

#[test]
fn hyperparameters_are_kept() {
    let cases = [
        "python gen.py --max-new-tokens 256 --temperature 0.7",
        "python train.py --no-token-cache --lr 1",
        "docker run -v /data/tokenizers:/tokenizers image",
        "python train.py model.tokenizer=gpt2 trainer.max_tokens=4096 --author ana",
        "python eval.py --model s3://bucket/ckpt --num_key_value_heads 8 --pad_token_id 0",
        "python train.py --monkey 3 --hotkey f5 turkey=1 --whiskey 2",
    ];
    for given in cases {
        assert_eq!(line(given), given);
    }
    let params = vec![
        ("max_tokens".into(), "512".into()),
        ("tokenizer".into(), "gpt2".into()),
    ];
    assert_eq!(redact(&[], params.clone()).params, params);
}

#[test]
fn parameters_and_the_notice() {
    let params = vec![
        ("api_key".into(), "sk-1".into()),
        ("db".into(), "postgres://ana:pw@db/runs".into()),
        ("header".into(), "Authorization: Bearer x".into()),
    ];
    let argv: Vec<String> = ["train", "--hf-token", "hf_abc"]
        .map(str::to_owned)
        .to_vec();
    let redacted = redact(&argv, params);
    let values: Vec<&str> = redacted.params.iter().map(|(_, v)| v.as_str()).collect();
    assert_eq!(
        values,
        ["***", "postgres://***@db/runs", "Authorization:***"]
    );
    assert_eq!(
        redacted.masked,
        [
            "--hf-token",
            "param api_key",
            "a URL's user and password",
            "Authorization"
        ]
    );

    let argv: Vec<String> = ["train", "--use_auth_token", "--lr", "1"]
        .map(str::to_owned)
        .to_vec();
    assert!(redact(&argv, Vec::new()).masked.is_empty());
    let url = "https://api.example.com/v1?project=abc123&token=XYZ";
    let argv: Vec<String> = ["fetch", "--url", url].map(str::to_owned).to_vec();
    let redacted = redact(&argv, Vec::new());
    assert_eq!(
        redacted.command[2],
        "https://api.example.com/v1?project=abc123&token=***"
    );
    assert_eq!(redacted.masked, ["token"]);
    let argv: Vec<String> = ["serve", "--extra", r#"{"api_key":"sk-1"}"#]
        .map(str::to_owned)
        .to_vec();
    assert_eq!(redact(&argv, Vec::new()).masked, ["api_key"]);
    for (json, kept) in [
        (
            r#"{"name":"my run","api_key":"sk-1"}"#,
            r#"{"name":"my run","api_key":***"#,
        ),
        (
            r#"{"anon": false, "key": "AKIA", "secret": "s"}"#,
            r#"{"anon": false, "key":***"#,
        ),
    ] {
        let argv: Vec<String> = ["app", "--storage-options", json]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(redact(&argv, Vec::new()).command[2], kept, "{json}");
    }
}

#[test]
fn a_credential_value_with_spaces_is_masked_to_its_end() {
    let forms: [&[&str]; 16] = [
        &["curl", "--user=John Smith:horsebattery", "url"],
        &["curl", "-uJohn Smith:horsebattery", "url"],
        &["curl", "--proxy-user=CORP\\John Smith:horsebattery", "url"],
        &[
            "app",
            "--extra-args",
            "--db-user=ana --db-password horsebattery",
        ],
        &["app", "--extra-args=--user=ana --token horsebattery"],
        &["app", "--opts=--user=ana:correct horse battery"],
        &["app", "--password=correct horse battery"],
        &["curl", "--user=ana:correct horse battery", "url"],
        &["curl", "-uana:correct horse battery", "url"],
        &["sh", "-c", "curl --user='ana:correct horse battery' url"],
        &[
            "env",
            "PASSPHRASE=correct horse battery",
            "python",
            "train.py",
        ],
        &[
            "docker",
            "run",
            "-e",
            "DB_PASSWORD=correct horse battery",
            "img",
        ],
        &["sh", "-c", "app '--password=correct horse battery'"],
        &[
            "sh",
            "-c",
            "env 'PASSPHRASE=correct horse battery' python train.py",
        ],
        &[
            "sh",
            "-c",
            "docker run -e \"DB_PASSWORD=correct horse battery\" img",
        ],
        &[
            "sh",
            "-c",
            "app --password=\"correct horse battery\" --lr 1",
        ],
    ];
    for form in forms {
        let argv: Vec<String> = form.iter().map(|a| (*a).to_owned()).collect();
        let kept = redact(&argv, Vec::new());
        let all = format!("{} {}", kept.command.join(" "), kept.masked.join(" "));
        assert!(
            !all.contains("horse") && !all.contains("battery"),
            "{form:?}: {all}"
        );
    }
    let argv: Vec<String> = ["app", "--password=correct horse battery", "--lr", "1"]
        .map(str::to_owned)
        .to_vec();
    assert_eq!(
        redact(&argv, Vec::new()).command,
        ["app", "--password=***", "--lr", "1"]
    );
    let script: Vec<String> = ["sh", "-c", "HF_TOKEN=abc python train.py --api-key sk-1"]
        .map(str::to_owned)
        .to_vec();
    assert_eq!(
        redact(&script, Vec::new()).command[2],
        "HF_TOKEN=*** python train.py --api-key ***"
    );
}

#[test]
fn url_passwords_with_unescaped_characters() {
    for (url, kept) in [
        ("postgres://ana:Xk/9q@db/x", "postgres://***@db/x"),
        ("postgres://ana:Xk#9q@db/x", "postgres://***@db/x"),
        (
            "https://x-access-token@github.com/o/r",
            "https://***@github.com/o/r",
        ),
        (
            "http://host:8080/p/@scope/pkg",
            "http://host:8080/p/@scope/pkg",
        ),
        ("s3://bucket/runs/a@b/ckpt", "s3://bucket/runs/a@b/ckpt"),
    ] {
        let argv: Vec<String> = ["load", url].map(str::to_owned).to_vec();
        assert_eq!(redact(&argv, Vec::new()).command[1], kept, "{url}");
    }
}

#[test]
fn short_credential_words_and_token_shapes() {
    let cases = [
        (
            "run DB_PASS=x MYSQL_PWD=y GITHUB_PAT=z",
            "run DB_PASS=*** MYSQL_PWD=*** GITHUB_PAT=***",
        ),
        ("app --pass hunter2 --lr 1", "app --pass *** --lr 1"),
        (
            "eval --pass-at-k 1 --num-passes 2 --bypass x",
            "eval --pass-at-k 1 --num-passes 2 --bypass x",
        ),
        ("login hf_abcdefghijklmnopqrstuvwxyzABCDEFGH", "login ***"),
        (
            "push https://x/y?key=1 ghp_0123456789abcdefghijklmnopqrstuvwxyz",
            "push https://x/y?key=*** ***",
        ),
        ("aws AKIAIOSFODNN7EXAMPLE", "aws ***"),
        (
            "call sk-proj-abcdefghijklmnopqrstuvwxyz0123456789",
            "call ***",
        ),
        (
            "train --model sk-resnet --tokenizer hf_tiny",
            "train --model sk-resnet --tokenizer hf_tiny",
        ),
    ];
    for (given, kept) in cases {
        assert_eq!(line(given), kept, "{given}");
    }
    let params = vec![(
        "note".to_owned(),
        "hf_abcdefghijklmnopqrstuvwxyzABCDEFGH".to_owned(),
    )];
    let redacted = redact(&[], params);
    assert_eq!(redacted.params[0].1, "***");
    assert_eq!(redacted.masked, ["a value shaped like an access token"]);
}
