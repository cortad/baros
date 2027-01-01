//! Every shape of credential behind every kind of preceding text, and arguments made at random.

use crate::redact::redact;

#[test]
fn any_argument_terminates() {
    let alphabet: Vec<char> = "a k e y t o n - = : ' \" \\ \t/@?&".chars().collect();
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    // Miri runs a few thousand times slower; a sample of the rounds still goes through every path.
    let rounds = if cfg!(miri) { 50 } else { 5000 };
    for _ in 0..rounds {
        let mut arg = String::new();
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        for i in 0..(state % 48) {
            arg.push(alphabet[((state >> (i % 60)) as usize + i as usize) % alphabet.len()]);
        }
        redact(
            &["sh".into(), "-c".into(), arg.clone()],
            vec![("p".into(), arg)],
        );
    }
}

#[test]
fn no_credential_shape_leaks_into_the_record_or_the_notice() {
    let t = "hfSECRETXYZ";
    let shapes = [
        format!("--hf-token {t}"),
        format!("--hf-token={t}"),
        format!("--hf-token=\"{t}\""),
        format!("--hf-token='{t}'"),
        format!("--api-key {t}"),
        format!("--password={t}"),
        format!("HF_TOKEN={t}"),
        format!("HF_TOKEN=\"{t}\""),
        format!("PGPASSWORD={t}"),
        format!("-H \"Authorization: Bearer {t}\""),
        format!("-H Authorization:{t}"),
        format!("-H 'X-Api-Key: {t}'"),
        format!("-H \"Cookie: sid={t}\""),
        format!("--header=\"Authorization: Bearer {t}\""),
        format!("--extra-args=\"--hf-token {t}\""),
        format!("--extra-args='--hf-token {t}'"),
        format!("--env=HF_TOKEN={t}"),
        format!("-u ana:{t}"),
        format!("-uana:{t}"),
        format!("--user=ana:{t}"),
        format!("--proxy-user ana:{t}"),
        format!("https://ana:{t}@host/x"),
        format!("'https://host/x?token={t}&b=1'"),
        format!("--storage-options '{{\"anon\": false, \"key\": \"{t}\"}}'"),
        format!("--json='{{\"api_key\":\"{t}\"}}'"),
        format!("--password='correct {t}'"),
        format!("--password=\"correct {t}\""),
        format!("\"PASSPHRASE=correct {t}\""),
        format!("'--password=my {t}'"),
        format!("-e \"DB_PASSWORD=my {t}\""),
        format!("-H 'Authorization: Basic x {t}'"),
        format!("--opts '{{\"user\":\"ana\",\"password\": \"x {t}\"}}'"),
        format!("-b sid={t}"),
        format!("--hf-token \\\n  {t}"),
        format!("--user='ana:{t}'"),
        format!("'--user=ana:x {t}'"),
        format!("'-uana:x {t}'"),
    ];
    let prefixes = [
        "",
        "--note it's ",
        "--prompt \"what's new\" ",
        "--tag 'a b' ",
        "cd d && ",
        "A=1 ",
        "a\t",
        "x\n  ",
        "--lr 1 ",
        "$(date) ",
    ];
    // Under Miri each shape is tried with one prefix, the empty one, instead of all ten.
    let prefixes = if cfg!(miri) {
        &prefixes[..1]
    } else {
        &prefixes[..]
    };
    let mut leaks = Vec::new();
    for shape in &shapes {
        for &prefix in prefixes {
            let line = format!("curl {prefix}{shape} --lr 3e-4");
            let mut forms = vec![
                vec!["sh".to_owned(), "-c".to_owned(), line.clone()],
                vec![
                    "bash".to_owned(),
                    "-c".to_owned(),
                    format!("echo go; {line} | tee log"),
                ],
            ];
            if !line.contains(['\'', '"', '\t', '\n', '$']) {
                forms.push(line.split(' ').map(str::to_owned).collect());
            }
            for argv in forms {
                let kept = redact(&argv, Vec::new());
                if format!("{} {}", kept.command.join(" "), kept.masked.join(" ")).contains(t) {
                    leaks.push(format!("{argv:?}"));
                }
            }
        }
    }
    assert!(
        leaks.is_empty(),
        "{} leaks:\n{}",
        leaks.len(),
        leaks.join("\n")
    );
}
