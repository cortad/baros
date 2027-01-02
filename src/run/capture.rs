//! Copying what a run's command prints to where baros prints and to the run's log, as it
//! arrives. A stream that is a terminal here reaches the command as a pseudo-terminal, so that
//! the command still sees a terminal: progress bars draw, colours stay on, and output is not
//! held back in a pipe's buffer.

use std::fs::File;
use std::io::{self, IsTerminal, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// How long copying goes on after the command ends, for output still arriving from processes
/// it left behind holding its streams. Past it, baros records what it has.
const DRAIN: Duration = Duration::from_secs(1);

#[derive(Clone, Copy)]
enum To {
    Stdout,
    Stderr,
}

/// The command's streams as set up before it starts.
pub struct Streams {
    /// The pseudo-terminal's side baros reads, and where what arrives on it goes.
    pty: Option<(File, To)>,
}

/// Points `command`'s standard output and error at a pseudo-terminal where they are terminals
/// here, and at pipes otherwise. The command has to be dropped once spawned, so that the only
/// copies of the pseudo-terminal's other side are the command's.
pub fn attach(command: &mut Command) -> Streams {
    let terminal = [io::stdout().is_terminal(), io::stderr().is_terminal()];
    let to = if terminal[0] { To::Stdout } else { To::Stderr };
    let like = if terminal[0] { 1 } else { 2 };
    let pty = terminal
        .contains(&true)
        .then(|| open_pty(like).ok())
        .flatten();
    let stdio = |is_terminal: bool| match (&pty, is_terminal) {
        (Some((_, command_side)), true) => command_side
            .try_clone()
            .map_or_else(|_| Stdio::piped(), Stdio::from),
        _ => Stdio::piped(),
    };
    command
        .stdout(stdio(terminal[0]))
        .stderr(stdio(terminal[1]));
    Streams {
        pty: pty.map(|(ours, _)| (ours, to)),
    }
}

/// The copying of a started command's output.
pub struct Copying {
    done: mpsc::Receiver<()>,
    copiers: usize,
    log_failed: Arc<AtomicBool>,
}

impl Streams {
    /// Starts copying everything `child` prints into `log` as well as on.
    pub fn copy(self, child: &mut Child, log: File) -> Copying {
        let log = Arc::new(Mutex::new(log));
        let log_failed = Arc::new(AtomicBool::new(false));
        let (sender, done) = mpsc::channel();
        let mut sources: Vec<(Box<dyn Read + Send>, To)> = Vec::new();
        if let Some((pty, to)) = self.pty {
            sources.push((Box::new(pty), to));
        }
        if let Some(out) = child.stdout.take() {
            sources.push((Box::new(out), To::Stdout));
        }
        if let Some(err) = child.stderr.take() {
            sources.push((Box::new(err), To::Stderr));
        }
        let copiers = sources.len();
        for (from, to) in sources {
            let (log, log_failed, sender) = (log.clone(), log_failed.clone(), sender.clone());
            thread::spawn(move || {
                pass_on(from, to, &log, &log_failed);
                let _ = sender.send(());
            });
        }
        Copying {
            done,
            copiers,
            log_failed,
        }
    }
}

impl Copying {
    /// Waits, once the command has ended, for the rest of its output, and says whether all of
    /// it reached the log.
    pub fn finish(self) -> bool {
        let deadline = Instant::now() + DRAIN;
        for _ in 0..self.copiers {
            let left = deadline.saturating_duration_since(Instant::now());
            if self.done.recv_timeout(left).is_err() {
                break;
            }
        }
        !self.log_failed.load(Ordering::Relaxed)
    }
}

/// Copies `from` until it ends. A reader of baros's output that went away, as `| head` does,
/// costs the log nothing, and a log that cannot be written costs the terminal nothing, so that
/// the command is never left blocked on a full pipe.
fn pass_on(mut from: Box<dyn Read + Send>, to: To, log: &Mutex<File>, log_failed: &AtomicBool) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            // A pseudo-terminal reports EIO once the last process holding its other side exits.
            Err(_) => return,
        };
        let bytes = &buf[..n];
        let _ = match to {
            To::Stdout => {
                let mut out = io::stdout().lock();
                out.write_all(bytes).and_then(|()| out.flush())
            }
            To::Stderr => io::stderr().lock().write_all(bytes),
        };
        if !log_failed.load(Ordering::Relaxed) {
            let written = log
                .lock()
                .is_ok_and(|mut file| file.write_all(bytes).is_ok());
            if !written {
                log_failed.store(true, Ordering::Relaxed);
            }
        }
    }
}

/// A pseudo-terminal the size of the terminal on `like`: the side baros reads, and the side the
/// command writes to. It passes output on byte for byte, leaving newline translation to the
/// terminal the bytes end up on.
fn open_pty(like: i32) -> io::Result<(File, OwnedFd)> {
    let last = io::Error::last_os_error;
    // SAFETY: each descriptor is checked before use and owned as soon as it exists, ptsname's
    // result is copied by open before another call could change it, and the structures passed
    // to tcgetattr, tcsetattr and ioctl are valid for their full size.
    unsafe {
        let ours = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
        if ours < 0 {
            return Err(last());
        }
        let ours = OwnedFd::from_raw_fd(ours);
        let fd = ours.as_raw_fd();
        if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0
            || libc::grantpt(fd) < 0
            || libc::unlockpt(fd) < 0
        {
            return Err(last());
        }
        let name = libc::ptsname(fd);
        if name.is_null() {
            return Err(last());
        }
        let theirs = libc::open(name, libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        if theirs < 0 {
            return Err(last());
        }
        let theirs = OwnedFd::from_raw_fd(theirs);
        let mut term: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(theirs.as_raw_fd(), &mut term) == 0 {
            term.c_oflag &= !libc::OPOST;
            libc::tcsetattr(theirs.as_raw_fd(), libc::TCSANOW, &term);
        }
        let mut size: libc::winsize = std::mem::zeroed();
        if libc::ioctl(like, libc::TIOCGWINSZ, &mut size) == 0 {
            libc::ioctl(theirs.as_raw_fd(), libc::TIOCSWINSZ, &size);
        }
        Ok((File::from(ours), theirs))
    }
}
