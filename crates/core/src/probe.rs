//! Read-only HID probe for HID++ 2.0 devices.
//!
//! The probe only sends `IRoot.getFeature` requests. It never writes a setting,
//! never calls `feature_write`, and treats timeouts as data.

use charlotte_codecs::CodecError;
use charlotte_codecs::hidpp::Report;
use charlotte_hid::{DeviceInfo, Filter, Handle, enumerate, open};
use serde_json::{Value as JsonValue, json};

/// Logitech USB vendor id.
const LOGITECH_VID: u16 = 0x046d;

/// `IRoot` feature index.
const ROOT_FEATURE_INDEX: u8 = 0x00;
/// `IRoot.getFeature` function id.
const ROOT_GET_FEATURE: u8 = 0x00;
/// Software id used for probe requests. `0x00` is the spec's default.
const SOFTWARE_ID: u8 = 0x00;
/// Receiver / unknown device index.
const RECEIVER_INDEX: u8 = 0xff;
/// Read timeout for one reply.
const READ_TIMEOUT_MS: i32 = 2_000;
/// Read buffer large enough for short and long reports.
const READ_BUF_LEN: usize = 64;

/// Candidate HID++ 2.0 features to look up.
const CANDIDATE_FEATURES: [u16; 20] = [
    0x0000, 0x0001, 0x0003, 0x0005, 0x1000, 0x1001, 0x1004, 0x1300, 0x1814, 0x1815, 0x1b04, 0x1df3,
    0x1e00, 0x2110, 0x2111, 0x2201, 0x2205, 0x8071, 0x8081, 0x8100,
];

#[derive(Debug, Default, PartialEq, Eq)]
struct ProbeArgs {
    path: Option<String>,
    json: bool,
    feature: Option<u16>,
}

pub fn run(args: &[String]) -> i32 {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err(message) => return crate::usage_error(&message),
    };

    match args.path.as_deref() {
        Some(path) => probe_path(path, args.feature, args.json),
        None => list_devices(args.json),
    }
}

fn parse_args(args: &[String]) -> Result<ProbeArgs, String> {
    let mut parsed = ProbeArgs::default();
    let mut index = 0;

    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "--json" => parsed.json = true,
            "--path" => {
                index += 1;
                let value = args.get(index).ok_or("--path needs a value")?;
                if value.is_empty() {
                    return Err("--path needs a value".to_owned());
                }
                parsed.path = Some(value.clone());
            }
            "--feature" => {
                index += 1;
                let value = args.get(index).ok_or("--feature needs a feature id")?;
                parsed.feature = Some(parse_feature_id(value)?);
            }
            _ if arg.starts_with("--path=") => {
                let value = &arg["--path=".len()..];
                if value.is_empty() {
                    return Err("--path needs a value".to_owned());
                }
                parsed.path = Some(value.to_owned());
            }
            _ if arg.starts_with("--feature=") => {
                parsed.feature = Some(parse_feature_id(&arg["--feature=".len()..])?);
            }
            other => return Err(format!("unknown --probe option {other}")),
        }
        index += 1;
    }

    if parsed.path.is_none() && parsed.feature.is_some() {
        return Err("--feature requires --path".to_owned());
    }
    Ok(parsed)
}

fn parse_feature_id(raw: &str) -> Result<u16, String> {
    let raw = raw.trim();
    let digits = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .unwrap_or(raw);
    if digits.is_empty() {
        return Err(format!("invalid feature id {raw:?}"));
    }
    u16::from_str_radix(digits, 16).map_err(|_| format!("invalid feature id {raw:?}"))
}

fn get_feature_request(device_index: u8, feature: u16) -> Result<Vec<u8>, CodecError> {
    let params = feature.to_be_bytes();
    Report::new(
        device_index,
        ROOT_FEATURE_INDEX,
        ROOT_GET_FEATURE,
        SOFTWARE_ID,
        params,
    )
    .map(|report| report.encode())
}

fn function_request(
    device_index: u8,
    feature_index: u8,
    function: u8,
) -> Result<Vec<u8>, CodecError> {
    Report::new(device_index, feature_index, function, SOFTWARE_ID, [])
        .map(|report| report.encode())
}

