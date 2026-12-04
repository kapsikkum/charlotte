//! Request dispatch: the module's whole protocol surface.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use charlotte_device_core::{Snapshot, Value};
use serde_json::{Value as JsonValue, json};

use crate::caps;
use crate::ec::{self, Ec, EcError};
use crate::protocol::{self, Request};
use crate::state;

/// The EC is polled for events at most once per this interval. The host long-polls
/// with bounded timeouts; a shorter timeout simply returns `{"timeout":true}` and
/// the next call continues the wait, so the EC is never read faster than this.
pub const MIN_POLL_INTERVAL: Duration = Duration::from_secs(2);

struct Device {
    id: String,
    ec: Box<dyn Ec>,
    /// Last snapshot shown to the host, for `events` diffs.
    cache: Option<BTreeMap<String, Value>>,
    last_poll: Instant,
}

impl Device {
    fn new(id: String, ec: Box<dyn Ec>, min_poll: Duration) -> Self {
        Self {
            id,
            ec,
            cache: None,
            // Makes the first events call poll immediately.
            last_poll: Instant::now() - min_poll,
        }
    }
}

pub struct Module {
    device: Option<Device>,
    min_poll: Duration,
}

impl Default for Module {
    fn default() -> Self {
        Self::new()
    }
}

impl Module {
    pub fn new() -> Self {
        Self {
            device: None,
            min_poll: MIN_POLL_INTERVAL,
        }
    }

    /// A module wired to an already-open EC. Used by tests (librazer's simulator)
    /// and by any caller that did its own detection.
    pub fn with_ec(ec: Box<dyn Ec>) -> Self {
        let id = format!("razer-{:04x}", ec.profile().pid);
        Self {
            device: Some(Device::new(id, ec, MIN_POLL_INTERVAL)),
            min_poll: MIN_POLL_INTERVAL,
        }
    }

    /// Test hook: shorten the 2 s event-poll floor. Production keeps the floor.
    pub fn set_min_poll_interval(&mut self, interval: Duration) {
        self.min_poll = interval;
        if let Some(device) = &mut self.device {
            device.last_poll = Instant::now() - interval;
        }
    }

    fn detect(&mut self) {
        if self.device.is_some() {
            return;
        }
        if let Some(ec) = ec::detect() {
            let id = format!("razer-{:04x}", ec.profile().pid);
            self.device = Some(Device::new(id, ec, self.min_poll));
        }
    }

    /// The devices to declare. One EC per laptop, so at most one entry.
    pub fn enumerate(&mut self) -> Vec<charlotte_device_core::DeviceInfo> {
        if let Some(device) = &self.device {
            // A device that no longer answers is treated as gone, not stale.
            match device.ec.perf() {
                Ok(_) => return vec![caps::device_info(device.ec.as_ref(), &device.id)],
                Err(error) => {
                    eprintln!("razer-laptop: device stopped answering, re-detecting: {error}");
                }
            }
        }
        if self.device.is_some() {
            self.device = None;
        }
        self.detect();
        match &self.device {
            Some(device) => vec![caps::device_info(device.ec.as_ref(), &device.id)],
            None => Vec::new(),
        }
    }

    fn with_device<T>(
        &mut self,
        id: &Option<String>,
        f: impl FnOnce(&mut Device) -> Result<T, EcError>,
    ) -> Result<T, EcError> {
        self.detect();
        let id = id
            .as_deref()
            .ok_or_else(|| EcError::Protocol("this request requires an id".into()))?;
        match self.device.as_mut() {
            Some(device) if device.id == id => f(device),
            _ => Err(EcError::Disconnected(format!("unknown device {id:?}"))),
        }
    }

    /// Handle one parsed request. The caller serialises and writes the result.
    pub fn handle(&mut self, request: Request) -> JsonValue {
        match request.op.as_str() {
            "hello" => {
                if request.v != Some(protocol::PROTOCOL_VERSION) {
                    return protocol::error_response(&EcError::Protocol(format!(
                        "unsupported protocol version {:?}",
                        request.v
                    )));
                }
                if request.abi != Some(protocol::ABI) {
                    return protocol::error_response(&EcError::Unsupported(format!(
                        "module requires abi {}",
                        protocol::ABI
                    )));
                }
                protocol::hello_response()
            }
            "enumerate" => {
                // v1 asks a module to re-enumerate instead of pushing hotplug
                // events. Keep the open device while it still answers, and
                // re-detect from scratch when it does not (unplugged, suspended).
                let devices = self.enumerate();
                json!({ "devices": devices })
            }
            "open" => match self.with_device(&request.id, |_| Ok(())) {
                Ok(()) => json!({ "ok": true, "id": request.id }),
                Err(error) => protocol::error_response(&error),
            },
            "read" => match self.read(&request.id) {
                Ok(snapshot) => serde_json::to_value(snapshot).unwrap_or_else(|e| {
                    protocol::error_response(&EcError::Protocol(e.to_string()))
                }),
                Err(error) => protocol::error_response(&error),
            },
            "apply" => match self.apply(&request) {
                Ok(applied) => serde_json::to_value(applied).unwrap_or_else(|e| {
                    protocol::error_response(&EcError::Protocol(e.to_string()))
                }),
                Err(error) => protocol::error_response(&error),
            },
            "events" => match self.events(&request.id, request.timeout_ms.unwrap_or(0)) {
                Ok(response) => response,
                Err(error) => protocol::error_response(&error),
            },
            "shutdown" => protocol::ok_response(),
            other => protocol::error_response(&EcError::Protocol(format!("unknown op {other:?}"))),
        }
    }

