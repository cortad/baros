mod common;

use std::fs;
use std::path::Path;

use common::*;

fn newest_run(dir: &Path) -> String {
    ok(dir, &["runs"])
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned()
}

fn token(letter: &str) -> String {
    format!("hf_{}", letter.repeat(34))
}

/// Makes a run with `token` pasted into config.yaml and scores.txt kept as its output.
fn run_with_token(ana: &Path, token: &str) -> String {
    let config = format!("hub_token: {token}\n");
    fs::write(ana.join("config.yaml"), config).unwrap();
    let score = "printf 'acc=%s\\n' 0.91 > scores.txt";
    ok(ana, &["run", "-o", "scores.txt", "--", "sh", "-c", score]);
    newest_run(ana)
}

fn stayed(run: &str, paths: &str) -> String {
    format!("run {run} ran on uncommitted edits to {paths} that stayed on ")
}

#[test]
fn only_the_runs_named_send_their_edits() {
    let (_dir, ana, bo, shared) = remote_pair();
    let shared = Path::new(&shared);
    let first = run_with_token(&ana, &token("a"));
    let second = run_with_token(&ana, &token("b"));
    let pushed = said(&ana, &["push"]);
    for run in [&first, &second] {
        let kept = format!(
            "kept run {run}'s uncommitted edits to config.yaml on this machine; `baros push origin --with-edits {run}` sends them"
        );
        assert!(pushed.contains(&kept), "{pushed}");
    }
    assert_eq!(objects_holding(shared, token("a").as_bytes()), 0);
    assert!(objects_holding(shared, b"acc=0.91") > 0);

    ok(&bo, &["fetch"]);
    let err = fails(&bo, &["checkout", &first]);
    let who = format!("Ana Diaz can send them with `baros push --with-edits {first}`");
    assert!(err.contains(&stayed(&first, "config.yaml")), "{err}");
    assert!(err.contains(&who) && !err.contains("remote add"), "{err}");
    let compared = ok(&bo, &["compare", "main", &first, &second]);
    assert!(
        compared.contains("config.yaml") && compared.contains("changed"),
        "{compared}"
    );

    let err = fails(&ana, &["push", "--with-edits", "nosuchrun"]);
    assert!(err.contains("no run named nosuchrun"), "{err}");
    let pushed = said(&ana, &["push", "--with-edits", &first]);
    let sent = format!("sent run {first}'s uncommitted edits to config.yaml");
    assert!(pushed.contains(&sent), "{pushed}");
    assert!(objects_holding(shared, token("a").as_bytes()) > 0);
    assert_eq!(objects_holding(shared, token("b").as_bytes()), 0);
    ok(&bo, &["checkout", &first]);
    assert_eq!(
        fs::read_to_string(bo.join("config.yaml")).unwrap(),
        format!("hub_token: {}\n", token("a"))
    );
}

#[test]
fn a_tag_or_branch_at_a_runs_outputs_stops_the_push() {
    let (dir, ana, _bo, shared) = remote_pair();
    let shared = Path::new(&shared);
    let run = run_with_token(&ana, &token("a"));
    let refusal = format!(
        "reaches the outputs of run {run}, which hold its uncommitted edits to config.yaml"
    );

    ok(&ana, &["tag", "best", &run]);
    let err = fails(&ana, &["push"]);
    assert!(err.contains(&format!("tag best {refusal}")), "{err}");
    let remedy = format!("`baros push origin --with-edits {run}`");
    let untag = "or delete tag best with `baros tag -d best`";
    assert!(err.contains(&remedy) && err.contains(untag), "{err}");

    let err = fails(&ana, &["runs", "--delete", &run]);
    assert!(err.contains(&format!("tag best {refusal}")), "{err}");
    let untag = "First delete tag best with `baros tag -d best`";
    assert!(
        err.contains(untag) && !err.contains("--with-edits"),
        "{err}"
    );
    assert!(ok(&ana, &["runs"]).contains(&run));
    assert_eq!(objects_holding(shared, token("a").as_bytes()), 0);
    ok(&ana, &["tag", "-d", "best"]);

    ok(&ana, &["checkout", "--force", &run]);
    ok(&ana, &["switch", "-c", "keep"]);
    let err = fails(&ana, &["push", "origin", "keep"]);
    assert!(err.contains(&format!("branch keep {refusal}")), "{err}");
    let remedy = format!("`baros push origin keep --with-edits {run}`");
    assert!(err.contains(&remedy), "{err}");
    assert!(err.contains("or push another branch"), "{err}");
    assert_eq!(objects_holding(shared, token("a").as_bytes()), 0);

    ok(&ana, &["push", "origin", "keep", "--with-edits", &run]);
    assert!(objects_holding(shared, token("a").as_bytes()) > 0);
    let err = fails(&ana, &["runs", "--delete", &run]);
    assert!(err.contains(&format!("branch keep {refusal}")), "{err}");
    let unbranch = "First delete branch keep with `baros branch -d keep`";
    assert!(err.contains(unbranch), "{err}");

    let mirror = dir.path().join("mirror").display().to_string();
    ok(&ana, &["remote", "add", "mirror", &mirror]);
    let pushed = said(&ana, &["push", "mirror", "main"]);
    let kept = format!("`baros push mirror main --with-edits {run}` sends them");
    assert!(pushed.contains(&kept), "{pushed}");
    let err = fails(&ana, &["push", "mirror", "keep"]);
    let remedy = format!("`baros push mirror keep --with-edits {run}`");
    assert!(err.contains(&remedy), "{err}");
    let mirror = Path::new(&mirror);
    assert_eq!(objects_holding(mirror, token("a").as_bytes()), 0);
}

