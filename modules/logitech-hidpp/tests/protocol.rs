#[test]
fn handshake_and_shutdown_need_no_hardware() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};

    let mut child = Command::new(env!("CARGO_BIN_EXE_logitech-hidpp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn module");

    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let mut lines = BufReader::new(stdout).lines();

    writeln!(
        stdin,
        "{{\"v\":1,\"op\":\"hello\",\"core\":\"0.1.0\",\"abi\":1}}"
    )
    .expect("write hello");
    stdin.flush().expect("flush hello");

    let line = lines.next().expect("hello line").expect("hello read");
    let hello: serde_json::Value = serde_json::from_str(&line).expect("hello json");
    assert_eq!(hello["ok"], true);
    assert_eq!(hello["requires"]["abi"], 1);

    writeln!(stdin, "{{\"op\":\"shutdown\"}}").expect("write shutdown");
    stdin.flush().expect("flush shutdown");

    let line = lines.next().expect("shutdown line").expect("shutdown read");
    let shutdown: serde_json::Value = serde_json::from_str(&line).expect("shutdown json");
    assert_eq!(shutdown["ok"], true);

    drop(stdin);
    let status = child.wait().expect("wait for module");
    assert!(status.success());
}

#[test]
fn malformed_input_gets_a_protocol_error() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};

    let mut child = Command::new(env!("CARGO_BIN_EXE_logitech-hidpp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn module");

    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let mut lines = BufReader::new(stdout).lines();

    writeln!(stdin, "not json").expect("write garbage");
    stdin.flush().expect("flush garbage");

    let line = lines.next().expect("error line").expect("error read");
    let error: serde_json::Value = serde_json::from_str(&line).expect("error json");
    assert_eq!(error["error"]["code"], "protocol");

    writeln!(stdin, "{{\"op\":\"shutdown\"}}").expect("write shutdown");
    stdin.flush().expect("flush shutdown");
    let _ = lines.next();
    drop(stdin);
    let _ = child.wait();
}
