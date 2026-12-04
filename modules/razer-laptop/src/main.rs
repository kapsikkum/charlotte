//! Razer Blade module for Charlotte.
//!
//! Speaks module protocol v1: one JSON object per line on stdin, one response per
//! line on stdout, human logs on stderr only.

use std::io::{self, BufRead, Write};

use razer_laptop::module::Module;
use razer_laptop::protocol;

fn main() {
    let mut module = Module::new();
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                eprintln!("razer-laptop: cannot read stdin: {error}");
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }

        let request = match protocol::parse(&line) {
            Ok(request) => request,
            Err(error) => {
                emit(&mut stdout, &protocol::error_response(&error));
                continue;
            }
        };
        let shutdown = request.op == "shutdown";
        let response = module.handle(request);
        emit(&mut stdout, &response);
        if shutdown {
            break;
        }
    }
}

fn emit(stdout: &mut impl Write, response: &serde_json::Value) {
    // Only protocol objects go to stdout; a serialisation failure is reported on
    // stderr because a bad stdout line would desynchronise the host.
    match serde_json::to_string(response) {
        Ok(line) => {
            let _ = writeln!(stdout, "{line}");
            let _ = stdout.flush();
        }
        Err(error) => eprintln!("razer-laptop: cannot serialise response: {error}"),
    }
}
