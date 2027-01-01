use super::*;

mod arguments;
mod fuzz;
mod scripts;

fn line(command: &str) -> String {
    let argv: Vec<String> = command.split(' ').map(str::to_owned).collect();
    redact(&argv, Vec::new()).command.join(" ")
}
