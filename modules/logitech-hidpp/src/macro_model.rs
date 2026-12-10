//! Structured macros for the GUI editor.
//!
//! The editor works on a small JSON object per macro slot:
//!
//! ```json
//! {"mode": "repeat", "count": 5, "interval_ms": 100, "hold_ms": 20,
//!  "name": "Spam F12",
//!  "steps": [{"type": "tap", "keys": "f12"}, {"type": "delay", "ms": 30}]}
//! ```
//!
//! * `mode`: `once`, `repeat`, `while_pressed`, `toggle` or `hold_release`.
//! * `count` (repeat), `interval_ms` (repeat, while_pressed, toggle) and
//!   `hold_ms` (how long chords stay down; 20 ms by default) are optional
//!   where they do not apply.
//! * Steps are `tap` (`keys` such as `a+b`, optional `hold_ms`), `down` and
//!   `up` (one `key`) and `delay` (`ms`).
//!
//! [`to_script`] turns that object into the script text [`crate::script`]
//! compiles, so the structured form can never express anything the verified
//! compiler would refuse. The mouse stores only the compiled ops, which cannot
//! say "repeat 5 with a 100 ms interval" after unrolling, so the object the
//! user saved is kept in a small side file and shown again only while it still
//! compiles to exactly the ops on the device. Otherwise the editor shows what
//! the device holds, decoded by [`from_ops`].

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use charlotte_hidpp::features::onboard::MacroOp;
use serde_json::{Map, Value as JsonValue, json};

use crate::script;

/// How long a chord stays down unless the macro says otherwise.
const DEFAULT_HOLD_MS: u64 = 20;
const MAX_MS: u64 = 65_535;
const MAX_COUNT: u64 = 1_000;
const MAX_NAME_CHARS: usize = 32;
/// Time the mouse adds to every run of a repeating macro, on top of the
/// interval. Measured on a G502 HERO: `interval 150ms` produced 153 ms between
/// presses and `interval 200ms` produced 203 ms.
const DEVICE_OVERHEAD_MS: u64 = 3;

/// Modes the editor offers, with the fields each one uses.
pub fn modes() -> JsonValue {
    json!([
        {"value": "once", "label": "Run once", "fields": ["hold_ms"]},
        {"value": "repeat", "label": "Repeat N times",
         "fields": ["count", "interval_ms", "hold_ms"]},
        {"value": "while_pressed", "label": "Repeat while held",
         "fields": ["interval_ms", "hold_ms"]},
        {"value": "toggle", "label": "Toggle on / off",
         "fields": ["interval_ms", "hold_ms"]},
        {"value": "hold_release", "label": "Hold until released", "fields": []},
    ])
}

/// Step kinds the editor offers, with the fields each one uses.
pub fn step_kinds() -> JsonValue {
    let mut kinds = vec![
        json!({"value": "tap", "label": "Tap keys", "fields": ["keys", "hold_ms"]}),
        json!({"value": "down", "label": "Press key", "fields": ["keys"]}),
        json!({"value": "up", "label": "Release key", "fields": ["keys"]}),
    ];
    // Mouse steps are offered only for buttons whose opcodes were verified.
    if !script::macro_mouse_buttons().is_empty() {
        kinds.push(json!({"value": "click", "label": "Click mouse button", "fields": ["button"]}));
        kinds.push(
            json!({"value": "mouse_down", "label": "Press mouse button", "fields": ["button"]}),
        );
        kinds.push(
            json!({"value": "mouse_up", "label": "Release mouse button", "fields": ["button"]}),
        );
    }
    kinds.push(json!({"value": "delay", "label": "Wait", "fields": ["ms"]}));
    JsonValue::Array(kinds)
}

/// Mouse buttons a step may name, and which of them this build can store.
pub fn mouse_buttons() -> JsonValue {
    json!(script::macro_mouse_buttons())
}

/// Numeric limits the editor enforces before sending.
pub fn limits() -> JsonValue {
    json!({
        "min_ms": 1,
        "max_ms": MAX_MS,
        "max_count": MAX_COUNT,
        "max_name": MAX_NAME_CHARS,
        "default_hold_ms": DEFAULT_HOLD_MS,
        "device_overhead_ms": DEVICE_OVERHEAD_MS,
    })
}

fn text<'a>(object: &'a Map<String, JsonValue>, key: &str) -> Option<&'a str> {
    object.get(key).and_then(JsonValue::as_str)
}

