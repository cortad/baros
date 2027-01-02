//! Stopping a run's command when the baros process recording it is killed.

use std::io::Write;
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};

/// Waits on a pipe from baros and, when the pipe closes without a line, baros is gone: it sends
/// the command SIGTERM, then SIGKILL if it is still there ten seconds later. It is `sh` rather
/// than a fork of baros so that `pkill baros` leaves it to do its work.
const WATCH: &str = r#"trap '' INT TERM HUP
read -r ended && exit
kill -TERM "$1" 2>/dev/null || exit
i=0
while [ "$i" -lt 10 ] && kill -0 "$1" 2>/dev/null; do sleep 1; i=$((i + 1)); done
kill -KILL "$1" 2>/dev/null
"#;

/// A watcher that stops the command if this process dies without saying the command ended, and
/// stops it the same way if the guard is dropped without [`Guard::ended`]. The command keeps
/// this process's process group, so Ctrl-C and job control reach it from the terminal as
/// before; only the command itself is stopped, since the group can hold the shell pipeline
/// baros was started from.
pub struct Guard {
    watcher: Option<(Child, ChildStdin)>,
}

impl Guard {
    /// Starts watching `child`. A watcher that cannot start costs the run nothing but this
    /// protection, so it is let go with a warning.
    pub fn watch(child: u32) -> Guard {
        let watcher = Command::new("/bin/sh")
            .args(["-c", WATCH, "baros-watch", &child.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .ok()
            .and_then(|mut w| w.stdin.take().map(|stdin| (w, stdin)));
        if watcher.is_none() {
            eprintln!("warning: if baros is killed, the command may keep running");
        }
        Guard { watcher }
    }

    /// Tells the watcher the command ended, so that it exits without signalling anything.
    pub fn ended(mut self) {
        if let Some((mut watcher, mut stdin)) = self.watcher.take() {
            let _ = stdin.write_all(b"\n");
            drop(stdin);
            let _ = watcher.wait();
        }
    }
}
