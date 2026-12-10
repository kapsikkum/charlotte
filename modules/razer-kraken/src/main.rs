//! Razer Kraken module for Charlotte: module protocol v1 on stdio.
use std::io::{self, BufRead, Write};

use razer_kraken::Module;

fn main() {
    let mut module = Module::new();
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let request: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v @ serde_json::Value::Object(_)) => v,
            _ => {
                let _ = writeln!(
                    stdout,
                    r#"{{"error":{{"code":"protocol","message":"request must be a JSON object"}}}}"#
                );
                let _ = stdout.flush();
                continue;
            }
        };
        let shutdown = request["op"] == "shutdown";
        let response = module.handle(&request);
        let _ = writeln!(stdout, "{response}");
        let _ = stdout.flush();
        if shutdown {
            break;
        }
    }
}
