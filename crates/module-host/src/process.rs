//! One module child process speaking line-delimited JSON over stdio.

use std::collections::BTreeMap;
use std::env;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use charlotte_device_core::{
    Applied, Change, DeviceInfo, ErrorObject, Event, Extra, ModuleManifest, Snapshot, Value,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value as JsonValue, json};

use crate::discover::DiscoveredModule;
use crate::error::HostError;
use crate::{CORE_VERSION, PROTOCOL_ABI, PROTOCOL_VERSION};

/// `hello` must answer within this window.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// Default limit for every other request.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// Extra grace on top of a module's requested long-poll timeout.
const EVENT_GRACE: Duration = Duration::from_secs(2);
/// Largest single stdout line accepted from a module.
const MAX_LINE_BYTES: usize = 1024 * 1024;

/// What a spawned module said during the handshake.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HelloInfo {
    pub name: String,
    pub version: String,
    pub os: Vec<String>,
    pub arch: Vec<String>,
    pub abi: u32,
}

/// Result of one `events` long-poll.
#[derive(Clone, Debug, PartialEq)]
pub enum PollOutcome {
    Events(Vec<Event>),
    Timeout,
}

/// The v1 [`ModuleHandle`] implementation.
pub struct ProcessModule {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Incoming>,
    reader: Option<JoinHandle<()>>,
    manifest: ModuleManifest,
    hello: HelloInfo,
    dead: Option<String>,
    reaped: bool,
}

enum Incoming {
    Line(String),
    Oversize,
    Eof,
    Err(std::io::Error),
}

impl ProcessModule {
    /// Spawn `module` and complete the `hello` handshake. On any failure the
    /// child is killed before the error is returned.
    pub fn spawn(module: &DiscoveredModule) -> Result<Self, HostError> {
        let entry = module
            .entry
            .clone()
            .ok_or_else(|| HostError::protocol("module has no entry point"))?;
        let entry = std::fs::canonicalize(&entry).unwrap_or(entry);
        let dir = std::fs::canonicalize(&module.dir).unwrap_or_else(|_| module.dir.clone());
        let mut command = command_for(&entry);
        command
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());