#[test]
fn one_refusal_names_every_run_a_push_would_send() {
    let (_dir, ana, _bo, shared) = remote_pair();
    let shared = Path::new(&shared);
    let first = run_with_token(&ana, &token("a"));
    ok(&ana, &["tag", "best", &first]);
    let second = run_with_token(&ana, &token("b"));
    ok(&ana, &["tag", "next", &second]);
    let mut runs = [first.as_str(), second.as_str()];
    runs.sort_unstable();
    let both = format!(
        "`baros push origin --with-edits {} --with-edits {}`",
        runs[0], runs[1]
    );

    let err = fails(&ana, &["push"]);
    for (tag, run) in [("best", &first), ("next", &second)] {
        let refusal = format!("tag {tag} reaches the outputs of run {run}");
        assert!(err.contains(&refusal), "{err}");
    }
    assert!(err.contains(&both), "{err}");

    let err = fails(&ana, &["push", "origin", "--with-edits", &first]);
    assert!(!err.contains(&format!("run {first}, which")), "{err}");
    assert!(err.contains(&both), "{err}");
    assert_eq!(objects_holding(shared, token("a").as_bytes()), 0);

    let hint: Vec<&str> = both.trim_matches('`').split(' ').skip(1).collect();
    ok(&ana, &hint);
    assert!(objects_holding(shared, token("a").as_bytes()) > 0);
    assert!(objects_holding(shared, token("b").as_bytes()) > 0);
}

#[test]
fn a_detached_head_at_a_runs_outputs_keeps_the_run() {
    let (dir, ana, _bo, _shared) = remote_pair();
    let run = run_with_token(&ana, &token("a"));
    let refusal = format!("reaches the outputs of run {run}");

    ok(&ana, &["checkout", "--force", &run]);
    let err = fails(&ana, &["runs", "--delete", &run]);
    assert!(err.contains(&refusal) && err.contains("HEAD in "), "{err}");
    assert!(err.contains("First check out a branch in "), "{err}");
    assert!(ok(&ana, &["runs"]).contains(&run));

    ok(&ana, &["switch", "main"]);
    let look = dir.path().join("look").display().to_string();
    ok(&ana, &["worktree", "add", &look, &run]);
    let err = fails(&ana, &["runs", "--delete", &run]);
    assert!(err.contains(&refusal), "{err}");
    let only_look = format!("look {refusal}");
    assert!(
        err.starts_with("error: HEAD in ") && err.contains(&only_look),
        "{err}"
    );
    assert!(ok(&ana, &["runs"]).contains(&run));
}

#[test]
fn a_run_started_from_another_runs_outputs_stops_the_push() {
    let (_dir, ana, _bo, shared) = remote_pair();
    let first = run_with_token(&ana, &token("a"));
    ok(&ana, &["checkout", "--force", &first]);
    ok(&ana, &["run", "--", "true"]);
    let second = newest_run(&ana);

    let err = fails(&ana, &["push", "origin", "main"]);
    let refusal = format!("run {second}'s version reaches the outputs of run {first}");
    let instead = format!("or delete run {second} with `baros runs --delete {second}`");
    assert!(err.contains(&refusal) && err.contains(&instead), "{err}");
    let shared = Path::new(&shared);
    assert_eq!(objects_holding(shared, token("a").as_bytes()), 0);
}

#[test]
fn a_teammate_passes_on_a_fetched_run_without_its_edits() {
    let (dir, ana, bo, shared) = remote_pair();
    let run = run_with_token(&ana, &token("a"));
    ok(&ana, &["push"]);
    ok(&bo, &["fetch"]);

    ok(&bo, &["tag", "best", &run]);
    let pushed = said(&bo, &["push"]);
    assert!(!pushed.contains("--with-edits"), "{pushed}");
    let shared = Path::new(&shared);
    assert_eq!(objects_holding(shared, token("a").as_bytes()), 0);

    let other = dir.path().join("other").display().to_string();
    ok(&bo, &["remote", "add", "other", &other]);
    let pushed = said(&bo, &["push", "other"]);
    assert!(
        pushed.contains(&stayed(&run, "config.yaml")) && !pushed.contains("kept run"),
        "{pushed}"
    );
    let other = Path::new(&other);
    assert_eq!(objects_holding(other, token("a").as_bytes()), 0);

    ok(&ana, &["push", "--with-edits", &run]);
    let err = fails(&bo, &["runs", "--delete", &run]);
    let refusal = format!("tag best reaches the outputs of run {run}");
    assert!(err.contains(&refusal), "{err}");
    assert!(ok(&bo, &["runs"]).contains(&run));
}