/// A millisecond field: absent, `null` and `0` mean "not set".
fn optional_ms(object: &Map<String, JsonValue>, key: &str) -> Result<Option<u64>, String> {
    match object.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(value) => match value.as_u64() {
            Some(0) => Ok(None),
            Some(ms) if ms <= MAX_MS => Ok(Some(ms)),
            _ => Err(format!(
                "`{key}` must be a whole number of milliseconds, 1 to {MAX_MS}"
            )),
        },
    }
}

fn required_ms(object: &Map<String, JsonValue>, key: &str) -> Result<u64, String> {
    optional_ms(object, key)?.ok_or_else(|| format!("`{key}` is required (1 to {MAX_MS} ms)"))
}

/// Key names joined with `+`, each checked against the compiler's key table so
/// no text can slip script syntax (`;`, `{`, `}`) through.
fn clean_keys(raw: &str, single: bool) -> Result<String, String> {
    let mut names = Vec::new();
    for name in raw.split('+') {
        let name = name.trim().to_ascii_lowercase();
        if name.is_empty() {
            return Err("a key name is missing".to_owned());
        }
        names.push(name);
    }
    let joined = names.join("+");
    script::check_keys(&joined, single)?;
    Ok(joined)
}

fn step_keys(object: &Map<String, JsonValue>, single: bool) -> Result<String, String> {
    let raw = text(object, "keys")
        .or_else(|| text(object, "key"))
        .ok_or_else(|| "needs `keys`".to_owned())?;
    clean_keys(raw, single)
}

fn steps_text(steps: &[JsonValue], base_hold: u64) -> Result<String, String> {
    let mut parts: Vec<String> = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        let number = index + 1;
        let fail = |message: String| format!("step {number}: {message}");
        let object = step
            .as_object()
            .ok_or_else(|| fail("must be an object".to_owned()))?;
        match text(object, "type") {
            Some("tap") => {
                let keys = step_keys(object, false).map_err(fail)?;
                match optional_ms(object, "hold_ms").map_err(fail)? {
                    Some(hold) => {
                        parts.push(format!("hold {hold}ms"));
                        parts.push(keys);
                        parts.push(format!("hold {base_hold}ms"));
                    }
                    None => parts.push(keys),
                }
            }
            Some("down") => parts.push(format!("down:{}", step_keys(object, true).map_err(fail)?)),
            Some("up") => parts.push(format!("up:{}", step_keys(object, true).map_err(fail)?)),
            Some(kind @ ("click" | "mouse_down" | "mouse_up")) => {
                let button = text(object, "button")
                    .ok_or_else(|| fail("needs a `button`".to_owned()))?
                    .trim()
                    .to_ascii_lowercase();
                if !["left", "right", "middle", "back", "forward"].contains(&button.as_str()) {
                    return Err(fail(format!(
                        "unknown mouse button {button:?} (use left, right, middle, back or forward)"
                    )));
                }
                let form = match kind {
                    "click" => "click",
                    "mouse_down" => "mousedown",
                    _ => "mouseup",
                };
                parts.push(format!("{form}:{button}"));
            }
            Some("delay") => {
                parts.push(format!(
                    "delay {}",
                    required_ms(object, "ms").map_err(fail)?
                ));
            }
            Some(other) => return Err(fail(format!("unknown step type {other:?}"))),
            None => return Err(fail("needs a `type`".to_owned())),
        }
    }
    Ok(parts.join("; "))
}