fn format_candidates(features: &[u16]) -> String {
    features
        .iter()
        .map(|feature| format!("{feature:#06x}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn byte_hex(value: u8) -> String {
    format!("{value:#04x}")
}

fn list_devices(as_json: bool) -> i32 {
    let filter = Filter {
        vid: Some(LOGITECH_VID),
        ..Filter::default()
    };
    let devices = match enumerate(&filter) {
        Ok(devices) => devices,
        Err(error) => {
            if as_json {
                print_json(&json!({"error": error.to_string()}));
            } else {
                eprintln!("charlotte: cannot enumerate HID devices: {error}");
            }
            return 2;
        }
    };

    if as_json {
        let rows: Vec<JsonValue> = devices.iter().map(device_json).collect();
        print_json(&JsonValue::Array(rows));
    } else if devices.is_empty() {
        println!("no Logitech HID interfaces found");
    } else {
        for device in &devices {
            print_device(device);
        }
    }
    0
}

fn probe_path(path: &str, feature: Option<u16>, as_json: bool) -> i32 {
    let handle = match open(path) {
        Ok(handle) => handle,
        Err(error) => {
            if as_json {
                print_json(&json!({"path": path, "error": error.to_string()}));
            } else {
                eprintln!("charlotte: cannot open {path}: {error}");
            }
            return 2;
        }
    };
    let info = handle.info().clone();
    let mut link = Link::new(handle);
    let rows = link.walk();

    let feature_read = feature.and_then(|id| {
        let index = row_index(&rows, id)?;
        Some((id, index, link.read_functions(index)))
    });

    if as_json {
        print_walk_json(path, &info, &link, &rows, feature, feature_read.as_ref());
    } else {
        print_device(&info);
        if link.selected {
            println!(
                "transport: short report, device index {}",
                byte_hex(link.device_index)
            );
        } else {
            println!("transport: short report, no device index replied");
        }
        println!("candidates: {}", format_candidates(&CANDIDATE_FEATURES));
        println!("features:");
        for row in &rows {
            print_feature_row(row);
        }
        if let Some((id, index, functions)) = &feature_read {
            println!("feature {id:#06x} index {}", byte_hex(*index));
            for reply in functions {
                print_function_reply(reply);
            }
        } else if let Some(id) = feature {
            match feature_outcome(&rows, id) {
                Some(FeatureOutcome::Absent { error }) => {
                    println!("feature {id:#06x}: absent, error {}", byte_hex(*error));
                }
                Some(FeatureOutcome::NoReply) => println!("feature {id:#06x}: no reply"),
                Some(FeatureOutcome::Malformed(bytes)) => {
                    println!("feature {id:#06x}: malformed {}", hex_bytes(bytes));
                }
                Some(FeatureOutcome::Present { .. }) => {}
                None => println!("feature {id:#06x}: not in candidate list"),
            }
        }
    }

    let feature_not_candidate = feature.is_some_and(|id| feature_outcome(&rows, id).is_none());
    if link.replies > 0 && !feature_not_candidate {
        0
    } else {
        2
    }
}

fn print_walk_json(
    path: &str,
    info: &DeviceInfo,
    link: &Link,
    rows: &[FeatureRow],
    requested_feature: Option<u16>,
    feature_read: Option<&(u16, u8, Vec<FunctionReply>)>,
) {
    let features: Vec<JsonValue> = rows
        .iter()
        .map(|row| match &row.outcome {
            FeatureOutcome::Present {
                index,
                kind,
                version,
            } => json!({
                "id": row.id,
                "state": "present",
                "index": index,
                "type": kind,
                "version": version,
            }),
            FeatureOutcome::Absent { error } => {
                json!({"id": row.id, "state": "absent", "error": error})
            }
            FeatureOutcome::NoReply => json!({"id": row.id, "state": "no_reply"}),
            FeatureOutcome::Malformed(bytes) => json!({
                "id": row.id,
                "state": "malformed",
                "bytes": hex_bytes(bytes),
            }),
        })
        .collect();

    let mut report = json!({
        "path": path,
        "device": device_json(info),
        "transport": {
            "kind": "short",
            "device_index": link.selected.then_some(link.device_index),
        },
        "candidates": CANDIDATE_FEATURES,
        "features": features,
    });

    if let Some((id, index, functions)) = feature_read {
        let functions: Vec<JsonValue> = functions
            .iter()
            .map(|reply| {
                json!({
                    "function": reply.function,
                    "bytes": reply.bytes.as_ref().map(|bytes| hex_bytes(bytes)),
                    "error": reply.error,
                })
            })
            .collect();
        report["feature"] = json!({"id": id, "index": index, "functions": functions});
    } else if let Some(id) = requested_feature {
        report["feature"] = match feature_outcome(rows, id) {
            Some(FeatureOutcome::Absent { error }) => {
                json!({"id": id, "state": "absent", "error": error})
            }
            Some(FeatureOutcome::NoReply) => json!({"id": id, "state": "no_reply"}),
            Some(FeatureOutcome::Malformed(bytes)) => {
                json!({"id": id, "state": "malformed", "bytes": hex_bytes(bytes)})
            }
            Some(FeatureOutcome::Present { .. }) => json!({"id": id, "state": "present"}),
            None => json!({"id": id, "state": "not_in_candidate_list"}),
        };
    }

    print_json(&report);
}

fn device_json(info: &DeviceInfo) -> JsonValue {
    json!({
        "path": info.path.as_str(),
        "vid": info.vid,
        "pid": info.pid,
        "product": info.product.as_deref(),
        "serial": info.serial.as_deref(),
        "usage_page": info.usage_page,
        "usage": info.usage,
    })
}

fn print_device(info: &DeviceInfo) {
    println!(
        "{}  {:04x}:{:04x}  product={}  serial={}  usage={}",
        info.path,
        info.vid,
        info.pid,
        info.product.as_deref().unwrap_or("-"),
        info.serial.as_deref().unwrap_or("-"),
        usage_text(info),
    );
}

fn usage_text(info: &DeviceInfo) -> String {
    match (info.usage_page, info.usage) {
        (Some(page), Some(usage)) => format!("{page:#06x}:{usage:#06x}"),
        (Some(page), None) => format!("{page:#06x}:?"),
        (None, Some(usage)) => format!("?:{usage:#06x}"),
        (None, None) => "-".to_owned(),
    }
}

fn print_json(value: &JsonValue) {
    match serde_json::to_string_pretty(value) {
        Ok(text) => println!("{text}"),
        Err(error) => eprintln!("charlotte: cannot encode JSON: {error}"),
    }
}

fn print_feature_row(row: &FeatureRow) {
    match &row.outcome {
        FeatureOutcome::Present {
            index,
            kind,
            version,
        } => println!(
            "  {:#06x}  present    index={} type={} version={}",
            row.id,
            byte_hex(*index),
            byte_hex(*kind),
            byte_hex(*version),
        ),
        FeatureOutcome::Absent { error } => {
            println!("  {:#06x}  absent     error {}", row.id, byte_hex(*error));
        }
        FeatureOutcome::NoReply => println!("  {:#06x}  no reply", row.id),
        FeatureOutcome::Malformed(bytes) => {
            println!("  {:#06x}  malformed  {}", row.id, hex_bytes(bytes));
        }
    }
}

fn print_function_reply(reply: &FunctionReply) {
    match (&reply.bytes, reply.error) {
        (None, _) => println!("  function {}: no reply", reply.function),
        (Some(_), Some(error)) => {
            println!("  function {}: error {}", reply.function, byte_hex(error))
        }
        (Some(bytes), None) => {
            println!("  function {}: {}", reply.function, hex_bytes(bytes));
        }
    }
}

fn row_index(rows: &[FeatureRow], id: u16) -> Option<u8> {
    rows.iter().find_map(|row| {
        if row.id != id {
            return None;
        }
        match &row.outcome {
            FeatureOutcome::Present { index, .. } => Some(*index),
            _ => None,
        }
    })
}

fn feature_outcome(rows: &[FeatureRow], id: u16) -> Option<&FeatureOutcome> {
    rows.iter().find(|row| row.id == id).map(|row| &row.outcome)
}

struct Link {
    handle: Handle,
    device_index: u8,
    selected: bool,
    receiver_tried: bool,
    replies: usize,
}

impl Link {
    fn new(handle: Handle) -> Self {
        Self {
            handle,
            device_index: 0x00,
            selected: false,
            receiver_tried: false,
            replies: 0,
        }
    }

    fn exchange(&mut self, request: &[u8]) -> Option<Vec<u8>> {
        if self.handle.write(request).is_err() {
            return None;
        }
        let mut buffer = [0u8; READ_BUF_LEN];
        match self.handle.read_timeout(&mut buffer, READ_TIMEOUT_MS) {
            Ok(0) | Err(_) => None,
            Ok(len) => {
                self.replies += 1;
                Some(buffer[..len].to_vec())
            }
        }
    }

    fn get_feature(&mut self, feature: u16) -> Option<Vec<u8>> {
        let request = get_feature_request(self.device_index, feature).ok()?;
        if let Some(reply) = self.exchange(&request) {
            self.selected = true;
            return Some(reply);
        }

        if !self.selected && !self.receiver_tried && self.device_index == 0x00 {
            self.receiver_tried = true;
            let request = get_feature_request(RECEIVER_INDEX, feature).ok()?;
            if let Some(reply) = self.exchange(&request) {
                self.device_index = RECEIVER_INDEX;
                self.selected = true;
                return Some(reply);
            }
        }
        None
    }

    fn walk(&mut self) -> Vec<FeatureRow> {
        CANDIDATE_FEATURES
            .iter()
            .map(|feature| {
                let outcome = match self.get_feature(*feature) {
                    Some(bytes) => classify_feature(bytes),
                    None => FeatureOutcome::NoReply,
                };
                FeatureRow {
                    id: *feature,
                    outcome,
                }
            })
            .collect()
    }

    fn read_functions(&mut self, feature_index: u8) -> Vec<FunctionReply> {
        (0..=2)
            .map(|function| {
                let request = match function_request(self.device_index, feature_index, function) {
                    Ok(request) => request,
                    Err(_) => {
                        return FunctionReply {
                            function,
                            bytes: None,
                            error: None,
                        };
                    }
                };
                let bytes = self.exchange(&request);
                let error = bytes
                    .as_ref()
                    .and_then(|bytes| Report::parse(bytes).ok())
                    .filter(Report::is_error_reply)
                    .and_then(|report| report.param(2));
                FunctionReply {
                    function,
                    bytes,
                    error,
                }
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FeatureRow {
    id: u16,
    outcome: FeatureOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FeatureOutcome {
    Present { index: u8, kind: u8, version: u8 },
    Absent { error: u8 },
    NoReply,
    Malformed(Vec<u8>),
}

impl FeatureOutcome {
    fn present(index: u8, kind: u8, version: u8) -> Self {
        Self::Present {
            index,
            kind,
            version,
        }
    }
}

fn classify_feature(bytes: Vec<u8>) -> FeatureOutcome {
    match Report::parse(&bytes) {
        Ok(report) if report.is_error_reply() => FeatureOutcome::Absent {
            error: report.param(2).unwrap_or(u8::MAX),
        },
        Ok(report) => FeatureOutcome::present(
            report.param(0).unwrap_or(0),
            report.param(1).unwrap_or(0),
            report.param(2).unwrap_or(0),
        ),
        Err(_) => FeatureOutcome::Malformed(bytes),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FunctionReply {
    function: u8,
    bytes: Option<Vec<u8>>,
    error: Option<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use charlotte_codecs::hidpp::SHORT_REPORT_ID;

    #[test]
    fn root_get_feature_request_bytes() {
        assert_eq!(
            get_feature_request(0x00, 0x1004).unwrap(),
            [SHORT_REPORT_ID, 0x00, 0x00, 0x00, 0x10, 0x04, 0x00]
        );
        assert_eq!(
            get_feature_request(0xff, 0x0001).unwrap(),
            [SHORT_REPORT_ID, 0xff, 0x00, 0x00, 0x00, 0x01, 0x00]
        );
        assert_eq!(
            function_request(0x00, 0x05, 0x02).unwrap(),
            [SHORT_REPORT_ID, 0x00, 0x05, 0x20, 0x00, 0x00, 0x00]
        );
    }

    #[test]
    fn candidate_list_formatting() {
        assert_eq!(
            format_candidates(&CANDIDATE_FEATURES),
            "0x0000, 0x0001, 0x0003, 0x0005, 0x1000, 0x1001, 0x1004, 0x1300, \
             0x1814, 0x1815, 0x1b04, 0x1df3, 0x1e00, 0x2110, 0x2111, 0x2201, \
             0x2205, 0x8071, 0x8081, 0x8100"
        );
    }

    #[test]
    fn feature_ids_parse_with_or_without_prefix() {
        assert_eq!(parse_feature_id("0x1004"), Ok(0x1004));
        assert_eq!(parse_feature_id("0X1B04"), Ok(0x1b04));
        assert_eq!(parse_feature_id("1004"), Ok(0x1004));
        assert!(parse_feature_id("0x").is_err());
        assert!(parse_feature_id("nope").is_err());
        assert!(parse_feature_id("0x10000").is_err());
    }

    #[test]
    fn probe_args_require_path_for_feature() {
        assert!(parse_args(&["--feature".to_owned(), "0x1004".to_owned()]).is_err());
        assert_eq!(
            parse_args(&[
                "--path".to_owned(),
                "/dev/hidraw3".to_owned(),
                "--feature=0x1004".to_owned(),
                "--json".to_owned(),
            ]),
            Ok(ProbeArgs {
                path: Some("/dev/hidraw3".to_owned()),
                json: true,
                feature: Some(0x1004),
            })
        );
    }
}