        let mut child = command.spawn().map_err(|source| HostError::Spawn {
            path: entry.clone(),
            source,
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| HostError::protocol("child stdin is unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| HostError::protocol("child stdout is unavailable"))?;

        let (tx, rx) = mpsc::sync_channel(64);
        let reader = match thread::Builder::new()
            .name(format!("module-{}", module.manifest.id))
            .spawn(move || reader_loop(stdout, tx))
        {
            Ok(reader) => reader,
            Err(source) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(HostError::Io {
                    op: "spawn reader",
                    source,
                });
            }
        };

        let mut process = ProcessModule {
            child,
            stdin,
            rx,
            reader: Some(reader),
            manifest: module.manifest.clone(),
            hello: HelloInfo::default(),
            dead: None,
            reaped: false,
        };
        process.hello = process.handshake()?;
        Ok(process)
    }

    pub fn manifest(&self) -> &ModuleManifest {
        &self.manifest
    }

    pub fn hello(&self) -> &HelloInfo {
        &self.hello
    }

    pub fn is_alive(&self) -> bool {
        self.dead.is_none()
    }

    fn handshake(&mut self) -> Result<HelloInfo, HostError> {
        let request = json!({
            "v": PROTOCOL_VERSION,
            "op": "hello",
            "core": CORE_VERSION,
            "abi": PROTOCOL_ABI,
        });
        let response = self.request("hello", &request, HELLO_TIMEOUT)?;

        if response.get("ok").and_then(JsonValue::as_bool) != Some(true) {
            let detail = response.to_string();
            self.mark_dead("hello response was not ok");
            return Err(HostError::protocol(format!("hello rejected: {detail}")));
        }

        let requires_abi = response
            .pointer("/requires/abi")
            .and_then(JsonValue::as_u64);
        if requires_abi != Some(u64::from(PROTOCOL_ABI)) {
            let abi = response
                .pointer("/requires/abi")
                .map(|value| value.to_string())
                .unwrap_or_else(|| "missing".to_owned());
            let message = format!("module requires abi {abi}, core speaks abi {PROTOCOL_ABI}");
            self.mark_dead(message.clone());
            return Err(HostError::protocol(message));
        }

        Ok(HelloInfo {
            name: string_field(&response, "name").unwrap_or_else(|| self.manifest.name.clone()),
            version: string_field(&response, "version")
                .unwrap_or_else(|| self.manifest.version.clone()),
            os: string_array(&response, "os"),
            arch: string_array(&response, "arch"),
            abi: requires_abi.unwrap_or(u64::from(PROTOCOL_ABI)) as u32,
        })
    }

    fn request(
        &mut self,
        op: &'static str,
        request: &JsonValue,
        timeout: Duration,
    ) -> Result<JsonValue, HostError> {
        if let Some(reason) = self.dead.clone() {
            return Err(HostError::Crashed { op, detail: reason });
        }

        let mut line = serde_json::to_string(request).expect("request is serialisable");
        line.push('\n');
        if let Err(source) = self
            .stdin
            .write_all(line.as_bytes())
            .and_then(|()| self.stdin.flush())
        {
            self.mark_dead(format!("write failed: {source}"));
            return Err(HostError::Io { op, source });
        }

        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.mark_dead("response timed out");
                return Err(HostError::Timeout { op, after: timeout });
            }

            match self.rx.recv_timeout(remaining) {
                Ok(Incoming::Line(line)) => {
                    if line.trim().is_empty() {
                        continue;
                    }
                    let value: JsonValue = match serde_json::from_str(&line) {
                        Ok(value) => value,
                        Err(source) => {
                            self.mark_dead("malformed JSON on stdout");
                            return Err(HostError::Malformed { op, line, source });
                        }
                    };
                    if let Some(error) = value.get("error") {
                        let object: ErrorObject = match serde_json::from_value(error.clone()) {
                            Ok(object) => object,
                            Err(source) => {
                                self.mark_dead("malformed error object");
                                return Err(HostError::Protocol(format!(
                                    "`{op}` returned a malformed error object ({source}): {error}"
                                )));
                            }
                        };
                        return Err(HostError::Module(object.into_module_error()));
                    }
                    if !reply_shape_ok(op, &value) {
                        let message = format!("`{op}` response is missing its expected field");
                        self.mark_dead(message.clone());
                        return Err(HostError::Protocol(message));
                    }
                    return Ok(value);
                }
                Ok(Incoming::Oversize) => {
                    self.mark_dead("module stdout line exceeded size limit");
                    return Err(HostError::Protocol(format!(
                        "`{op}` response exceeded {MAX_LINE_BYTES} bytes"
                    )));
                }
                Ok(Incoming::Eof) => {
                    self.mark_dead("module closed stdout");
                    return Err(HostError::Crashed {
                        op,
                        detail: "module closed stdout".to_owned(),
                    });
                }
                Ok(Incoming::Err(source)) => {
                    let detail = source.to_string();
                    self.mark_dead(format!("stdout read failed: {detail}"));
                    return Err(HostError::Io { op, source });
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.mark_dead("response timed out");
                    return Err(HostError::Timeout { op, after: timeout });
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.mark_dead("reader thread stopped");
                    return Err(HostError::Crashed {
                        op,
                        detail: "reader thread stopped".to_owned(),
                    });
                }
            }
        }
    }

    fn decode<T>(&mut self, op: &'static str, value: JsonValue) -> Result<T, HostError>
    where
        T: DeserializeOwned,
    {
        serde_json::from_value(value).map_err(|error| {
            let message = format!("`{op}` response does not match v1: {error}");
            self.mark_dead(message.clone());
            HostError::Protocol(message)
        })
    }

    fn mark_dead(&mut self, reason: impl Into<String>) {
        if self.dead.is_none() {
            self.dead = Some(reason.into());
        }
        let _ = self.child.kill();
        if !self.reaped {
            self.reaped = true;
            let _ = self.child.wait();
        }
    }

    pub fn open(&mut self, device: &str) -> Result<(), HostError> {
        let request = json!({ "op": "open", "id": device });
        self.request("open", &request, REQUEST_TIMEOUT)?;
        Ok(())
    }

    pub fn enumerate(&mut self) -> Result<Vec<DeviceInfo>, HostError> {
        #[derive(Deserialize)]
        struct Response {
            #[serde(default)]
            devices: Vec<DeviceInfo>,
        }

        let request = json!({ "op": "enumerate" });
        let value = self.request("enumerate", &request, REQUEST_TIMEOUT)?;
        let response: Response = self.decode("enumerate", value)?;
        Ok(response.devices)
    }

    pub fn read(&mut self, device: &str) -> Result<Snapshot, HostError> {
        let request = json!({ "op": "read", "id": device });
        let value = self.request("read", &request, REQUEST_TIMEOUT)?;
        self.decode("read", value)
    }

    pub fn apply(&mut self, device: &str, change: Change) -> Result<Applied, HostError> {
        #[derive(Deserialize)]
        struct Response {
            actual: Value,
            #[serde(default)]
            state: Option<BTreeMap<String, Value>>,
            #[serde(flatten)]
            extra: Extra,
        }

        let request = json!({
            "op": "apply",
            "id": device,
            "key": change.key,
            "value": change.value,
        });
        let requested = change.value;
        let value = self.request("apply", &request, REQUEST_TIMEOUT)?;
        let response: Response = self.decode("apply", value)?;
        Ok(Applied {
            requested,
            actual: response.actual,
            state: response.state,
            extra: response.extra,
        })
    }

    /// Long-poll for device events. The host waits `timeout_ms` plus a grace
    /// period so a correct module never races the host deadline.
    pub fn poll_events_timeout(
        &mut self,
        device: &str,
        timeout_ms: u32,
    ) -> Result<PollOutcome, HostError> {
        #[derive(Deserialize)]
        struct Response {
            #[serde(default)]
            events: Vec<Event>,
            #[serde(default)]
            timeout: bool,
        }

        let request = json!({
            "op": "events",
            "id": device,
            "timeout_ms": timeout_ms,
        });
        let wait = Duration::from_millis(u64::from(timeout_ms)) + EVENT_GRACE;
        let value = self.request("events", &request, wait)?;
        let response: Response = self.decode("events", value)?;
        if !response.events.is_empty() {
            Ok(PollOutcome::Events(response.events))
        } else if response.timeout {
            Ok(PollOutcome::Timeout)
        } else {
            Ok(PollOutcome::Events(Vec::new()))
        }
    }

    /// Convenience wrapper with the v1 default 1 s long-poll.
    pub fn poll_events(&mut self, device: &str) -> Result<Vec<Event>, HostError> {
        match self.poll_events_timeout(device, 1_000)? {
            PollOutcome::Events(events) => Ok(events),
            PollOutcome::Timeout => Ok(Vec::new()),
        }
    }

    pub fn shutdown(&mut self) {
        if self.dead.is_some() {
            return;
        }
        let request = json!({ "op": "shutdown" });
        let _ = self.request("shutdown", &request, Duration::from_secs(1));
        self.mark_dead("shut down");
        let _ = self.child.wait();
    }
}

