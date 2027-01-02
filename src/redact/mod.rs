//! What a run record keeps of the command line and parameters. Records are copied to every
//! remote they are pushed to and never change, so credentials are masked before one is written:
//! values that names mark as credentials (`--flag value`, `--flag=value`, `NAME=value`,
//! `Name: value`, the same inside a flag's value or a `sh -c` command line), the user and
//! password of URLs, cookies given to `-b`, and values shaped like well-known access tokens. A
//! secret with neither a name nor a known shape, such as a bare password argument, is kept as
//! given. The command itself runs with its real arguments.

mod names;
mod shell;
#[cfg(test)]
mod tests;
mod values;

use names::{is_secret, redact_assignment, shown};
use shell::{is_one_value, secret_separator, shell_words, sweep, unclosed_quote};
use values::{
    is_attached_user, is_user_flag, mask_password, mask_token_shapes, redact_attached_user,
    redact_userinfo,
};

/// What a record keeps in place of a credential.
const MASK: &str = "***";

pub struct Redacted {
    pub command: Vec<String>,
    pub params: Vec<(String, String)>,
    /// What was masked, by name and never by value, for telling the user.
    pub masked: Vec<String>,
}

pub fn redact(command: &[String], params: Vec<(String, String)>) -> Redacted {
    let mut masked = Vec::new();
    let command = redact_command(command, &mut masked, false)
        .iter()
        .map(|arg| mask_token_shapes(arg, &mut masked))
        .collect();
    let params = params
        .into_iter()
        .map(|(key, value)| {
            let kept = redact_value(&key, &value, &mut masked);
            (key, mask_token_shapes(&kept, &mut masked))
        })
        .collect();
    dedup(&mut masked);
    Redacted {
        command,
        params,
        masked,
    }
}

impl Redacted {
    /// `message`, or a line the command printed, as the record keeps it. Such text is prose,
    /// where a word such as `token` names no credential, so only values shaped like access
    /// tokens are masked.
    pub fn message(&mut self, message: &str) -> String {
        let kept = mask_token_shapes(message, &mut self.masked);
        dedup(&mut self.masked);
        kept
    }

    /// An environment variable's value as the record keeps it: masked whole when its name marks
    /// a credential, as `HF_TOKEN` does, and otherwise with URL passwords and token shapes
    /// masked.
    pub fn variable(&mut self, name: &str, value: &str) -> String {
        let kept = if is_secret(name) {
            self.masked.push(name.to_owned());
            MASK.to_owned()
        } else {
            let kept = redact_userinfo(value, &mut self.masked);
            mask_token_shapes(&kept, &mut self.masked)
        };
        dedup(&mut self.masked);
        kept
    }
}

fn dedup(masked: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    masked.retain(|name| seen.insert(name.clone()));
}

fn redact_value(key: &str, value: &str, masked: &mut Vec<String>) -> String {
    if is_secret(key) {
        masked.push(format!("param {key}"));
        return MASK.to_owned();
    }
    let value = redact_userinfo(value, masked);
    redact_assignment(&value, masked).unwrap_or(value)
}

/// The command line as the record keeps it. The argument after a credential flag is masked
/// even when it starts with `-`, since tokens can; only a `--long` flag after it is kept. So is
/// the password given to a flag that takes `user:password`, as curl and wget spell them, and a
/// cookie given to `-b`. An argument that is itself a command line, as `sh -c` takes one, is
/// checked line by line and word by word. `shell` says the words come from such a line, where
/// `;`, `&` and `|` inside a word end a command; in arguments a program was given, they do not.
fn redact_command(argv: &[String], masked: &mut Vec<String>, shell: bool) -> Vec<String> {
    let mut walk = Walk::new(argv, shell);
    let mut out = Vec::with_capacity(argv.len());
    for arg in argv {
        let in_script = walk.step(arg);
        if let Some(flag) = walk.after.take()
            && let Some((notice, kept)) = after_flag(&flag, arg, walk.takes_ids())
        {
            masked.push(notice);
            out.push(kept);
            continue;
        }
        let arg = redact_userinfo(arg, masked);
        let is_line = arg.contains(char::is_whitespace) && !is_one_value(&arg, in_script);
        match is_line.then(|| redact_line(&arg, masked)).flatten() {
            Some(kept) => out.push(kept),
            None => out.push(redact_word(arg, &mut walk, masked)),
        }
    }
    out
}

