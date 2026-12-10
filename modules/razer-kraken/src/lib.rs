//! Razer Kraken V4 X, driven through the standard USB HID LampArray interface
//! (usage page 0x59). No Razer-proprietary frame is used.
//!
//! Verified on hardware: the LampArray attribute and per-lamp attribute reads.
//! NOT verifiable by software: colour and autonomous-mode writes. The HID
//! specification makes those reports write-only (GET_FEATURE stalls), so there is
//! no read-back. They are therefore hidden unless `CHARLOTTE_KRAKEN_LIGHTING=1`.

use charlotte_hid::{Filter, Handle};
use serde_json::{Value, json};

pub const VID: u16 = 0x1532;
pub const PID: u16 = 0x056d;

const R_ATTRS: u8 = 0x81;
const R_LAMP_REQ: u8 = 0x82;
const R_LAMP_RESP: u8 = 0x83;
const R_MULTI: u8 = 0x84;
const R_CONTROL: u8 = 0x86;
const ATTRS_LEN: usize = 23;
const LAMP_RESP_LEN: usize = 29;
const MULTI_SLOTS: usize = 8;
const UPDATE_COMPLETE: u8 = 1;

/// Minimal feature-report transport, so the logic is testable without hardware.
pub trait Transport {
    fn get(&mut self, buf: &mut [u8]) -> Result<usize, String>;
    fn put(&mut self, buf: &[u8]) -> Result<(), String>;
}