impl Drop for ProcessModule {
    fn drop(&mut self) {
        if self.dead.is_none() {
            let request = json!({ "op": "shutdown" });
            let _ = self.request("shutdown", &request, Duration::from_millis(500));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Detach the reader instead of joining it: a grandchild holding the
        // pipe open could otherwise block the join forever.
        self.reader = None;
    }
}

fn reader_loop(stdout: ChildStdout, tx: SyncSender<Incoming>) {
    let mut reader = BufReader::new(stdout);
    let mut buffer: Vec<u8> = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer) {
            Ok(0) => break,
            Ok(_) => {
                if buffer.len() > MAX_LINE_BYTES {
                    let _ = tx.send(Incoming::Oversize);
                    return;
                }
                if buffer.last() == Some(&b'\n') {
                    buffer.pop();
                    if buffer.last() == Some(&b'\r') {
                        buffer.pop();
                    }
                }
                let line = match String::from_utf8(std::mem::take(&mut buffer)) {
                    Ok(line) => line,
                    Err(error) => {
                        let _ = tx.send(Incoming::Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            error,
                        )));
                        return;
                    }
                };
                if tx.send(Incoming::Line(line)).is_err() {
                    return;
                }
            }
            Err(error) => {
                let _ = tx.send(Incoming::Err(error));
                return;
            }
        }
    }
    let _ = tx.send(Incoming::Eof);
}