/// Where a walk over a command line stands: the program its words belong to, and what the word
/// before asked of the next.
struct Walk<'a> {
    program: &'a str,
    shell: bool,
    starts_command: bool,
    /// The word is the value of a wrapper's option, such as the user of `sudo -u`.
    option_value: bool,
    script: bool,
    /// A flag whose value is the next word.
    after: Option<String>,
}

impl<'a> Walk<'a> {
    fn new(argv: &'a [String], shell: bool) -> Walk<'a> {
        Walk {
            program: argv.first().map(|p| program_in(p)).unwrap_or_default(),
            shell,
            starts_command: false,
            option_value: false,
            script: false,
            after: None,
        }
    }

    /// Moves on to `arg`: after an operator, a wrapper such as `sudo` or a keyword such as
    /// `then`, it names the program, unless it is the value of one of the wrapper's options.
    /// Returns whether `arg` is the script of a `-c` before it.
    fn step(&mut self, arg: &'a str) -> bool {
        let runs_through = matches!(
            self.program,
            "env"
                | "sudo"
                | "time"
                | "timeout"
                | "nice"
                | "nohup"
                | "exec"
                | "if"
                | "then"
                | "else"
                | "elif"
                | "while"
                | "until"
                | "do"
                | "!"
                | "{"
        );
        let operator_inside = self.shell
            && !arg.starts_with(['\'', '"'])
            && arg
                .trim_end_matches([';', '&', '|'])
                .contains([';', '&', '|']);
        let names_program = runs_through
            && !arg.starts_with('-')
            && !arg.contains('=')
            && !(self.program == "timeout" && is_duration(arg));
        let option_value = std::mem::take(&mut self.option_value);
        let after_operator = std::mem::take(&mut self.starts_command);
        if !option_value && (after_operator || operator_inside || names_program) {
            self.program = program_in(arg);
        }
        self.option_value = runs_through && takes_value(self.program, arg);
        self.starts_command =
            matches!(arg, "&&" | "||" | ";" | "|") || arg.ends_with([';', '&', '|']);
        std::mem::replace(&mut self.script, short_flags_end_with(arg, 'c'))
    }

    /// Whether the program takes `user:group` ids where curl takes `user:password`.
    fn takes_ids(&self) -> bool {
        matches!(self.program, "docker" | "podman" | "nerdctl")
    }
}

/// Whether the word after a wrapper's option is that option's value, which then is not the
/// program it runs. A group of short options is read as getopt reads it: the first that takes a
/// value takes the rest of the group, or the next word when it ends the group, so `-Hu` is
/// followed by a user and `-uroot` holds one.
fn takes_value(wrapper: &str, option: &str) -> bool {
    let group = option.strip_prefix('-').unwrap_or_default();
    if group.len() > 1 && group.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return group
            .char_indices()
            .find(|(_, letter)| option_takes_value(wrapper, &format!("-{letter}")))
            .is_some_and(|(i, _)| i == group.len() - 1);
    }
    option_takes_value(wrapper, option)
}

fn option_takes_value(wrapper: &str, option: &str) -> bool {
    matches!(
        (wrapper, option),
        (
            "sudo",
            "-u" | "-g"
                | "-C"
                | "-D"
                | "-h"
                | "-p"
                | "-r"
                | "-t"
                | "-T"
                | "-U"
                | "--user"
                | "--group"
                | "--close-from"
                | "--chdir"
                | "--host"
                | "--prompt"
                | "--role"
                | "--type"
                | "--command-timeout"
                | "--other-user"
        ) | ("nice", "-n" | "--adjustment")
            | (
                "env",
                "-u" | "-C" | "-S" | "--unset" | "--chdir" | "--split-string"
            )
            | ("time", "-f" | "-o" | "--format" | "--output")
            | ("exec", "-a")
            | ("timeout", "-s" | "-k" | "--signal" | "--kill-after")
    )
}

