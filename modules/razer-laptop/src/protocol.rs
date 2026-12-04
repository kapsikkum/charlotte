//! Wire types for module protocol v1 (line-delimited JSON on stdio).

use charlotte_device_core::Value;
use serde::Deserialize;
use serde_json::{Value as JsonValue, json};

use crate::ec::EcError;

pub const PROTOCOL_VERSION: u32 = 1;
pub const ABI: u32 = 1;
pub const NAME: &str = "Razer Laptop";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// One host request. Unknown fields are ignored; fields a given op does not use
/// are absent.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Request {
    pub op: String,
    #[serde(default)]
    pub v: Option<u32>,
    #[serde(default)]
    pub abi: Option<u32>,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub value: Option<Value>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

/// Parse one stdin line. Malformed input is a protocol error for this request
/// only; the host may continue.
pub fn parse(line: &str) -> Result<Request, EcError> {
    let raw: JsonValue = serde_json::from_str(line)
        .map_err(|e| EcError::Protocol(format!("malformed JSON: {e}")))?;
    if !raw.is_object() {
        return Err(EcError::Protocol("request must be a JSON object".into()));
    }
    serde_json::from_value(raw).map_err(|e| EcError::Protocol(format!("malformed request: {e}")))
}

pub fn hello_response() -> JsonValue {
    json!({
        "ok": true,
        "name": NAME,
        "version": VERSION,
        "os": ["linux", "windows"],
        "arch": ["x86_64"],
        "requires": { "abi": ABI },
    })
}

pub fn error_response(error: &EcError) -> JsonValue {
    json!({ "error": { "code": error.code(), "message": error.message() } })
}

pub fn ok_response() -> JsonValue {
    json!({ "ok": true })
}

pub fn timeout_response() -> JsonValue {
    json!({ "timeout": true })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_protocol_examples() {
        let hello = parse(r#"{"v":1,"op":"hello","core":"0.1.0","abi":1}"#).unwrap();
        assert_eq!((hello.v, hello.abi), (Some(1), Some(1)));

        let enumerate = parse(r#"{"op":"enumerate"}"#).unwrap();
        assert_eq!(enumerate.op, "enumerate");

        let open = parse(r#"{"op":"open","id":"keyboard"}"#).unwrap();
        assert_eq!(open.id.as_deref(), Some("keyboard"));

        let apply =
            parse(r#"{"op":"apply","id":"razer-028a","key":"fan.rpm","value":3800}"#).unwrap();
        assert_eq!(apply.key.as_deref(), Some("fan.rpm"));
        assert_eq!(apply.value.unwrap().as_i64(), Some(3800));

        let events = parse(r#"{"op":"events","id":"razer-028a","timeout_ms":1000}"#).unwrap();
        assert_eq!(events.timeout_ms, Some(1000));
    }

    #[test]
    fn rejects_malformed_input_as_a_protocol_error() {
        assert_eq!(parse("{").unwrap_err().code(), "protocol");
        assert_eq!(parse("[]").unwrap_err().code(), "protocol");
        assert_eq!(
            parse(r#"{"op":"events","timeout_ms":"soon"}"#)
                .unwrap_err()
                .code(),
            "protocol"
        );
    }

    #[test]
    fn hello_and_errors_have_the_documented_shape() {
        let hello = hello_response();
        assert_eq!(hello["requires"]["abi"], json!(1));
        assert_eq!(hello["ok"], json!(true));

        let error = error_response(&EcError::Unsupported("no such key".into()));
        assert_eq!(
            error,
            json!({"error":{"code":"unsupported","message":"no such key"}})
        );
        assert_eq!(timeout_response(), json!({"timeout": true}));
    }
}
