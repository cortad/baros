use std::path::Path;
use std::process::Command;

#[test]
fn the_agents_example_merges_the_best_run() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("skipped: the example needs python3");
        return;
    }
    let bin = Path::new(env!("CARGO_BIN_EXE_baros")).parent().unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new("sh")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/agents/run.sh"
        ))
        .arg(dir.path())
        .env("PATH", path)
        .env("BAROS_AUTHOR_NAME", "Ana Diaz")
        .env("BAROS_AUTHOR_EMAIL", "ana@example.com")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}{stderr}");
    let ranked: Vec<&str> = stdout.lines().filter(|l| l.contains("loss")).collect();
    assert_eq!(ranked.len(), 4, "{stdout}");
    let best = ranked[0].split_whitespace().next().unwrap();
    assert!(stderr.contains("fast-forward to"), "{stderr}");
    assert!(
        stdout.contains(&format!("Outputs of run {best}")),
        "{stdout}"
    );
}