/// Whether a word is the duration `timeout` takes before the program it runs, such as `30`,
/// `1.5` or `10m`.
fn is_duration(word: &str) -> bool {
    let number = word.trim_end_matches(['s', 'm', 'h', 'd']);
    !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

/// An argument that is a command line, checked line by line and word by word; None when the
/// shell would read it as a single word after all.
fn redact_line(arg: &str, masked: &mut Vec<String>) -> Option<String> {
    if unclosed_quote(arg) && names_a_credential(arg) {
        masked.push("a command line whose quotes do not close".to_owned());
        return Some(MASK.to_owned());
    }
    let (lead, words) = shell_words(arg);
    if words.len() < 2 {
        return None;
    }
    let mut line = lead;
    for command in lines(&words) {
        let bare: Vec<String> = command.iter().map(|(word, _)| word.clone()).collect();
        for (kept, (_, gap)) in redact_command(&bare, masked, true).iter().zip(command) {
            line.push_str(kept);
            line.push_str(gap);
        }
    }
    Some(sweep(&line, masked))
}

/// One word as the record keeps it, noting in `walk` when it asks for the next to be masked.
fn redact_word(arg: String, walk: &mut Walk, masked: &mut Vec<String>) -> String {
    let takes_ids = walk.takes_ids();
    if let Some(kept) = redact_quoted(&arg, masked, &mut walk.after, takes_ids) {
        return kept;
    }
    if walk.program == "curl"
        && let Some(at) = attached_cookie(&arg)
    {
        masked.push("-b".to_owned());
        return format!("{}{MASK}", &arg[..at]);
    }
    if let Some((at, name)) = secret_separator(&arg)
        && arg[at + 1..]
            .trim_matches(['\'', '"', ',', '}', ')'])
            .is_empty()
    {
        walk.after = Some(shown(&name));
        return arg;
    }
    if let Some(kept) =
        redact_attached_user(&arg, takes_ids, masked).or_else(|| redact_assignment(&arg, masked))
    {
        return kept;
    }
    walk.after = asks_for_value(&arg);
    arg
}

/// curl's short options that take a value.
const CURL_VALUES: &str = "AbcCdDeEFHKmoPQrtTuUwxXyYz";

/// Where a cookie given to curl's `-b` starts in a group of short options that carries it
/// attached, as in `-bsid=abc` or `-sbsid=abc`. The group is read as getopt reads it: the first
/// option that takes a value takes the rest, so `-dbatch=5` is data.
fn attached_cookie(arg: &str) -> Option<usize> {
    let group = arg
        .strip_prefix('-')
        .filter(|rest| !rest.starts_with('-'))?;
    let (at, option) = group
        .char_indices()
        .find(|(_, option)| CURL_VALUES.contains(*option))?;
    (option == 'b' && group[at + 1..].contains('=')).then_some(at + 2)
}

/// The flag whose value is the next word, when `arg` takes a credential: a credential flag, a
/// user flag, `-b` at the end of short flags, or a credential flag given as the value of another,
/// as in `--extra-args=--hf-token`.
fn asks_for_value(arg: &str) -> Option<String> {
    let flag = arg.starts_with('-') && !arg.contains('=');
    if flag && (is_secret(arg) || is_user_flag(arg)) {
        return Some(arg.to_owned());
    }
    if short_flags_end_with(arg, 'b') {
        return Some("-b".to_owned());
    }
    arg.rsplit_once('=')
        .map(|(_, value)| value)
        .filter(|value| arg.starts_with('-') && value.starts_with('-') && is_secret(value))
        .map(str::to_owned)
}

/// Whether anything in a line could name a credential, quotes ignored. A line whose quotes do
/// not close pairs them differently than it looks, and sh refuses to run it, so such a line is
/// kept whole as a mask when this holds.
fn names_a_credential(line: &str) -> bool {
    let mut found = Vec::new();
    sweep(line, &mut found);
    !found.is_empty()
        || line.split_whitespace().any(|word| {
            let word = word.trim_matches(['\'', '"']);
            is_user_flag(word.split('=').next().unwrap_or(word)) || is_attached_user(word)
        })
}

/// What the argument after a credential flag becomes, with what to tell the user, or None to
/// keep it: a `--long` flag is never a value, and `-b` takes a cookie only as `name=value`,
/// since it also names a file of them.
fn after_flag(flag: &str, arg: &str, takes_ids: bool) -> Option<(String, String)> {
    if is_user_flag(flag) {
        return mask_password(arg, takes_ids).map(|kept| (format!("{flag} password"), kept));
    }
    let value = if flag == "-b" {
        arg.contains('=')
    } else {
        !arg.starts_with("--")
    };
    value.then(|| (flag.to_owned(), MASK.to_owned()))
}

/// Whether `arg` is short flags that end with `flag`, such as `-c`, `-lc` or `-sb`.
fn short_flags_end_with(arg: &str, flag: char) -> bool {
    arg.len() >= 2
        && arg.starts_with('-')
        && arg.ends_with(flag)
        && arg[1..].bytes().all(|b| b.is_ascii_alphabetic())
}

/// A script's words split where a line ends, since a new command starts there; a line that
/// ends with a backslash continues on the next.
fn lines(words: &[(String, String)]) -> Vec<&[(String, String)]> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, (_, gap)) in words.iter().enumerate() {
        if gap.replace("\\\n", "").contains('\n') {
            out.push(&words[start..=i]);
            start = i + 1;
        }
    }
    if start < words.len() {
        out.push(&words[start..]);
    }
    out
}

