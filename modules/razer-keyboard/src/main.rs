//! Razer keyboard module for Charlotte (module protocol v1 over stdio).
//! Only protocol objects go to stdout; logs go to stderr.

use std::io::{self, BufRead, Write};

use razer_keyboard::module::Module;

fn main() {
    let mut module = Module::hardware();
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let (response, shutdown) = module.handle_line(&line);
        match serde_json::to_string(&response) {
            Ok(text) => {
                let _ = writeln!(stdout, "{text}");
                let _ = stdout.flush();
            }
            Err(error) => eprintln!("razer-keyboard: cannot serialise response: {error}"),
        }
        if shutdown {
            break;
        }
    }
}