/// Compile a structured macro to script text. Errors are written for the
/// person editing the macro.
pub fn to_script(value: &JsonValue) -> Result<String, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "a macro must be an object or script text".to_owned())?;
    let mode = match object.get("mode") {
        None | Some(JsonValue::Null) => "once",
        Some(JsonValue::String(mode)) => mode.as_str(),
        Some(_) => return Err("`mode` must be text".to_owned()),
    };
    if let Some(name) = object.get("name") {
        match name {
            JsonValue::Null => {}
            JsonValue::String(name) if name.chars().count() <= MAX_NAME_CHARS => {}
            _ => {
                return Err(format!(
                    "`name` must be text up to {MAX_NAME_CHARS} characters"
                ));
            }
        }
    }
    let hold = optional_ms(object, "hold_ms")?;
    let interval = optional_ms(object, "interval_ms")?;
    let steps = object
        .get("steps")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| "a macro needs a `steps` list".to_owned())?;
    if steps.is_empty() {
        return Err("add at least one step".to_owned());
    }

    if mode == "hold_release" {
        let [step] = steps.as_slice() else {
            return Err(
                "\"Hold until released\" takes one step: the keys to hold while the button is down"
                    .to_owned(),
            );
        };
        let object = step
            .as_object()
            .ok_or_else(|| "step 1: must be an object".to_owned())?;
        if !matches!(text(object, "type"), Some("tap" | "down")) {
            return Err("step 1: use a key step for \"Hold until released\"".to_owned());
        }
        let keys = step_keys(object, false).map_err(|error| format!("step 1: {error}"))?;
        return Ok(format!("hold {keys} until release"));
    }

    let body = steps_text(steps, hold.unwrap_or(DEFAULT_HOLD_MS))?;
    let options = {
        let mut options = String::new();
        if let Some(interval) = interval {
            options.push_str(&format!(" interval {interval}ms"));
        }
        if let Some(hold) = hold {
            options.push_str(&format!(" hold {hold}ms"));
        }
        options
    };
    match mode {
        "once" => Ok(match hold {
            Some(hold) => format!("hold {hold}ms; {body}"),
            None => body,
        }),
        "repeat" => {
            let count = object
                .get("count")
                .and_then(JsonValue::as_u64)
                .filter(|count| (1..=MAX_COUNT).contains(count))
                .ok_or_else(|| format!("`count` must be a whole number from 1 to {MAX_COUNT}"))?;
            Ok(format!("repeat {count}{options} {{ {body} }}"))
        }
        "while_pressed" => Ok(format!("while pressed{options} {{ {body} }}")),
        "toggle" => Ok(format!("toggle{options} {{ {body} }}")),
        other => Err(format!("unknown mode {other:?}")),
    }
}

fn steps_from(body: &[MacroOp]) -> Option<Vec<JsonValue>> {
    let mut steps = Vec::new();
    let mut at = 0;
    while at < body.len() {
        let mut keys: Vec<script::Press> = Vec::new();
        let mut end = at;
        while let Some(MacroOp::KeyDown { modifiers, key }) = body.get(end) {
            keys.push((*modifiers, *key));
            end += 1;
        }
        if !keys.is_empty()
            && let Some(MacroOp::Delay(hold)) = body.get(end)
        {
            let after = end + 1;
            let ups = body.get(after..after + keys.len());
            let expected: Vec<MacroOp> = keys
                .iter()
                .rev()
                .map(|(modifiers, key)| MacroOp::KeyUp {
                    modifiers: *modifiers,
                    key: *key,
                })
                .collect();
            let names = keys
                .iter()
                .map(|press| script::press_name(*press))
                .collect::<Vec<_>>()
                .join("+");
            // Only fold when the text would compile back to the same presses.
            if ups == Some(expected.as_slice())
                && script::parse_presses(&names).as_ref() == Ok(&keys)
            {
                let mut step = json!({"type": "tap", "keys": names});
                if u64::from(*hold) != DEFAULT_HOLD_MS {
                    step["hold_ms"] = json!(hold);
                }
                steps.push(step);
                at = after + keys.len();
                continue;
            }
        }
        if let (
            Some(MacroOp::MouseDown(mask)),
            Some(MacroOp::Delay(hold)),
            Some(MacroOp::MouseUp(up)),
        ) = (body.get(at), body.get(at + 1), body.get(at + 2))
            && mask == up
            && u64::from(*hold) == DEFAULT_HOLD_MS
            && let Some(name) = script::mouse_label(*mask)
        {
            steps.push(json!({"type": "click", "button": name}));
            at += 3;
            continue;
        }
        steps.push(match body[at] {
            MacroOp::MouseDown(mask) => {
                json!({"type": "mouse_down", "button": script::mouse_label(mask)?})
            }
            MacroOp::MouseUp(mask) => {
                json!({"type": "mouse_up", "button": script::mouse_label(mask)?})
            }
            MacroOp::Delay(ms) => json!({"type": "delay", "ms": ms}),
            MacroOp::KeyDown { modifiers, key } => {
                json!({"type": "down", "keys": script::press_name((modifiers, key))})
            }
            MacroOp::KeyUp { modifiers, key } => {
                json!({"type": "up", "keys": script::press_name((modifiers, key))})
            }
            _ => return None,
        });
        at += 1;
    }
    Some(steps)
}