/// The program a word names: its base name, after any operator the word holds, as in
/// `x&&curl` or `(curl`.
fn program_in(word: &str) -> &str {
    base_name(word.rsplit([';', '&', '|', '(']).next().unwrap_or(word))
}

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A word that is a quoted value, whole or after `name=`, checked inside its quotes: a flag
/// alone in quotes masks the word after it, a quoted command line is checked word by word, and
/// one holding escaped quotes is kept as `"***"` when anything in it is a credential, since its
/// bytes could not be rebuilt exactly. None when the word is not quoted.
fn redact_quoted(
    arg: &str,
    masked: &mut Vec<String>,
    after: &mut Option<String>,
    takes_ids: bool,
) -> Option<String> {
    let quoted = |s: &str| {
        ['"', '\'']
            .into_iter()
            .find(|&q| s.len() >= 2 && s.starts_with(q) && s.ends_with(q))
    };
    let (prefix, value) = match quoted(arg) {
        Some(_) => ("", arg),
        None => {
            let (name, value) = arg.split_once('=')?;
            quoted(value)?;
            (&arg[..name.len() + 1], value)
        }
    };
    let quote = quoted(value)?;
    let inner = &value[1..value.len() - 1];
    let name = prefix.trim_end_matches('=');
    if is_secret(name) {
        masked.push(shown(name));
        return Some(format!("{prefix}{quote}{MASK}{quote}"));
    }
    if is_user_flag(name)
        && let Some(kept) = mask_password(value, takes_ids)
    {
        masked.push(format!("{name} password"));
        return Some(format!("{prefix}{kept}"));
    }
    let flag = prefix.is_empty() && inner.starts_with('-') && !inner.contains(char::is_whitespace);
    if flag && (is_secret(inner) || is_user_flag(inner)) {
        *after = Some(inner.to_owned());
        return Some(arg.to_owned());
    }
    if quote == '"' && inner.contains("\\\"") {
        let before = masked.len();
        redact_command(&[inner.replace("\\\"", "\"")], masked, false);
        return Some(if masked.len() > before {
            format!("{prefix}\"{MASK}\"")
        } else {
            arg.to_owned()
        });
    }
    let kept = redact_command(&[inner.to_owned()], masked, false).join(" ");
    Some(format!("{prefix}{quote}{kept}{quote}"))
}