    fn read(&mut self, id: &Option<String>) -> Result<Snapshot, EcError> {
        self.with_device(id, |device| {
            let reading = state::read(device.ec.as_ref())?;
            device.cache = Some(reading.state.clone());
            device.last_poll = Instant::now();
            Ok(Snapshot {
                state: reading.state,
                sensors: reading.sensors,
                extra: Default::default(),
            })
        })
    }

    fn apply(&mut self, request: &Request) -> Result<charlotte_device_core::Applied, EcError> {
        let key = request
            .key
            .as_deref()
            .ok_or_else(|| EcError::Rejected("apply requires a string key".into()))?;
        let value = request
            .value
            .as_ref()
            .ok_or_else(|| EcError::Rejected("apply requires a value".into()))?;
        self.with_device(&request.id, |device| {
            let applied = state::apply(device.ec.as_ref(), key, value)?;
            if let Some(state) = &applied.state {
                device.cache = Some(state.clone());
            }
            device.last_poll = Instant::now();
            Ok(applied)
        })
    }

    /// Long-poll. Blocks up to `timeout_ms`, but reads the EC at most once per
    /// [`MIN_POLL_INTERVAL`]; a shorter timeout returns `{"timeout":true}` and the
    /// host's next call resumes the wait.
    fn events(&mut self, id: &Option<String>, timeout_ms: u64) -> Result<JsonValue, EcError> {
        let min_poll = self.min_poll;
        self.with_device(id, |device| {
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            loop {
                let now = Instant::now();
                let since = now.duration_since(device.last_poll);
                if since >= min_poll {
                    match state::read(device.ec.as_ref()) {
                        Ok(reading) => {
                            device.last_poll = Instant::now();
                            let events = match &device.cache {
                                Some(before) => state::diff(&device.id, before, &reading.state),
                                None => Vec::new(),
                            };
                            device.cache = Some(reading.state);
                            if !events.is_empty() {
                                return Ok(json!({ "events": events }));
                            }
                            if Instant::now() >= deadline {
                                return Ok(protocol::timeout_response());
                            }
                            continue;
                        }
                        Err(error) => {
                            // A transient EC failure must not kill the host's
                            // event loop; report no events and let it retry.
                            eprintln!("razer-laptop: event poll failed: {error}");
                            device.last_poll = Instant::now();
                            return Ok(protocol::timeout_response());
                        }
                    }
                }

                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Ok(protocol::timeout_response());
                }
                std::thread::sleep((min_poll - since).min(left));
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ec::RealEc;
    use crate::test_support::ScriptedTransport;

    fn canned_module() -> Module {
        let descriptor = crate::ec::descriptor_for("RZ09-0421N").expect("catalogued");
        let ec = RealEc::new(
            ScriptedTransport::canned(),
            crate::ec::Profile::from_descriptor(&descriptor),
        );
        Module::with_ec(Box::new(ec))
    }

    fn request(json: &str) -> Request {
        protocol::parse(json).expect("valid request")
    }

    #[test]
    fn hello_requires_version_and_abi() {
        let mut module = canned_module();
        let response = module.handle(request(r#"{"v":1,"op":"hello","abi":1}"#));
        assert_eq!(response["ok"], json!(true));

        let wrong_abi = module.handle(request(r#"{"v":1,"op":"hello","abi":2}"#));
        assert_eq!(wrong_abi["error"]["code"], json!("unsupported"));

        let wrong_version = module.handle(request(r#"{"v":2,"op":"hello","abi":1}"#));
        assert_eq!(wrong_version["error"]["code"], json!("protocol"));
    }

    #[test]
    fn read_and_apply_round_trip_through_the_wire_shape() {
        let mut module = canned_module();
        let read = module.handle(request(r#"{"op":"read","id":"razer-028a"}"#));
        assert_eq!(read["state"]["fan.mode"], json!("auto"));
        assert!(read["sensors"].is_array());

        let applied = module.handle(request(
            r#"{"op":"apply","id":"razer-028a","key":"light.brightness","value":50}"#,
        ));
        assert_eq!(applied["actual"], json!(50));
        assert!(applied["state"].is_object());
    }

    #[test]
    fn unknown_device_is_disconnected() {
        let mut module = canned_module();
        let response = module.handle(request(r#"{"op":"read","id":"nope"}"#));
        assert_eq!(response["error"]["code"], json!("disconnected"));
    }

    #[test]
    fn apply_without_a_value_is_rejected() {
        let mut module = canned_module();
        let response = module.handle(request(
            r#"{"op":"apply","id":"razer-028a","key":"fan.mode"}"#,
        ));
        assert_eq!(response["error"]["code"], json!("rejected"));
    }

    #[test]
    fn events_return_timeout_when_nothing_changed() {
        let mut module = canned_module();
        module.handle(request(r#"{"op":"read","id":"razer-028a"}"#));
        let response = module.handle(request(
            r#"{"op":"events","id":"razer-028a","timeout_ms":10}"#,
        ));
        assert_eq!(response, json!({"timeout": true}));
    }

    #[test]
    fn shutdown_answers_ok() {
        let mut module = canned_module();
        let response = module.handle(request(r#"{"op":"shutdown"}"#));
        assert_eq!(response, json!({"ok": true}));
    }
}