/// Describe device ops as a structured macro; `None` for anything the editor
/// cannot show faithfully (modifier bytes, unknown opcodes, loose control ops).
pub fn from_ops(ops: &[MacroOp]) -> Option<JsonValue> {
    let (mode, steps) = match ops.split_last() {
        Some((MacroOp::RepeatWhilePressed, body)) => ("while_pressed", steps_from(body)?),
        Some((MacroOp::RepeatUntilCancelled, body)) => ("toggle", steps_from(body)?),
        _ => {
            if let Some(at) = ops.iter().position(|op| *op == MacroOp::WaitRelease) {
                let keys: Vec<script::Press> = ops[..at]
                    .iter()
                    .map(|op| match op {
                        MacroOp::KeyDown { modifiers, key } => Some((*modifiers, *key)),
                        _ => None,
                    })
                    .collect::<Option<_>>()?;
                let ups: Vec<script::Press> = ops[at + 1..]
                    .iter()
                    .map(|op| match op {
                        MacroOp::KeyUp { modifiers, key } => Some((*modifiers, *key)),
                        _ => None,
                    })
                    .collect::<Option<_>>()?;
                let reversed: Vec<script::Press> = keys.iter().rev().copied().collect();
                if keys.is_empty() || ups != reversed {
                    return None;
                }
                let names: Vec<String> = keys.into_iter().map(script::press_name).collect();
                (
                    "hold_release",
                    vec![json!({"type": "tap", "keys": names.join("+")})],
                )
            } else {
                ("once", steps_from(ops)?)
            }
        }
    };
    let mut value = json!({"mode": mode, "steps": steps});
    if let Some(text) = script::format_script(ops) {
        value["script"] = json!(text);
    }
    Some(value)
}

/// What the editor shows for a slot that has never been written.
pub fn empty() -> JsonValue {
    json!({"mode": "once", "steps": [], "script": ""})
}

/// What the editor shows when the device holds a macro it cannot decode.
pub fn unreadable() -> JsonValue {
    json!({
        "mode": "once",
        "steps": [],
        "script": "(unreadable macro)",
        "unreadable": true,
    })
}

/// Combine the device's ops with the object last saved for the slot. The saved
/// object wins only while it still compiles to exactly `ops`.
pub fn describe(ops: &[MacroOp], saved: Option<&JsonValue>) -> JsonValue {
    if let Some(saved) = saved
        && let Ok(text) = to_script(saved)
        && script::parse_script(&text).is_ok_and(|compiled| compiled == ops)
    {
        let mut value = saved.clone();
        value["script"] = json!(text);
        return value;
    }
    from_ops(ops).unwrap_or_else(unreadable)
}

/// True when the sector at `offset` of a directory points a profile into the
/// macro sectors `base..base + slots`. Entries are four bytes each, ending at
/// the first `0xff 0xff` entry; a zero first byte means "profile in flash".
pub fn directory_points_into(directory: &[u8], base: u8, slots: u8) -> bool {
    for entry in directory.as_chunks::<4>().0 {
        if entry[0] == 0xff && entry[1] == 0xff {
            break;
        }
        if entry[0] == 0 && (base..base.saturating_add(slots)).contains(&entry[1]) {
            return true;
        }
    }
    false
}

/// True when a macro sector holds a real macro (valid CRC, not empty) that the
/// side file does not account for, so overwriting it would destroy something
/// this app did not write.
pub fn foreign_macro(sector: &[u8], saved: Option<&JsonValue>) -> bool {
    use charlotte_hidpp::features::onboard;
    if !onboard::sector_crc_ok(sector) || sector.first() == Some(&0xff) {
        return false;
    }
    let Ok(ops) = onboard::decode_macro(sector) else {
        // Valid CRC but ops this code cannot read: certainly not ours.
        return true;
    };
    if ops.is_empty() {
        return false;
    }
    let ours = saved
        .and_then(|saved| to_script(saved).ok())
        .and_then(|text| script::parse_script(&text).ok())
        .is_some_and(|compiled| compiled == ops);
    !ours
}

/// Side file holding the structured macros the user saved, by slot.
pub struct Store {
    path: Option<PathBuf>,
}