impl Transport for Handle {
    fn get(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        self.feature_read(buf).map_err(|e| e.to_string())
    }
    fn put(&mut self, buf: &[u8]) -> Result<(), String> {
        self.feature_write(buf)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Array {
    pub lamps: u16,
    pub width_um: u32,
    pub height_um: u32,
    pub depth_um: u32,
    pub kind: u32,
    pub min_update_us: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lamp {
    pub id: u16,
    pub update_latency_us: u32,
    pub programmable: bool,
}

fn u16le(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

pub fn kind_name(kind: u32) -> &'static str {
    match kind {
        1 => "Keyboard",
        2 => "Mouse",
        3 => "Game controller",
        4 => "Peripheral",
        5 => "Scene",
        6 => "Notification",
        7 => "Chassis",
        8 => "Wearable",
        9 => "Furniture",
        10 => "Art",
        11 => "Headset",
        12 => "Microphone",
        13 => "Speaker",
        _ => "Unknown",
    }
}

pub fn read_array(t: &mut (impl Transport + ?Sized)) -> Result<Array, String> {
    let mut b = [0u8; ATTRS_LEN];
    b[0] = R_ATTRS;
    let n = t.get(&mut b)?;
    if n < ATTRS_LEN || b[0] != R_ATTRS {
        return Err(format!(
            "short or wrong LampArray attributes report ({n} bytes)"
        ));
    }
    Ok(Array {
        lamps: u16le(&b, 1),
        width_um: u32le(&b, 3),
        height_um: u32le(&b, 7),
        depth_um: u32le(&b, 11),
        kind: u32le(&b, 15),
        min_update_us: u32le(&b, 19),
    })
}

pub fn read_lamp(t: &mut (impl Transport + ?Sized), id: u16) -> Result<Lamp, String> {
    let [lo, hi] = id.to_le_bytes();
    t.put(&[R_LAMP_REQ, lo, hi])?;
    let mut b = [0u8; LAMP_RESP_LEN];
    b[0] = R_LAMP_RESP;
    let n = t.get(&mut b)?;
    if n < LAMP_RESP_LEN || b[0] != R_LAMP_RESP {
        return Err(format!("short or wrong lamp attributes report ({n} bytes)"));
    }
    let got = u16le(&b, 1);
    if got != id {
        return Err(format!("asked for lamp {id}, device answered lamp {got}"));
    }
    Ok(Lamp {
        id: got,
        update_latency_us: u32le(&b, 15),
        programmable: b[27] != 0,
    })
}

pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// Build one LampMultiUpdate report setting `lamps` (at most 8) to `rgb`.
pub fn multi_update(lamps: &[u16], rgb: [u8; 3]) -> Result<Vec<u8>, String> {
    if lamps.is_empty() || lamps.len() > MULTI_SLOTS {
        return Err(format!("LampMultiUpdate takes 1..={MULTI_SLOTS} lamps"));
    }
    let mut out = vec![R_MULTI, UPDATE_COMPLETE, lamps.len() as u8];
    for slot in 0..MULTI_SLOTS {
        out.extend(lamps.get(slot).copied().unwrap_or(0).to_le_bytes());
    }
    for slot in 0..MULTI_SLOTS {
        if slot < lamps.len() {
            out.extend([rgb[0], rgb[1], rgb[2], 255]);
        } else {
            out.extend([0; 4]);
        }
    }
    Ok(out)
}

pub fn set_color(
    t: &mut (impl Transport + ?Sized),
    lamps: u16,
    rgb: [u8; 3],
) -> Result<(), String> {
    let ids: Vec<u16> = (0..lamps.min(MULTI_SLOTS as u16)).collect();
    // Take host control, then paint. Order matters: autonomous mode ignores updates.
    t.put(&[R_CONTROL, 0])?;
    t.put(&multi_update(&ids, rgb)?)
}

pub fn set_autonomous(t: &mut (impl Transport + ?Sized), on: bool) -> Result<(), String> {
    t.put(&[R_CONTROL, u8::from(on)])
}

fn err(code: &str, message: impl Into<String>) -> Value {
    json!({"error": {"code": code, "message": message.into()}})
}

pub struct Module {
    dev: Option<Box<dyn Transport>>,
    lighting: bool,
    array: Option<Array>,
    color: Option<String>,
    autonomous: Option<bool>,
    path: Option<String>,
}

impl Default for Module {
    fn default() -> Self {
        Self::new()
    }
}

impl Module {
    pub fn new() -> Self {
        let lighting = std::env::var("CHARLOTTE_KRAKEN_LIGHTING").is_ok_and(|v| v == "1");
        Self {
            dev: None,
            lighting,
            array: None,
            color: None,
            autonomous: None,
            path: None,
        }
    }

    #[doc(hidden)]
    pub fn with_transport(dev: Box<dyn Transport>, lighting: bool) -> Self {
        Self {
            dev: Some(dev),
            lighting,
            array: None,
            color: None,
            autonomous: None,
            path: None,
        }
    }

    fn find_node(&mut self) -> Result<String, Value> {
        if let Some(p) = &self.path {
            return Ok(p.clone());
        }
        let nodes = charlotte_hid::enumerate(&Filter {
            vid: Some(VID),
            pid: Some(PID),
            ..Filter::default()
        })
        .map_err(|e| err("busy", e.to_string()))?;
        // The LampArray feature reports live on the interface that declares them;
        // probe each node and keep the first that answers 0x81.
        for node in nodes {
            if let Ok(mut h) = charlotte_hid::open(&node.path)
                && read_array(&mut h).is_ok()
            {
                self.path = Some(node.path.clone());
                return Ok(node.path);
            }
        }
        Err(err("disconnected", "no Kraken LampArray interface found"))
    }

    fn ensure_open(&mut self) -> Result<(), Value> {
        if self.dev.is_none() {
            let path = self.find_node()?;
            let h = charlotte_hid::open(&path).map_err(|e| err("busy", e.to_string()))?;
            self.dev = Some(Box::new(h));
        }
        if self.array.is_none() {
            let t = self.dev.as_mut().expect("opened above");
            self.array = Some(read_array(&mut **t).map_err(|e| err("protocol", e))?);
        }
        Ok(())
    }

    fn settings(&self) -> Value {
        let mut s = json!({
            "device.kind": {"kind": "readout", "label": "Device kind"},
            "lamps.count": {"kind": "readout", "label": "Lamps"},
            "lamps.min_update": {"kind": "readout", "label": "Minimum update interval", "unit": "ms"},
        });
        let mut panels = vec![json!({"id":"device","label":"Device","order":1,
            "settings":["device.kind","lamps.count","lamps.min_update"]})];
        if self.lighting {
            s["lighting.color"] = json!({"kind":"color","label":"Colour (both ear cups)"});
            s["lighting.autonomous"] =
                json!({"kind":"toggle","label":"Device-driven lighting","default":true});
            panels.insert(
                0,
                json!({"id":"lighting","label":"Lighting","order":0,
                "settings":["lighting.color","lighting.autonomous"]}),
            );
        }
        json!({"settings": s, "panels": panels})
    }

    fn state(&self) -> Value {
        let mut st = serde_json::Map::new();
        if let Some(a) = &self.array {
            st.insert("device.kind".into(), json!(kind_name(a.kind)));
            st.insert("lamps.count".into(), json!(a.lamps));
            st.insert(
                "lamps.min_update".into(),
                json!(f64::from(a.min_update_us) / 1000.0),
            );
        }
        if self.lighting {
            if let Some(c) = &self.color {
                st.insert("lighting.color".into(), json!(c));
            }
            if let Some(a) = self.autonomous {
                st.insert("lighting.autonomous".into(), json!(a));
            }
        }
        Value::Object(st)
    }

    pub fn handle(&mut self, req: &Value) -> Value {
        match req["op"].as_str().unwrap_or("") {
            "hello" => json!({"ok":true,"name":"Razer Kraken","version":env!("CARGO_PKG_VERSION"),
                "os":["linux","windows"],"arch":["x86_64"],"requires":{"abi":1}}),
            "enumerate" => {
                if self.ensure_open().is_err() {
                    return json!({"devices": []});
                }
                let mut dev = json!({"id":"kraken","vendor":"Razer","model":"Kraken V4 X",
                    "pid":PID,"transport":"usb","class":"headset"});
                let extra = self.settings();
                dev["settings"] = extra["settings"].clone();
                dev["panels"] = extra["panels"].clone();
                json!({"devices":[dev]})
            }
            "open" => match self.ensure_open() {
                Ok(()) => json!({"ok":true,"id":"kraken"}),
                Err(e) => e,
            },
            "read" => match self.ensure_open() {
                Ok(()) => json!({"state": self.state()}),
                Err(e) => e,
            },
            "apply" => self.apply(req),
            "events" => json!({"timeout": true}),
            "shutdown" => json!({"ok":true}),
            other => err("unsupported", format!("unknown op {other:?}")),
        }
    }

    fn apply(&mut self, req: &Value) -> Value {
        if req["id"] != "kraken" {
            return err("disconnected", "unknown device id");
        }
        if let Err(e) = self.ensure_open() {
            return e;
        }
        let key = req["key"].as_str().unwrap_or("");
        if !self.lighting || !matches!(key, "lighting.color" | "lighting.autonomous") {
            return err("unsupported", format!("{key:?} is not a writable setting"));
        }
        let lamps = self.array.as_ref().map_or(0, |a| a.lamps);
        let t = self.dev.as_mut().expect("opened");
        let result = match key {
            "lighting.color" => match req["value"].as_str().and_then(parse_hex) {
                Some(rgb) => set_color(&mut **t, lamps, rgb).map(|()| {
                    let hex = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
                    self.color = Some(hex.clone());
                    self.autonomous = Some(false);
                    json!(hex)
                }),
                None => return err("rejected", "colour must be a #rrggbb string"),
            },
            _ => match req["value"].as_bool() {
                Some(on) => set_autonomous(&mut **t, on).map(|()| {
                    self.autonomous = Some(on);
                    json!(on)
                }),
                None => return err("rejected", "value must be a boolean"),
            },
        };
        match result {
            // The device cannot read these back; `actual` is what was sent.
            Ok(actual) => json!({"actual": actual, "state": self.state()}),
            Err(e) => err("busy", e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Clone, Default)]
    struct Fake {
        writes: Rc<RefCell<Vec<Vec<u8>>>>,
        selected: Rc<RefCell<u16>>,
    }

    impl Transport for Fake {
        fn get(&mut self, buf: &mut [u8]) -> Result<usize, String> {
            match buf[0] {
                // Bytes captured from a real Kraken V4 X.
                R_ATTRS => {
                    let r = hex("810200e022020010270000b0ad01000b000000204e0000");
                    buf[..r.len()].copy_from_slice(&r);
                    Ok(r.len())
                }
                R_LAMP_RESP => {
                    let id = *self.selected.borrow();
                    let mut r = hex("830000a861000050c3000010270000e803000001000000ffffffff0100");
                    r[1..3].copy_from_slice(&id.to_le_bytes());
                    buf[..r.len()].copy_from_slice(&r);
                    Ok(r.len())
                }
                _ => Err("Broken pipe".into()),
            }
        }
        fn put(&mut self, buf: &[u8]) -> Result<(), String> {
            if buf[0] == R_LAMP_REQ {
                *self.selected.borrow_mut() = u16le(buf, 1);
            }
            self.writes.borrow_mut().push(buf.to_vec());
            Ok(())
        }
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn decodes_the_captured_array_attributes() {
        let a = read_array(&mut Fake::default()).unwrap();
        assert_eq!(
            a,
            Array {
                lamps: 2,
                width_um: 140_000,
                height_um: 10_000,
                depth_um: 110_000,
                kind: 11,
                min_update_us: 20_000
            }
        );
        assert_eq!(kind_name(a.kind), "Headset");
    }

    #[test]
    fn decodes_lamp_attributes_and_checks_the_echoed_id() {
        let mut f = Fake::default();
        let l = read_lamp(&mut f, 1).unwrap();
        assert_eq!(
            l,
            Lamp {
                id: 1,
                update_latency_us: 1000,
                programmable: true
            }
        );
    }

    #[test]
    fn multi_update_layout_matches_the_descriptor() {
        let r = multi_update(&[0, 1], [1, 2, 3]).unwrap();
        assert_eq!(r.len(), 51);
        assert_eq!(&r[..3], &[0x84, 1, 2]);
        assert_eq!(&r[3..7], &[0, 0, 1, 0]);
        assert_eq!(&r[19..27], &[1, 2, 3, 255, 1, 2, 3, 255]);
        assert!(r[27..].iter().all(|b| *b == 0));
        assert!(multi_update(&[], [0; 3]).is_err());
    }

    #[test]
    fn parses_colours_strictly() {
        assert_eq!(parse_hex("#0a0B0c"), Some([10, 11, 12]));
        for bad in ["0a0b0c", "#12345", "#gg0000", "#1234567", ""] {
            assert_eq!(parse_hex(bad), None, "{bad}");
        }
    }

    #[test]
    fn writes_are_hidden_unless_lighting_is_enabled() {
        let mut m = Module::with_transport(Box::new(Fake::default()), false);
        let e = m.handle(&json!({"op":"enumerate"}));
        assert!(e["devices"][0]["settings"].get("lighting.color").is_none());
        let r =
            m.handle(&json!({"op":"apply","id":"kraken","key":"lighting.color","value":"#ff0000"}));
        assert_eq!(r["error"]["code"], "unsupported");
    }

    #[test]
    fn colour_takes_host_control_then_paints_and_rejects_bad_input() {
        let f = Fake::default();
        let writes = f.writes.clone();
        let mut m = Module::with_transport(Box::new(f), true);
        let r =
            m.handle(&json!({"op":"apply","id":"kraken","key":"lighting.color","value":"#00ff00"}));
        assert_eq!(r["actual"], "#00ff00");
        let w = writes.borrow();
        assert_eq!(w[0], vec![0x86, 0]);
        assert_eq!(w[1][0], 0x84);
        drop(w);
        let bad =
            m.handle(&json!({"op":"apply","id":"kraken","key":"lighting.color","value":"green"}));
        assert_eq!(bad["error"]["code"], "rejected");
        assert_eq!(
            writes.borrow().len(),
            2,
            "a rejected value must not reach the device"
        );
        let off =
            m.handle(&json!({"op":"apply","id":"kraken","key":"lighting.autonomous","value":true}));
        assert_eq!(off["actual"], true);
        assert_eq!(writes.borrow().last().unwrap(), &vec![0x86, 1]);
    }

    #[test]
    fn read_reports_device_facts() {
        let mut m = Module::with_transport(Box::new(Fake::default()), false);
        let r = m.handle(&json!({"op":"read","id":"kraken"}));
        assert_eq!(r["state"]["device.kind"], "Headset");
        assert_eq!(r["state"]["lamps.count"], 2);
        assert_eq!(r["state"]["lamps.min_update"], 20.0);
    }
}