fn command_for(entry: &Path) -> Command {
    if entry
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("py"))
    {
        let python = env::var_os("CHARLOTTE_PYTHON").unwrap_or_else(|| {
            if cfg!(windows) {
                "python".into()
            } else {
                "python3".into()
            }
        });
        let mut command = Command::new(python);
        command.arg(entry);
        command
    } else {
        Command::new(entry)
    }
}

/// Minimal per-op shape check so a reply to an earlier request (or `{}`)
/// cannot pass for the op the host is waiting on.
fn reply_shape_ok(op: &str, value: &JsonValue) -> bool {
    match op {
        "enumerate" => value.get("devices").is_some_and(JsonValue::is_array),
        "read" => value.get("state").is_some_and(JsonValue::is_object),
        // Real modules answer `open` with `{"ok":true,"id":…}`, not `state`
        // (docs/MODULE-PROTOCOL.md §3.3), so `ok` is the field to require.
        "open" => value.get("ok").and_then(JsonValue::as_bool) == Some(true),
        "apply" => value.get("actual").is_some(),
        "events" => {
            value.get("events").is_some_and(JsonValue::is_array)
                || value.get("timeout").is_some_and(JsonValue::is_boolean)
        }
        _ => true,
    }
}

fn string_field(value: &JsonValue, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(JsonValue::as_str)
        .map(str::to_owned)
}

fn string_array(value: &JsonValue, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(JsonValue::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(JsonValue::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The host-side trait from the plan. The engine and CLI talk only to this.
pub trait ModuleHandle: Send {
    fn enumerate(&mut self) -> Result<Vec<DeviceInfo>, HostError>;
    fn read(&mut self, device: &str) -> Result<Snapshot, HostError>;
    fn apply(&mut self, device: &str, change: Change) -> Result<Applied, HostError>;
    fn poll_events(&mut self, device: &str) -> Result<Vec<Event>, HostError>;
    fn shutdown(&mut self);
}

impl ModuleHandle for ProcessModule {
    fn enumerate(&mut self) -> Result<Vec<DeviceInfo>, HostError> {
        ProcessModule::enumerate(self)
    }

    fn read(&mut self, device: &str) -> Result<Snapshot, HostError> {
        ProcessModule::read(self, device)
    }

    fn apply(&mut self, device: &str, change: Change) -> Result<Applied, HostError> {
        ProcessModule::apply(self, device, change)
    }

    fn poll_events(&mut self, device: &str) -> Result<Vec<Event>, HostError> {
        ProcessModule::poll_events(self, device)
    }

    fn shutdown(&mut self) {
        ProcessModule::shutdown(self);
    }
}

impl std::fmt::Debug for ProcessModule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessModule")
            .field("id", &self.manifest.id)
            .field("entry", &self.manifest.entry)
            .field("alive", &self.is_alive())
            .finish()
    }
}
