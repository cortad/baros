use std::process::ExitCode;

use clap::Parser;

use baros::cli::Cli;

fn main() -> ExitCode {
    // SAFETY: called before any thread starts. Output piped to `head` then ends baros quietly,
    // as it does any other Unix tool; sockets are unaffected, since std opens them with
    // MSG_NOSIGNAL or SO_NOSIGPIPE.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let cli = Cli::parse();
    match baros::commands::dispatch(cli.dir, cli.command) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            for cause in error.chain().skip(1) {
                eprintln!("  caused by: {cause}");
            }
            ExitCode::FAILURE
        }
    }
}