impl Store {
    /// `$CHARLOTTE_DATA_DIR`, else `$XDG_DATA_HOME/charlotte`, else
    /// `~/.local/share/charlotte`, plus `module-data/logitech-hidpp/macros.json`.
    pub fn open() -> Self {
        let base = std::env::var_os("CHARLOTTE_DATA_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("XDG_DATA_HOME").map(|dir| PathBuf::from(dir).join("charlotte"))
            })
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| PathBuf::from(home).join(".local/share/charlotte"))
            });
        Self {
            path: base.map(|base| base.join("module-data/logitech-hidpp/macros.json")),
        }
    }

    /// Keep a copy of a sector about to be overwritten, next to the side file.
    /// The name carries the sector number and a checksum, so the same content
    /// is never saved twice.
    pub fn dump_sector(&self, sector: u8, data: &[u8]) -> Result<PathBuf, String> {
        let base = self
            .path
            .as_ref()
            .and_then(|path| path.parent())
            .ok_or_else(|| "no data directory".to_owned())?;
        let dir = base.join("macro-backups");
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let crc = charlotte_hidpp::features::onboard::crc16_ccitt(data);
        let path = dir.join(format!("sector-{sector}-{crc:04x}.bin"));
        if !path.exists() {
            let temp = path.with_extension("bin.tmp");
            fs::write(&temp, data).map_err(|error| error.to_string())?;
            fs::rename(&temp, &path).map_err(|error| error.to_string())?;
        }
        Ok(path)
    }

    #[cfg(test)]
    pub fn at(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    pub fn load(&self) -> BTreeMap<String, JsonValue> {
        self.path
            .as_ref()
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    /// Best effort: a failure only costs the editor its repeat count after a
    /// restart, so it is logged and otherwise ignored.
    pub fn save(&self, saved: &BTreeMap<String, JsonValue>) {
        let Some(path) = &self.path else {
            return;
        };
        let result = (|| -> std::io::Result<()> {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let temp = path.with_extension("json.tmp");
            fs::write(&temp, serde_json::to_vec_pretty(saved)?)?;
            fs::rename(temp, path)
        })();
        if let Err(error) = result {
            eprintln!("logitech-hidpp: could not save macro details: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compile(value: JsonValue) -> Vec<MacroOp> {
        script::parse_script(&to_script(&value).unwrap()).unwrap()
    }

    #[test]
    fn limits_declare_the_timing_numbers_the_editor_shows() {
        let limits = limits();
        assert_eq!(limits["min_ms"], 1);
        assert_eq!(limits["default_hold_ms"], 20);
        assert_eq!(limits["device_overhead_ms"], 3);
    }

    #[test]
    fn a_one_millisecond_hold_and_a_five_millisecond_interval_compile() {
        // The shortest settings: a 1 ms click every 5 ms, in each looping mode.
        let click = json!({"type": "click", "button": "left"});
        for mode in ["while_pressed", "toggle", "repeat"] {
            let value = json!({
                "mode": mode, "count": 3, "interval_ms": 5, "hold_ms": 1, "steps": [click],
            });
            let script = to_script(&value).unwrap();
            assert!(script.contains("interval 5ms hold 1ms"), "{script}");
            let ops = script::parse_script(&script).unwrap();
            // The click is held for exactly 1 ms, and the rest of the 5 ms is padding.
            assert!(ops.contains(&MacroOp::Delay(1)), "{ops:?}");
        }
        // Even tighter: the interval equal to the body is accepted (no padding).
        let value = json!({"mode": "while_pressed", "interval_ms": 1, "hold_ms": 1,
                           "steps": [click]});
        assert!(script::parse_script(&to_script(&value).unwrap()).is_ok());
    }

    #[test]
    fn a_click_is_held_for_the_hold_time_field() {
        let click = json!({"type": "click", "button": "right"});
        let ops = compile(json!({
            "mode": "toggle", "interval_ms": 40, "hold_ms": 7, "steps": [click],
        }));
        let at = ops
            .iter()
            .position(|op| matches!(op, MacroOp::MouseDown(_)))
            .unwrap();
        assert_eq!(ops[at + 1], MacroOp::Delay(7), "{ops:?}");
        assert!(matches!(ops[at + 2], MacroOp::MouseUp(_)));
        // Without the field the click uses the default hold.
        let ops = compile(json!({"mode": "toggle", "interval_ms": 40, "steps": [click]}));
        let at = ops
            .iter()
            .position(|op| matches!(op, MacroOp::MouseDown(_)))
            .unwrap();
        assert_eq!(ops[at + 1], MacroOp::Delay(DEFAULT_HOLD_MS as u16));
    }

    #[test]
    fn an_interval_below_the_steps_is_still_refused() {
        // 20 ms hold (the default) cannot fit in a 10 ms interval.
        let click = json!({"type": "click", "button": "left"});
        let value = json!({"mode": "while_pressed", "interval_ms": 10, "steps": [click]});
        let error = script::parse_script(&to_script(&value).unwrap()).unwrap_err();
        assert!(
            error.contains("takes 20 ms") && error.contains("interval is 10 ms"),
            "{error}"
        );
        // A 1 ms hold in a 5 ms interval fits; 6 ms of body in 5 ms does not.
        let wait = json!({"type": "delay", "ms": 5});
        let value = json!({"mode": "while_pressed", "interval_ms": 5, "hold_ms": 1,
                           "steps": [click, wait]});
        assert!(script::parse_script(&to_script(&value).unwrap()).is_err());
    }

    #[test]
    fn modes_compile_to_the_verified_script_forms() {
        let tap = json!({"type": "tap", "keys": "f16"});
        assert_eq!(
            to_script(&json!({"mode": "repeat", "count": 5, "interval_ms": 100, "steps": [tap]}))
                .unwrap(),
            "repeat 5 interval 100ms { f16 }"
        );
        let tap = json!({"type": "tap", "keys": "f13"});
        assert_eq!(
            to_script(&json!({"mode": "while_pressed", "interval_ms": 150, "steps": [tap]}))
                .unwrap(),
            "while pressed interval 150ms { f13 }"
        );
        let tap = json!({"type": "tap", "keys": "f15"});
        assert_eq!(
            to_script(
                &json!({"mode": "toggle", "interval_ms": 200, "hold_ms": 10, "steps": [tap]})
            )
            .unwrap(),
            "toggle interval 200ms hold 10ms { f15 }"
        );
        let tap = json!({"type": "tap", "keys": "f14"});
        assert_eq!(
            to_script(&json!({"mode": "hold_release", "steps": [tap]})).unwrap(),
            "hold f14 until release"
        );
        let steps = json!([
            {"type": "tap", "keys": "a+b"},
            {"type": "delay", "ms": 30},
            {"type": "down", "keys": "x"},
            {"type": "up", "keys": "x"},
        ]);
        assert_eq!(
            to_script(&json!({"mode": "once", "steps": steps})).unwrap(),
            "a+b; delay 30; down:x; up:x"
        );
    }

    #[test]
    fn per_step_hold_restores_the_base_hold() {
        let steps = json!([
            {"type": "tap", "keys": "a", "hold_ms": 80},
            {"type": "tap", "keys": "b"},
        ]);
        let ops = compile(json!({"mode": "once", "steps": steps}));
        let delays: Vec<u16> = ops
            .iter()
            .filter_map(|op| match op {
                MacroOp::Delay(ms) => Some(*ms),
                _ => None,
            })
            .collect();
        assert_eq!(delays, vec![80, 20]);
    }

    #[test]
    fn bad_input_is_refused_with_a_reason() {
        let tap = json!({"type": "tap", "keys": "a"});
        for (value, needle) in [
            (json!("a"), "object"),
            (json!({"mode": "once", "steps": []}), "at least one step"),
            (
                json!({"mode": "spin", "steps": [tap.clone()]}),
                "unknown mode",
            ),
            (json!({"mode": "repeat", "steps": [tap.clone()]}), "count"),
            (
                json!({"mode": "repeat", "count": 5000, "steps": [tap.clone()]}),
                "count",
            ),
            (
                json!({"mode": "once", "steps": [{"type": "delay", "ms": 70000}]}),
                "step 1",
            ),
            (
                json!({"mode": "once", "steps": [{"type": "tap", "keys": "a; toggle { b }"}]}),
                "unknown key",
            ),
            (
                json!({"mode": "once", "steps": [{"type": "down", "keys": "a+b"}]}),
                "takes one key",
            ),
            (
                json!({"mode": "hold_release", "steps": [tap.clone(), tap.clone()]}),
                "one step",
            ),
            (
                json!({"mode": "once", "name": "x".repeat(40), "steps": [tap.clone()]}),
                "name",
            ),
        ] {
            let error = to_script(&value).unwrap_err();
            assert!(error.contains(needle), "{value}: {error}");
        }
        // The compiler's own rules still apply: a repeating body needs a delay.
        let loose = json!([{"type": "down", "keys": "a"}, {"type": "up", "keys": "a"}]);
        let script = to_script(&json!({"mode": "while_pressed", "steps": loose})).unwrap();
        assert!(script::parse_script(&script).is_err());
    }

    #[test]
    fn device_ops_decode_back_to_steps() {
        let value = describe(
            &compile(json!({
                "mode": "once",
                "steps": [{"type": "tap", "keys": "a+b", "hold_ms": 50}, {"type": "delay", "ms": 30}],
            })),
            None,
        );
        assert_eq!(value["mode"], "once");
        assert_eq!(
            value["steps"],
            json!([{"type": "tap", "keys": "a+b", "hold_ms": 50}, {"type": "delay", "ms": 30}])
        );

        let toggle = describe(
            &compile(json!({
                "mode": "toggle", "interval_ms": 200,
                "steps": [{"type": "tap", "keys": "f15"}],
            })),
            None,
        );
        assert_eq!(toggle["mode"], "toggle");
        assert_eq!(
            toggle["steps"],
            json!([{"type": "tap", "keys": "f15"}, {"type": "delay", "ms": 180}])
        );

        let held = describe(
            &compile(
                json!({"mode": "hold_release", "steps": [{"type": "tap", "keys": "f13+f14"}]}),
            ),
            None,
        );
        assert_eq!(held["mode"], "hold_release");
        assert_eq!(held["steps"], json!([{"type": "tap", "keys": "f13+f14"}]));
    }

    #[test]
    fn saved_structure_is_shown_only_while_it_matches_the_device() {
        let saved = json!({
            "mode": "repeat", "count": 3, "interval_ms": 100, "name": "Triple",
            "steps": [{"type": "tap", "keys": "f16"}],
        });
        let ops = compile(saved.clone());
        let shown = describe(&ops, Some(&saved));
        assert_eq!(shown["mode"], "repeat");
        assert_eq!(shown["count"], 3);
        assert_eq!(shown["name"], "Triple");
        assert_eq!(shown["script"], "repeat 3 interval 100ms { f16 }");

        // Someone else rewrote the slot: fall back to what the device holds.
        let other = compile(json!({"mode": "once", "steps": [{"type": "tap", "keys": "a"}]}));
        let shown = describe(&other, Some(&saved));
        assert_eq!(shown["mode"], "once");
        assert!(shown.get("name").is_none());
    }

    #[test]
    fn undecodable_ops_are_marked_unreadable() {
        let ops = [MacroOp::MouseDown(0x0003)];
        let shown = describe(&ops, None);
        assert_eq!(shown["unreadable"], true);
        assert_eq!(shown["steps"], json!([]));
    }

    #[test]
    fn store_round_trips_and_ignores_a_missing_file() {
        let dir = std::env::temp_dir().join(format!("charlotte-macros-{}", std::process::id()));
        let store = Store::at(dir.join("nested/macros.json"));
        assert!(store.load().is_empty());
        let mut saved = BTreeMap::new();
        saved.insert("1".to_owned(), json!({"mode": "once", "steps": []}));
        store.save(&saved);
        assert_eq!(store.load(), saved);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn mouse_steps_compile_or_are_refused_clearly() {
        for kind in ["click", "mouse_down", "mouse_up"] {
            let value = json!({"mode": "once", "steps": [{"type": kind, "button": "left"}]});
            let script_text = to_script(&value).unwrap();
            assert!(script_text.ends_with(":left"), "{script_text}");
            let compiled = script::parse_script(&script_text);
            if script::VERIFIED_MOUSE_BUTTONS.contains(&"left") {
                // A lone press leaves the button held, which is refused.
                assert_eq!(compiled.is_ok(), kind != "mouse_down", "{kind}");
            } else {
                assert!(compiled.unwrap_err().contains("not been verified"));
            }
        }
        let bad = json!({"mode": "once", "steps": [{"type": "click", "button": "x; toggle {a}"}]});
        assert!(
            to_script(&bad)
                .unwrap_err()
                .contains("unknown mouse button")
        );
        let none = json!({"mode": "once", "steps": [{"type": "click"}]});
        assert!(to_script(&none).unwrap_err().contains("button"));
    }

    #[test]
    fn ctrl_and_shift_steps_compile_and_others_are_refused() {
        let ok = |step: JsonValue| to_script(&json!({"mode": "once", "steps": [step]}));
        assert_eq!(
            ok(json!({"type": "tap", "keys": "ctrl+c"})).unwrap(),
            "ctrl+c"
        );
        assert_eq!(
            ok(json!({"type": "down", "keys": "shift"})).unwrap(),
            "down:shift"
        );
        for step in [
            json!({"type": "tap", "keys": "alt+tab"}),
            json!({"type": "down", "keys": "super"}),
            json!({"type": "up", "keys": "rctrl"}),
        ] {
            let error = ok(step).unwrap_err();
            assert!(error.contains("not verified on this device yet"), "{error}");
        }
    }

    #[test]
    fn ctrl_chords_decode_back_to_the_same_step() {
        let ops = compile(json!({
            "mode": "once",
            "steps": [{"type": "tap", "keys": "ctrl+shift+a"}, {"type": "down", "keys": "ctrl"},
                      {"type": "up", "keys": "ctrl"}],
        }));
        let steps = from_ops(&ops).unwrap()["steps"].clone();
        assert_eq!(
            steps,
            json!([
                {"type": "tap", "keys": "ctrl+shift+a"},
                {"type": "down", "keys": "ctrl"},
                {"type": "up", "keys": "ctrl"},
            ])
        );
    }

    #[test]
    fn mouse_ops_decode_to_click_steps() {
        let ops = [
            MacroOp::MouseDown(0x0002),
            MacroOp::Delay(20),
            MacroOp::MouseUp(0x0002),
            MacroOp::MouseDown(0x0004),
        ];
        let steps = from_ops(&ops).unwrap()["steps"].clone();
        assert_eq!(
            steps,
            json!([
                {"type": "click", "button": "right"},
                {"type": "mouse_down", "button": "middle"},
            ])
        );
    }

    fn sealed(ops: &[MacroOp]) -> Vec<u8> {
        charlotte_hidpp::features::onboard::macro_sector(ops, 256).unwrap()
    }

    #[test]
    fn foreign_macros_are_recognised_by_the_side_file() {
        let ours = json!({"mode": "once", "steps": [{"type": "tap", "keys": "a"}]});
        let ops = compile(ours.clone());
        let sector = sealed(&ops);
        assert!(!foreign_macro(&sector, Some(&ours)), "saved and matching");
        assert!(foreign_macro(&sector, None), "no record of writing it");
        let other = json!({"mode": "once", "steps": [{"type": "tap", "keys": "b"}]});
        assert!(foreign_macro(&sector, Some(&other)), "record is stale");
        // Blank, empty and corrupt sectors have nothing worth keeping.
        assert!(!foreign_macro(&[0xff; 256], None));
        assert!(!foreign_macro(&sealed(&[]), None));
        let mut broken = sector.clone();
        broken[3] ^= 1;
        assert!(!foreign_macro(&broken, None), "bad CRC");
        // Valid CRC, opcode this code cannot read.
        let mut odd = vec![0xffu8; 256];
        odd[0] = 0x77;
        charlotte_hidpp::features::onboard::seal_sector(&mut odd);
        assert!(foreign_macro(&odd, Some(&ours)));
    }

    #[test]
    fn the_profile_directory_is_checked_against_the_macro_sectors() {
        let mut directory = vec![0xffu8; 256];
        for (at, sector) in [1u8, 2, 3].iter().enumerate() {
            directory[at * 4..at * 4 + 4].copy_from_slice(&[0, *sector, 1, 0]);
        }
        directory[12..16].copy_from_slice(&[0xff, 0xff, 0, 0]);
        assert!(!directory_points_into(&directory, 6, 4));
        directory[8..12].copy_from_slice(&[0, 7, 1, 0]);
        assert!(directory_points_into(&directory, 6, 4));
        // A ROM profile (high byte set) does not count; nor does anything past the end.
        directory[8..12].copy_from_slice(&[1, 7, 1, 0]);
        assert!(!directory_points_into(&directory, 6, 4));
        directory[16..20].copy_from_slice(&[0, 8, 1, 0]);
        assert!(!directory_points_into(&directory, 6, 4));
    }

    #[test]
    fn old_sectors_are_dumped_once_per_content() {
        let dir = std::env::temp_dir().join(format!("charlotte-dump-{}", std::process::id()));
        let store = Store::at(dir.join("module-data/macros.json"));
        let data = sealed(&compile(
            json!({"mode": "once", "steps": [{"type": "tap", "keys": "a"}]}),
        ));
        let first = store.dump_sector(7, &data).unwrap();
        let second = store.dump_sector(7, &data).unwrap();
        assert_eq!(first, second);
        assert_eq!(fs::read(&first).unwrap(), data);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn mouse_step_kinds_are_hidden_until_a_button_is_verified() {
        let kinds = step_kinds();
        let has_mouse = kinds
            .as_array()
            .unwrap()
            .iter()
            .any(|kind| kind["value"] == "click");
        assert_eq!(has_mouse, !script::macro_mouse_buttons().is_empty());
    }

    #[test]
    fn supported_keys_are_all_encodable() {
        let keys = script::supported_keys();
        assert!(keys.contains(&"f24".to_owned()));
        assert!(keys.contains(&"ctrl".to_owned()) && keys.contains(&"shift".to_owned()));
        assert!(
            !keys.contains(&"alt".to_owned()),
            "unverified modifiers are not offered"
        );
        for key in keys {
            assert!(script::key_usage(&key).is_some(), "{key}");
        }
    }
}