#[test]
fn an_edited_checkpoint_stays_here_until_its_run_is_named() {
    let (_dir, ana, bo, _shared) = remote_pair();
    let mut weights = fs::read(ana.join("weights.bin")).unwrap();
    let edit = 3 << 20..(3 << 20) + 4096;
    weights[edit].copy_from_slice(&noise(4096, 5));
    fs::write(ana.join("weights.bin"), &weights).unwrap();
    let score = "printf 'acc=%s\\n' 0.93 > scores.txt";
    ok(&ana, &["run", "-o", "scores.txt", "--", "sh", "-c", score]);
    let run = newest_run(&ana);
    ok(&ana, &["push"]);

    ok(&bo, &["fetch"]);
    let compared = ok(&bo, &["compare", "main", &run]);
    assert!(compared.contains("6.0 MiB, edits kept on "), "{compared}");
    ok(&bo, &["branch", "at-run", &run]);
    let why = stayed(&run, "weights.bin");
    let diff = ["diff", "main", run.as_str()];
    let checkout = ["checkout", run.as_str()];
    let switch = ["switch", "at-run"];
    let merge = ["merge", run.as_str()];
    for args in [&diff[..], &checkout[..], &switch[..], &merge[..]] {
        let err = fails(&bo, args);
        assert!(
            err.contains(&why) && !err.contains("fetch"),
            "{args:?}: {err}"
        );
    }

    ok(&ana, &["push", "--with-edits", &run]);
    ok(&bo, &["checkout", &run]);
    assert_eq!(fs::read(bo.join("weights.bin")).unwrap(), weights);
}

#[test]
fn a_push_refused_for_pull_sends_nothing() {
    let (_dir, ana, bo, shared) = remote_pair();
    let shared = Path::new(&shared);
    fs::write(bo.join("notes.txt"), "warmup 500\n").unwrap();
    ok(&bo, &["add", "notes.txt"]);
    ok(&bo, &["commit", "-m", "Notes"]);
    ok(&bo, &["push"]);
    let run = run_with_token(&ana, &token("a"));
    let before = stored(shared);

    let err = fails(&ana, &["push", "--with-edits", &run]);
    assert!(err.contains("run `baros pull` first"), "{err}");
    assert_eq!(objects_holding(shared, token("a").as_bytes()), 0);
    assert_eq!(stored(shared), before);

    fs::write(ana.join("config.yaml"), "lr: 1e-3\n").unwrap();
    fs::remove_file(ana.join("scores.txt")).unwrap();
    ok(&ana, &["pull"]);
    let pushed = said(&ana, &["push"]);
    let kept = format!("kept run {run}'s uncommitted edits to config.yaml on this machine");
    assert!(pushed.contains(&kept), "{pushed}");
    ok(&bo, &["fetch"]);
    let err = fails(&bo, &["checkout", &run]);
    assert!(err.contains(&stayed(&run, "config.yaml")), "{err}");
}

#[test]
fn a_push_that_fails_after_sending_deletes_what_it_sent() {
    let (_dir, ana, bo, shared) = remote_pair();
    let shared = Path::new(&shared);
    let run = run_with_token(&ana, &token("a"));
    let before = stored(shared);
    let lock = shared.join("lock");
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();

    fails(&ana, &["push", "--with-edits", &run]);
    assert_eq!(objects_holding(shared, token("a").as_bytes()), 0);
    assert_eq!(stored(shared), before);

    fs::remove_dir(&lock).unwrap();
    ok(&ana, &["push", "--with-edits", &run]);
    ok(&bo, &["fetch"]);
    ok(&bo, &["checkout", &run]);
    assert_eq!(
        fs::read_to_string(bo.join("config.yaml")).unwrap(),
        format!("hub_token: {}\n", token("a"))
    );
}

#[test]
fn a_remote_that_does_not_answer_is_not_taken_for_kept_edits() {
    let (dir, ana, bo, shared) = remote_pair();
    let run = run_with_token(&ana, &token("a"));
    ok(&ana, &["push", "--with-edits", &run]);
    ok(&bo, &["fetch"]);
    fs::rename(&shared, dir.path().join("moved")).unwrap();
    let err = fails(&bo, &["checkout", &run]);
    assert!(
        err.contains("did not answer") && !err.contains("stayed on"),
        "{err}"
    );
}
