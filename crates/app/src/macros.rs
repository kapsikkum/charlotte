//! Structured macros and key recording for the macro editor.
//!
//! Vendor-neutral: a module declares a `macro_editor` setting whose `extra`
//! lists the modes, step kinds, key names and limits it understands, and the
//! value per slot is the JSON object described in `docs/MODULE-PROTOCOL.md`
//! (§5.4). Nothing here knows how a device stores a macro. The editor builds
//! that object, the module validates it, compiles it and reads it back.

use charlotte_device_core::SettingCaps;
use serde_json::{Map as JsonMap, Value as JsonValue, json};

/// Gap below which keys pressed one after another count as one chord.
const CHORD_GAP_MS: u64 = 60;
/// Chord hold times within this range are the device default and not stored.
const DEFAULT_HOLD_RANGE: std::ops::RangeInclusive<u64> = 12..=30;

#[derive(Clone, Debug, PartialEq)]
pub struct ModeSpec {
    pub value: String,
    pub label: String,
    pub fields: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StepKindSpec {
    pub value: String,
    pub label: String,
}

/// What a module says its macros can do.
#[derive(Clone, Debug, PartialEq)]
pub struct MacroSpec {
    pub modes: Vec<ModeSpec>,
    pub step_kinds: Vec<StepKindSpec>,
    pub keys: Vec<String>,
    /// Mouse buttons the module can store in a macro (empty: none verified).
    pub mouse_buttons: Vec<String>,
    pub max_ms: u64,
    pub max_count: u64,
    pub max_name: usize,
    /// Shortest wait or hold the module accepts (0 here means "not set").
    pub min_ms: u64,
    /// How long keys stay down when the macro does not say (0: not declared).
    pub default_hold_ms: u64,
    /// Time the device adds to every run of a repeating macro (0: not declared).
    pub device_overhead_ms: u64,
}

/// Holds shorter than this work, but some programs poll input too slowly to
/// see them.
pub const SHORT_HOLD_MS: u64 = 8;

fn string_field(item: &JsonValue, key: &str) -> String {
    item.get(key)
        .and_then(JsonValue::as_str)
        .unwrap_or_default()
        .to_owned()
}

impl MacroSpec {
    /// Read the declarations from a `macro_editor` setting. `None` when the
    /// module declared no modes or no step kinds, since the editor would have
    /// nothing to offer.
    pub fn from_caps(caps: &SettingCaps) -> Option<Self> {
        let list = |key: &str| caps.extra.get(key).and_then(JsonValue::as_array);
        let modes: Vec<ModeSpec> = list("modes")?
            .iter()
            .map(|item| ModeSpec {
                value: string_field(item, "value"),
                label: string_field(item, "label"),
                fields: item
                    .get("fields")
                    .and_then(JsonValue::as_array)
                    .map(|fields| {
                        fields
                            .iter()
                            .filter_map(|field| field.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
            })
            .filter(|mode| !mode.value.is_empty())
            .collect();
        let step_kinds: Vec<StepKindSpec> = list("step_kinds")?
            .iter()
            .map(|item| StepKindSpec {
                value: string_field(item, "value"),
                label: string_field(item, "label"),
            })
            .filter(|kind| !kind.value.is_empty())
            .collect();
        let keys = list("keys")
            .map(|keys| {
                keys.iter()
                    .filter_map(|key| key.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let mouse_buttons: Vec<String> = list("mouse_buttons")
            .map(|names| {
                names
                    .iter()
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        // Mouse steps need at least one button the module can store; without
        // one they are not offered at all.
        let step_kinds: Vec<StepKindSpec> = step_kinds
            .into_iter()
            .filter(|kind| !is_mouse_kind(&kind.value) || !mouse_buttons.is_empty())
            .collect();
        if modes.is_empty() || step_kinds.is_empty() {
            return None;
        }
        let limits = caps.extra.get("limits");
        let limit = |key: &str, fallback: u64| {
            limits
                .and_then(|limits| limits.get(key))
                .and_then(JsonValue::as_u64)
                .unwrap_or(fallback)
        };
        Some(Self {
            modes,
            step_kinds,
            keys,
            mouse_buttons,
            max_ms: limit("max_ms", 65_535),
            max_count: limit("max_count", 1_000),
            max_name: limit("max_name", 32) as usize,
            min_ms: limit("min_ms", 1),
            default_hold_ms: limit("default_hold_ms", 0),
            device_overhead_ms: limit("device_overhead_ms", 0),
        })
    }

    pub fn mode(&self, value: &str) -> Option<&ModeSpec> {
        self.modes.iter().find(|mode| mode.value == value)
    }

    pub fn mode_uses(&self, mode: &str, field: &str) -> bool {
        self.mode(mode)
            .is_some_and(|mode| mode.fields.iter().any(|name| name == field))
    }

    pub fn has_kind(&self, kind: &str) -> bool {
        self.step_kinds
            .iter()
            .any(|candidate| candidate.value == kind)
    }

    pub fn supports_key(&self, name: &str) -> bool {
        self.keys.is_empty() || self.keys.iter().any(|key| key == name)
    }

    pub fn supports_mouse_button(&self, name: &str) -> bool {
        self.mouse_buttons.iter().any(|button| button == name)
    }

    fn kind_label(&self, kind: &str) -> String {
        self.step_kinds
            .iter()
            .find(|candidate| candidate.value == kind)
            .map(|candidate| candidate.label.clone())
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| kind.to_owned())
    }
}

/// One step of a macro.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Step {
    /// `tap`, `down`, `up` or `delay`.
    pub kind: String,
    /// Key names joined with `+`; unused for `delay`.
    pub keys: String,
    /// Mouse button for `click`, `mouse_down` and `mouse_up`.
    pub button: String,
    /// Wait length for `delay`.
    pub ms: u64,
    /// How long a `tap` holds its keys; 0 keeps the device default.
    pub hold_ms: u64,
}

impl Step {
    pub fn new(kind: &str) -> Self {
        let mut step = Self {
            kind: kind.to_owned(),
            ..Self::default()
        };
        if kind == "delay" {
            step.ms = 50;
        }
        if is_mouse_kind(kind) {
            step.button = "left".to_owned();
        }
        step
    }

    /// Short plain-language form: `tap ctrl+c (50 ms)`, `wait 30 ms`.
    pub fn describe(&self) -> String {
        match self.kind.as_str() {
            "tap" if self.hold_ms > 0 => {
                format!("tap {} ({} ms)", self.keys_or_blank(), self.hold_ms)
            }
            "tap" => format!("tap {}", self.keys_or_blank()),
            "down" => format!("press {}", self.keys_or_blank()),
            "up" => format!("release {}", self.keys_or_blank()),
            "delay" => format!("wait {} ms", self.ms),
            "click" => format!("click {}", self.button_or_blank()),
            "mouse_down" => format!("press mouse {}", self.button_or_blank()),
            "mouse_up" => format!("release mouse {}", self.button_or_blank()),
            other => other.to_owned(),
        }
    }

    fn button_or_blank(&self) -> &str {
        if self.button.is_empty() {
            "…"
        } else {
            &self.button
        }
    }

    fn keys_or_blank(&self) -> &str {
        if self.keys.is_empty() {
            "…"
        } else {
            &self.keys
        }
    }

    fn to_value(&self) -> JsonValue {
        match self.kind.as_str() {
            "delay" => json!({"type": "delay", "ms": self.ms}),
            kind if is_mouse_kind(kind) => json!({"type": kind, "button": self.button}),
            "tap" => {
                let mut value = json!({"type": "tap", "keys": self.keys});
                if self.hold_ms > 0 {
                    value["hold_ms"] = json!(self.hold_ms);
                }
                value
            }
            other => json!({"type": other, "keys": self.keys}),
        }
    }

    fn from_value(value: &JsonValue) -> Self {
        let number = |key: &str| value.get(key).and_then(JsonValue::as_u64).unwrap_or(0);
        Self {
            kind: string_field(value, "type"),
            keys: value
                .get("keys")
                .or_else(|| value.get("key"))
                .and_then(JsonValue::as_str)
                .unwrap_or_default()
                .to_owned(),
            button: string_field(value, "button"),
            ms: number("ms"),
            hold_ms: number("hold_ms"),
        }
    }

    /// The text the step row's single text field edits: the button for mouse
    /// steps, the keys otherwise.
    pub fn field_text(&self) -> &str {
        if is_mouse_kind(&self.kind) {
            &self.button
        } else {
            &self.keys
        }
    }

    pub fn set_field_text(&mut self, text: &str) {
        if is_mouse_kind(&self.kind) {
            self.button = text.trim().to_ascii_lowercase();
        } else {
            self.keys = text.trim().to_owned();
        }
    }
}

/// Step kinds that name a mouse button.
pub fn is_mouse_kind(kind: &str) -> bool {
    matches!(kind, "click" | "mouse_down" | "mouse_up")
}

/// How long a macro's steps take, split by cause.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timing {
    pub holds: u64,
    pub waits: u64,
}

impl Timing {
    pub fn body(self) -> u64 {
        self.holds + self.waits
    }
}

/// Timing advice shown under the fields. Empty strings mean "nothing to say".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TimingNotes {
    pub hint: String,
    /// `hint` explains a problem (interval too short) rather than informing.
    pub problem: bool,
    pub warning: String,
}

/// The macro being edited.
#[derive(Clone, Debug, PartialEq)]
pub struct MacroDraft {
    pub name: String,
    pub mode: String,
    pub count: u64,
    pub interval_ms: u64,
    pub hold_ms: u64,
    pub steps: Vec<Step>,
    /// The module holds a macro it could not describe as steps.
    pub unreadable: bool,
    /// The module's own rendering of what is stored, for the advanced view.
    pub script: String,
}

impl MacroDraft {
    pub fn blank(spec: &MacroSpec) -> Self {
        Self {
            name: String::new(),
            mode: spec
                .modes
                .first()
                .map(|mode| mode.value.clone())
                .unwrap_or_default(),
            count: 1,
            interval_ms: 0,
            hold_ms: 0,
            steps: Vec::new(),
            unreadable: false,
            script: String::new(),
        }
    }

    pub fn from_value(value: Option<&JsonValue>, spec: &MacroSpec) -> Self {
        let Some(value) = value.filter(|value| value.is_object()) else {
            return Self::blank(spec);
        };
        let number = |key: &str| value.get(key).and_then(JsonValue::as_u64).unwrap_or(0);
        let mode = string_field(value, "mode");
        Self {
            name: string_field(value, "name"),
            mode: if spec.mode(&mode).is_some() {
                mode
            } else {
                Self::blank(spec).mode
            },
            count: number("count").max(1),
            interval_ms: number("interval_ms"),
            hold_ms: number("hold_ms"),
            steps: value
                .get("steps")
                .and_then(JsonValue::as_array)
                .map(|steps| steps.iter().map(Step::from_value).collect())
                .unwrap_or_default(),
            unreadable: value
                .get("unreadable")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false),
            script: string_field(value, "script"),
        }
    }

    /// The object sent to the module. Only fields the chosen mode uses are
    /// included, so a stale count never rides along with another mode.
    pub fn to_value(&self, spec: &MacroSpec) -> JsonValue {
        let mut object = JsonMap::new();
        object.insert("mode".to_owned(), json!(self.mode));
        if !self.name.trim().is_empty() {
            object.insert("name".to_owned(), json!(self.name.trim()));
        }
        if spec.mode_uses(&self.mode, "count") {
            object.insert("count".to_owned(), json!(self.count));
        }
        if spec.mode_uses(&self.mode, "interval_ms") && self.interval_ms > 0 {
            object.insert("interval_ms".to_owned(), json!(self.interval_ms));
        }
        if spec.mode_uses(&self.mode, "hold_ms") && self.hold_ms > 0 {
            object.insert("hold_ms".to_owned(), json!(self.hold_ms));
        }
        object.insert(
            "steps".to_owned(),
            JsonValue::Array(self.steps.iter().map(Step::to_value).collect()),
        );
        JsonValue::Object(object)
    }

    /// One line for the macro list.
    pub fn summary(&self, spec: &MacroSpec) -> String {
        if self.unreadable {
            return "Uses features this editor can't show".to_owned();
        }
        if self.steps.is_empty() {
            return "Empty".to_owned();
        }
        let mode = spec
            .mode(&self.mode)
            .map(|mode| mode.label.as_str())
            .filter(|label| !label.is_empty())
            .unwrap_or(&self.mode);
        let steps = self.steps.len();
        format!(
            "{mode} · {steps} {}",
            if steps == 1 { "step" } else { "steps" }
        )
    }

    /// Plain-language reading of the macro, updated on every edit.
    pub fn preview(&self, spec: &MacroSpec) -> String {
        if self.steps.is_empty() {
            return "Nothing yet: add a step or record one.".to_owned();
        }
        let steps = self
            .steps
            .iter()
            .map(Step::describe)
            .collect::<Vec<_>>()
            .join(", then ");
        let every = |draft: &Self| {
            if spec.mode_uses(&draft.mode, "interval_ms") && draft.interval_ms > 0 {
                format!(", one run every {} ms", draft.interval_ms)
            } else {
                String::new()
            }
        };
        let hold = if spec.mode_uses(&self.mode, "hold_ms") && self.hold_ms > 0 {
            format!(" Keys stay down {} ms.", self.hold_ms)
        } else {
            String::new()
        };
        let lead = match self.mode.as_str() {
            "once" => "Once per press".to_owned(),
            "repeat" => format!(
                "{} time{} per press{}",
                self.count,
                plural(self.count),
                every(self)
            ),
            "while_pressed" => format!("Repeats while the button is held{}", every(self)),
            "toggle" => format!("First press starts it, next press stops it{}", every(self)),
            "hold_release" => {
                let keys = self
                    .steps
                    .first()
                    .map(|step| step.keys.as_str())
                    .unwrap_or("");
                return format!("Holds {keys} down for as long as the button is held.");
            }
            other => other.to_owned(),
        };
        format!("{lead}: {steps}.{hold}")
    }

    /// How long the steps take: key holds plus waits, using the module's
    /// default hold where a step names none.
    pub fn timing(&self, spec: &MacroSpec) -> Timing {
        let draft_hold = if spec.mode_uses(&self.mode, "hold_ms") && self.hold_ms > 0 {
            self.hold_ms
        } else {
            spec.default_hold_ms
        };
        let mut timing = Timing::default();
        for step in &self.steps {
            match step.kind.as_str() {
                "tap" if step.hold_ms > 0 => timing.holds += step.hold_ms,
                "tap" | "click" => timing.holds += draft_hold,
                "delay" => timing.waits += step.ms,
                _ => {}
            }
        }
        timing
    }

    /// The shortest key hold the user chose, if any is below [`SHORT_HOLD_MS`].
    fn short_hold(&self, spec: &MacroSpec) -> Option<u64> {
        let draft =
            (spec.mode_uses(&self.mode, "hold_ms") && self.hold_ms > 0).then_some(self.hold_ms);
        self.steps
            .iter()
            .filter(|step| matches!(step.kind.as_str(), "tap" | "click"))
            .filter_map(|step| (step.kind == "tap" && step.hold_ms > 0).then_some(step.hold_ms))
            .chain(draft)
            .filter(|hold| *hold < SHORT_HOLD_MS)
            .min()
    }

    /// What to tell the user about timing: the shortest interval the steps
    /// allow (repeating modes only), whether the chosen interval is too short,
    /// and a warning for very short key holds. Advice only; the module still
    /// checks every save.
    pub fn timing_notes(&self, spec: &MacroSpec) -> TimingNotes {
        let mut notes = TimingNotes::default();
        if self.steps.is_empty() {
            return notes;
        }
        if spec.mode_uses(&self.mode, "interval_ms") {
            let timing = self.timing(spec);
            let body = timing.body();
            if self.interval_ms > 0 && self.interval_ms < body {
                notes.problem = true;
                notes.hint = format!(
                    "An interval of {} ms is shorter than the steps, which take {body} ms. \
                     Lower Key hold time or shorten the waits, or raise the interval to at \
                     least {body} ms.",
                    self.interval_ms
                );
            } else {
                let overhead = match (spec.device_overhead_ms, self.interval_ms) {
                    (0, _) => String::new(),
                    (overhead, 0) => format!(
                        " The device adds about {overhead} ms to each run, so one run takes \
                         about {} ms.",
                        body + overhead
                    ),
                    (overhead, interval) => format!(
                        " The device adds about {overhead} ms to each run, so one run starts \
                         about every {} ms.",
                        interval + overhead
                    ),
                };
                notes.hint = format!(
                    "Minimum interval for these steps: {body} ms ({} ms key holds + {} ms \
                     waits).{overhead}",
                    timing.holds, timing.waits
                );
            }
        }
        if let Some(hold) = self.short_hold(spec) {
            notes.warning = format!(
                "A key hold of {hold} ms is very short; some games may miss key presses \
                 that brief."
            );
        }
        notes
    }

    pub fn set_mode(&mut self, spec: &MacroSpec, index: usize) {
        if let Some(mode) = spec.modes.get(index) {
            self.mode = mode.value.clone();
        }
    }

    pub fn add_step(&mut self, spec: &MacroSpec, kind: &str) {
        if spec.has_kind(kind) {
            self.steps.push(Step::new(kind));
            self.unreadable = false;
        }
    }

    pub fn remove_step(&mut self, index: usize) {
        if index < self.steps.len() {
            self.steps.remove(index);
        }
    }

    /// Move a step up (`-1`) or down (`1`).
    pub fn move_step(&mut self, index: usize, direction: i32) {
        let target = index as i64 + i64::from(direction);
        if index < self.steps.len() && target >= 0 && (target as usize) < self.steps.len() {
            self.steps.swap(index, target as usize);
        }
    }

    /// Step through the kinds the module offers for one step.
    pub fn cycle_step_kind(&mut self, spec: &MacroSpec, index: usize) {
        let Some(step) = self.steps.get_mut(index) else {
            return;
        };
        let at = spec
            .step_kinds
            .iter()
            .position(|kind| kind.value == step.kind)
            .map_or(0, |at| (at + 1) % spec.step_kinds.len());
        let next = spec.step_kinds[at].value.clone();
        if next == "delay" && step.ms == 0 {
            step.ms = 50;
        }
        match (is_mouse_kind(&step.kind), is_mouse_kind(&next)) {
            (false, true) => {
                step.keys.clear();
                step.button = "left".to_owned();
            }
            (true, false) => step.button.clear(),
            _ => {}
        }
        step.kind = next;
    }

    pub fn kind_label(&self, spec: &MacroSpec, index: usize) -> String {
        self.steps
            .get(index)
            .map(|step| spec.kind_label(&step.kind))
            .unwrap_or_default()
    }
}

fn plural(count: u64) -> &'static str {
    if count == 1 { "" } else { "s" }
}

/// Parse a number typed into a field. Empty text means "not set" (0).
pub fn parse_number(text: &str, what: &str, max: u64) -> Result<u64, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(0);
    }
    let value: u64 = text
        .parse()
        .map_err(|_| format!("{what} must be a whole number"))?;
    if value > max {
        return Err(format!("{what} can be at most {max}"));
    }
    Ok(value)
}

// ---------------------------------------------------------------------------
// Keyboard events
// ---------------------------------------------------------------------------

/// Modifier key names a module may use, in the order shortcuts list them.
pub const MODIFIERS: [&str; 8] = [
    "ctrl", "shift", "alt", "super", "rctrl", "rshift", "ralt", "rsuper",
];

/// The common name for a key event's text, or why it has none. `text` is what
/// the window reports: the typed character, or one of its private-use key
/// codes for keys without a character.
pub fn key_name(text: &str) -> Result<String, String> {
    let mut chars = text.chars();
    let (Some(first), None) = (chars.next(), chars.next()) else {
        return Err(format!("unrecognised key {text:?}"));
    };
    let name = match first {
        '\u{10}' => "shift",
        '\u{11}' => "ctrl",
        '\u{12}' => "alt",
        '\u{13}' => "ralt",
        '\u{14}' => "capslock",
        '\u{15}' => "rshift",
        '\u{16}' => "rctrl",
        '\u{17}' => "super",
        '\u{18}' => "rsuper",
        '\u{8}' => "backspace",
        '\t' => "tab",
        '\n' | '\r' => "enter",
        '\u{1b}' => "esc",
        '\u{7f}' => "delete",
        ' ' => "space",
        '\u{F700}' => "up",
        '\u{F701}' => "down",
        '\u{F702}' => "left",
        '\u{F703}' => "right",
        '\u{F727}' => "insert",
        '\u{F729}' => "home",
        '\u{F72B}' => "end",
        '\u{F72C}' => "pageup",
        '\u{F72D}' => "pagedown",
        '\u{F730}' => "pause",
        '\u{F731}' => "printscreen",
        '\u{F704}'..='\u{F71B}' => {
            return Ok(format!("f{}", first as u32 - 0xF704 + 1));
        }
        // Some platforms report Ctrl+letter as the control character.
        '\u{1}'..='\u{1a}' => {
            return Ok(char::from(b'a' + (first as u8 - 1)).to_string());
        }
        ',' => "comma",
        '.' => "period",
        '/' => "slash",
        ';' => "semicolon",
        '\'' => "quote",
        '`' => "grave",
        '[' => "lbracket",
        ']' => "rbracket",
        '-' => "minus",
        '=' => "equals",
        letter if letter.is_ascii_alphanumeric() => {
            return Ok(letter.to_ascii_lowercase().to_string());
        }
        other if ('\u{F700}'..='\u{F8FF}').contains(&other) => {
            return Err("that key (Menu, Insert, Scroll Lock, or similar) is not one a device can store, so it was skipped".to_owned());
        }
        other => {
            return Err(format!(
                "the key {other:?} is not one a device can store, so it was skipped"
            ));
        }
    };
    Ok(name.to_owned())
}

pub fn is_modifier(name: &str) -> bool {
    MODIFIERS.contains(&name)
}

// ---------------------------------------------------------------------------
// Recording
// ---------------------------------------------------------------------------

/// One recorded key event, in milliseconds since the first one.
#[derive(Clone, Debug, PartialEq)]
pub struct RecEvent {
    pub at_ms: u64,
    pub key: String,
    pub down: bool,
}

/// Collects key events from the focused capture area and turns them into steps.
#[derive(Clone, Debug, Default)]
pub struct Recorder {
    events: Vec<RecEvent>,
    held: Vec<String>,
}

impl Recorder {
    /// Record one event. Auto-repeat presses and stray releases are dropped.
    pub fn event(&mut self, at_ms: u64, key: &str, down: bool) {
        let held = self.held.iter().position(|name| name == key);
        match (down, held) {
            (true, None) => self.held.push(key.to_owned()),
            (false, Some(at)) => {
                self.held.remove(at);
            }
            _ => return,
        }
        self.events.push(RecEvent {
            at_ms,
            key: key.to_owned(),
            down,
        });
    }

    /// Keys still down; releasing them is left to the caller on stop.
    pub fn held(&self) -> &[String] {
        &self.held
    }

    /// The recording as steps: waits between events, with presses and
    /// releases of one chord folded into a single `tap` when the module has
    /// that step kind.
    pub fn steps(&self, spec: &MacroSpec) -> Vec<Step> {
        let mut raw: Vec<Step> = Vec::new();
        let mut previous: Option<u64> = None;
        for event in &self.events {
            if let Some(before) = previous {
                let gap = event.at_ms.saturating_sub(before).min(spec.max_ms);
                if gap >= 1 {
                    raw.push(Step {
                        kind: "delay".to_owned(),
                        ms: gap,
                        ..Step::default()
                    });
                }
            }
            raw.push(match event.key.strip_prefix(MOUSE_PREFIX) {
                Some(button) => Step {
                    kind: if event.down { "mouse_down" } else { "mouse_up" }.to_owned(),
                    button: button.to_owned(),
                    ..Step::default()
                },
                None => Step {
                    kind: if event.down { "down" } else { "up" }.to_owned(),
                    keys: event.key.clone(),
                    ..Step::default()
                },
            });
            previous = Some(event.at_ms);
        }
        let raw = if spec.has_kind("click") {
            fold_clicks(raw)
        } else {
            raw
        };
        if spec.has_kind("tap") {
            fold_chords(raw)
        } else {
            raw
        }
    }
}

/// Prefix that marks a recorded event as a mouse button, not a key.
pub const MOUSE_PREFIX: &str = "mouse:";

/// Fold `press, wait, release` of one mouse button into `click` when the
/// wait is a normal click length; slower holds stay as three steps so the
/// recorded timing is kept.
fn fold_clicks(raw: Vec<Step>) -> Vec<Step> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < raw.len() {
        if let (Some(down), Some(wait), Some(up)) = (raw.get(at), raw.get(at + 1), raw.get(at + 2))
            && down.kind == "mouse_down"
            && wait.kind == "delay"
            && DEFAULT_HOLD_RANGE.contains(&wait.ms)
            && up.kind == "mouse_up"
            && up.button == down.button
        {
            out.push(Step {
                kind: "click".to_owned(),
                button: down.button.clone(),
                ..Step::default()
            });
            at += 3;
            continue;
        }
        out.push(raw[at].clone());
        at += 1;
    }
    out
}

/// Fold `down a, down b, wait, up b, up a` into `tap a+b` when the presses and
/// the releases each follow one another within [`CHORD_GAP_MS`].
fn fold_chords(raw: Vec<Step>) -> Vec<Step> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < raw.len() {
        if let Some((tap, used)) = chord_at(&raw, at) {
            out.push(tap);
            at += used;
        } else {
            out.push(raw[at].clone());
            at += 1;
        }
    }
    out
}

fn chord_at(raw: &[Step], start: usize) -> Option<(Step, usize)> {
    let mut at = start;
    let mut keys: Vec<&str> = Vec::new();
    // Presses, with only short waits between them.
    loop {
        match raw.get(at) {
            Some(step) if step.kind == "down" => {
                keys.push(&step.keys);
                at += 1;
                match (raw.get(at), raw.get(at + 1)) {
                    (Some(wait), Some(next))
                        if wait.kind == "delay"
                            && wait.ms < CHORD_GAP_MS
                            && next.kind == "down" =>
                    {
                        at += 1;
                    }
                    _ => break,
                }
            }
            _ => break,
        }
    }
    if keys.is_empty() {
        return None;
    }
    // The hold: one wait, or none when release follows at once.
    let hold = match raw.get(at) {
        Some(step) if step.kind == "delay" => {
            at += 1;
            step.ms
        }
        _ => 0,
    };
    // Releases in reverse order, again with only short waits between them.
    for (index, key) in keys.iter().rev().enumerate() {
        if index > 0
            && let Some(wait) = raw.get(at)
            && wait.kind == "delay"
            && wait.ms < CHORD_GAP_MS
        {
            at += 1;
        }
        match raw.get(at) {
            Some(step) if step.kind == "up" && step.keys == *key => at += 1,
            _ => return None,
        }
    }
    Some((
        Step {
            kind: "tap".to_owned(),
            keys: keys.join("+"),
            button: String::new(),
            ms: 0,
            hold_ms: if hold == 0 || DEFAULT_HOLD_RANGE.contains(&hold) {
                0
            } else {
                hold
            },
        },
        at - start,
    ))
}

/// Builds a `key:` action from key events: modifiers held when a non-modifier
/// key goes down give the combination.
#[derive(Clone, Debug, Default)]
pub struct ComboCapture {
    held: Vec<String>,
}

impl ComboCapture {
    /// Feed one event; `Some("ctrl+shift+a")` when a combination completes.
    pub fn event(&mut self, name: &str, down: bool) -> Option<String> {
        if is_modifier(name) {
            if down {
                if !self.held.iter().any(|held| held == name) {
                    self.held.push(name.to_owned());
                }
            } else {
                self.held.retain(|held| held != name);
            }
            return None;
        }
        if !down {
            return None;
        }
        let mut parts: Vec<&str> = MODIFIERS
            .iter()
            .copied()
            .filter(|modifier| self.held.iter().any(|held| held == modifier))
            .collect();
        parts.push(name);
        Some(parts.join("+"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use charlotte_device_core::SettingKind;

    pub fn spec() -> MacroSpec {
        let mut caps = SettingCaps::new(SettingKind::Other("macro_editor".to_owned()), "Macros");
        caps.extra.insert(
            "modes".to_owned(),
            json!([
                {"value": "once", "label": "Run once", "fields": ["hold_ms"]},
                {"value": "repeat", "label": "Repeat N times",
                 "fields": ["count", "interval_ms", "hold_ms"]},
                {"value": "toggle", "label": "Toggle on / off", "fields": ["interval_ms"]},
                {"value": "hold_release", "label": "Hold until released", "fields": []},
            ]),
        );
        caps.extra.insert(
            "step_kinds".to_owned(),
            json!([
                {"value": "tap", "label": "Tap keys"},
                {"value": "down", "label": "Press key"},
                {"value": "up", "label": "Release key"},
                {"value": "click", "label": "Click mouse button"},
                {"value": "mouse_down", "label": "Press mouse button"},
                {"value": "mouse_up", "label": "Release mouse button"},
                {"value": "delay", "label": "Wait"},
            ]),
        );
        caps.extra
            .insert("mouse_buttons".to_owned(), json!(["left", "right"]));
        caps.extra.insert(
            "keys".to_owned(),
            json!(["a", "b", "c", "f12", "ctrl", "shift", "enter", "space"]),
        );
        MacroSpec::from_caps(&caps).expect("spec")
    }

    #[test]
    fn spec_needs_modes_and_step_kinds() {
        let caps = SettingCaps::new(SettingKind::Other("macro_editor".to_owned()), "Macros");
        assert!(MacroSpec::from_caps(&caps).is_none());
        let spec = spec();
        assert_eq!(spec.modes.len(), 4);
        assert!(spec.mode_uses("repeat", "count"));
        assert!(!spec.mode_uses("once", "count"));
        assert!(spec.supports_key("f12") && !spec.supports_key("f13"));
        assert_eq!(spec.max_ms, 65_535);
    }

    #[test]
    fn draft_round_trips_and_sends_only_the_fields_the_mode_uses() {
        let spec = spec();
        let value = json!({
            "mode": "repeat", "count": 5, "interval_ms": 100, "hold_ms": 30, "name": "Spam",
            "steps": [
                {"type": "tap", "keys": "f12", "hold_ms": 40},
                {"type": "delay", "ms": 30},
                {"type": "down", "keys": "shift"},
            ],
            "script": "repeat 5 interval 100ms hold 30ms { ... }",
        });
        let draft = MacroDraft::from_value(Some(&value), &spec);
        assert_eq!(draft.mode, "repeat");
        assert_eq!(draft.steps.len(), 3);
        assert!(draft.script.starts_with("repeat 5"));
        let sent = draft.to_value(&spec);
        assert_eq!(sent["count"], 5);
        assert_eq!(sent["interval_ms"], 100);
        assert_eq!(sent["name"], "Spam");
        assert!(sent.get("script").is_none());
        assert_eq!(
            sent["steps"][0],
            json!({"type": "tap", "keys": "f12", "hold_ms": 40})
        );

        let mut other = draft.clone();
        other.set_mode(&spec, 0);
        let sent = other.to_value(&spec);
        assert!(sent.get("count").is_none() && sent.get("interval_ms").is_none());
        assert_eq!(sent["hold_ms"], 30);
    }

    #[test]
    fn missing_or_unknown_values_fall_back_to_a_blank_macro() {
        let spec = spec();
        let blank = MacroDraft::from_value(None, &spec);
        assert_eq!(blank.mode, "once");
        assert!(blank.steps.is_empty());
        let odd = MacroDraft::from_value(Some(&json!({"mode": "nope", "steps": []})), &spec);
        assert_eq!(odd.mode, "once");
        assert_eq!(blank.summary(&spec), "Empty");
    }

    #[test]
    fn editing_operations_change_only_what_they_say() {
        let spec = spec();
        let mut draft = MacroDraft::blank(&spec);
        draft.add_step(&spec, "tap");
        draft.add_step(&spec, "delay");
        draft.add_step(&spec, "bogus");
        assert_eq!(draft.steps.len(), 2);
        assert_eq!(draft.steps[1].ms, 50);
        draft.move_step(1, -1);
        assert_eq!(draft.steps[0].kind, "delay");
        draft.move_step(0, -1);
        assert_eq!(draft.steps[0].kind, "delay");
        draft.cycle_step_kind(&spec, 0);
        assert_eq!(draft.steps[0].kind, "tap");
        draft.remove_step(5);
        draft.remove_step(0);
        assert_eq!(draft.steps.len(), 1);
    }

    fn timing_spec() -> MacroSpec {
        let mut spec = spec();
        spec.min_ms = 1;
        spec.default_hold_ms = 20;
        spec.device_overhead_ms = 3;
        spec
    }

    fn repeating(spec: &MacroSpec, interval: u64, hold: u64, steps: Vec<Step>) -> MacroDraft {
        let mut draft = MacroDraft::blank(spec);
        draft.mode = "repeat".to_owned();
        draft.count = 5;
        draft.interval_ms = interval;
        draft.hold_ms = hold;
        draft.steps = steps;
        draft
    }

    fn tap(keys: &str) -> Step {
        let mut step = Step::new("tap");
        step.keys = keys.to_owned();
        step
    }

    #[test]
    fn minimum_interval_is_the_key_holds_plus_waits() {
        let spec = timing_spec();
        let mut wait = Step::new("delay");
        wait.ms = 30;
        // Default 20 ms hold + 30 ms wait.
        let draft = repeating(&spec, 0, 0, vec![tap("a"), wait.clone()]);
        assert_eq!(
            draft.timing(&spec),
            Timing {
                holds: 20,
                waits: 30
            }
        );
        let notes = draft.timing_notes(&spec);
        assert!(
            notes
                .hint
                .contains("Minimum interval for these steps: 50 ms"),
            "{}",
            notes.hint
        );
        assert!(notes.hint.contains("20 ms key holds + 30 ms waits"));
        // With no interval one run takes the body plus the device overhead.
        assert!(notes.hint.contains("about 53 ms"), "{}", notes.hint);
        assert!(!notes.problem && notes.warning.is_empty());
        // A draft hold replaces the default; a step's own hold replaces both.
        let draft = repeating(&spec, 0, 7, vec![tap("a"), wait]);
        assert_eq!(draft.timing(&spec).holds, 7);
        let mut own = tap("a");
        own.hold_ms = 3;
        assert_eq!(repeating(&spec, 0, 7, vec![own]).timing(&spec).holds, 3);
        // Clicks hold like taps; presses and releases take no time.
        let mut click = Step::new("click");
        click.button = "left".to_owned();
        let draft = repeating(&spec, 0, 1, vec![click, Step::new("mouse_down")]);
        assert_eq!(draft.timing(&spec), Timing { holds: 1, waits: 0 });
    }

    #[test]
    fn a_too_short_interval_explains_what_to_change() {
        let spec = timing_spec();
        let draft = repeating(&spec, 10, 0, vec![tap("a")]);
        let notes = draft.timing_notes(&spec);
        assert!(notes.problem);
        assert!(
            notes
                .hint
                .contains("10 ms is shorter than the steps, which take 20 ms")
        );
        assert!(
            notes.hint.contains("Lower Key hold time") && notes.hint.contains("at least 20 ms")
        );
        // Equal to the steps is fine; a 1 ms hold in a 5 ms interval is fine.
        assert!(
            !repeating(&spec, 20, 0, vec![tap("a")])
                .timing_notes(&spec)
                .problem
        );
        let fine = repeating(&spec, 5, 1, vec![tap("a")]).timing_notes(&spec);
        assert!(!fine.problem);
        assert!(
            fine.hint.contains("starts about every 8 ms"),
            "{}",
            fine.hint
        );
        // Modes without an interval show no interval advice.
        let mut once = repeating(&spec, 0, 0, vec![tap("a")]);
        once.mode = "once".to_owned();
        assert_eq!(once.timing_notes(&spec).hint, "");
        assert_eq!(
            MacroDraft::blank(&spec).timing_notes(&spec),
            TimingNotes::default()
        );
    }

    #[test]
    fn very_short_holds_get_a_warning_but_are_not_blocked() {
        let spec = timing_spec();
        let notes = repeating(&spec, 5, 1, vec![tap("a")]).timing_notes(&spec);
        assert!(notes.warning.contains("1 ms") && notes.warning.contains("some games"));
        assert!(!notes.problem);
        // 8 ms and up is quiet, and so is the default.
        assert_eq!(
            repeating(&spec, 0, 8, vec![tap("a")])
                .timing_notes(&spec)
                .warning,
            ""
        );
        assert_eq!(
            repeating(&spec, 0, 0, vec![tap("a")])
                .timing_notes(&spec)
                .warning,
            ""
        );
        let mut brief = tap("a");
        brief.hold_ms = 2;
        assert!(
            repeating(&spec, 0, 0, vec![brief])
                .timing_notes(&spec)
                .warning
                .contains("2 ms")
        );
    }

    #[test]
    fn spec_reads_timing_limits_from_the_module() {
        assert_eq!(spec().default_hold_ms, 0);
        let spec = timing_spec();
        assert_eq!(
            (spec.min_ms, spec.default_hold_ms, spec.device_overhead_ms),
            (1, 20, 3)
        );
        let mut caps = SettingCaps::new(SettingKind::Other("macro_editor".to_owned()), "Macros");
        caps.extra.insert(
            "modes".to_owned(),
            json!([{"value": "once", "label": "Once"}]),
        );
        caps.extra.insert(
            "step_kinds".to_owned(),
            json!([{"value": "tap", "label": "Tap"}]),
        );
        caps.extra.insert(
            "limits".to_owned(),
            json!({"min_ms": 2, "default_hold_ms": 15, "device_overhead_ms": 4}),
        );
        let read = MacroSpec::from_caps(&caps).unwrap();
        assert_eq!(
            (read.min_ms, read.default_hold_ms, read.device_overhead_ms),
            (2, 15, 4)
        );
    }

    #[test]
    fn preview_reads_in_plain_language() {
        let spec = spec();
        let mut draft = MacroDraft::blank(&spec);
        draft.mode = "repeat".to_owned();
        draft.count = 5;
        draft.interval_ms = 100;
        draft.steps = vec![
            Step {
                kind: "tap".to_owned(),
                keys: "f12".to_owned(),
                ..Step::default()
            },
            Step {
                kind: "delay".to_owned(),
                ms: 30,
                ..Step::default()
            },
        ];
        assert_eq!(
            draft.preview(&spec),
            "5 times per press, one run every 100 ms: tap f12, then wait 30 ms."
        );
        draft.mode = "hold_release".to_owned();
        draft.steps.truncate(1);
        assert_eq!(
            draft.preview(&spec),
            "Holds f12 down for as long as the button is held."
        );
    }

    #[test]
    fn numbers_are_parsed_strictly() {
        assert_eq!(parse_number("  120 ", "Interval", 65_535), Ok(120));
        assert_eq!(parse_number("", "Interval", 65_535), Ok(0));
        assert!(parse_number("12a", "Interval", 65_535).is_err());
        assert!(parse_number("70000", "Interval", 65_535).is_err());
        assert!(parse_number("-4", "Interval", 65_535).is_err());
    }

    #[test]
    fn key_events_map_to_names() {
        assert_eq!(key_name("a").unwrap(), "a");
        assert_eq!(key_name("A").unwrap(), "a");
        assert_eq!(key_name("7").unwrap(), "7");
        assert_eq!(key_name("\u{F70F}").unwrap(), "f12");
        assert_eq!(key_name("\u{F710}").unwrap(), "f13");
        assert_eq!(key_name("\u{F71B}").unwrap(), "f24");
        assert_eq!(key_name("\u{11}").unwrap(), "ctrl");
        assert_eq!(key_name("\u{16}").unwrap(), "rctrl");
        assert_eq!(key_name("\n").unwrap(), "enter");
        assert_eq!(key_name(" ").unwrap(), "space");
        assert_eq!(key_name("\u{F703}").unwrap(), "right");
        assert_eq!(key_name("\u{3}").unwrap(), "c");
        assert_eq!(key_name(",").unwrap(), "comma");
        assert!(key_name("€").is_err());
        assert!(key_name("<").is_err());
        assert!(key_name("").is_err());
        assert!(key_name("ab").is_err());
    }

    fn record(events: &[(u64, &str, bool)]) -> Vec<Step> {
        let mut recorder = Recorder::default();
        for (at, key, down) in events {
            recorder.event(*at, key, *down);
        }
        recorder.steps(&spec())
    }

    #[test]
    fn mouse_step_kinds_are_hidden_without_a_storable_button() {
        let mut caps = SettingCaps::new(SettingKind::Other("macro_editor".to_owned()), "Macros");
        caps.extra
            .insert("modes".to_owned(), json!([{"value": "once"}]));
        caps.extra.insert(
            "step_kinds".to_owned(),
            json!([{"value": "tap"}, {"value": "click"}, {"value": "delay"}]),
        );
        let bare = MacroSpec::from_caps(&caps).unwrap();
        assert!(!bare.has_kind("click") && bare.has_kind("tap"));
        caps.extra
            .insert("mouse_buttons".to_owned(), json!(["left"]));
        assert!(MacroSpec::from_caps(&caps).unwrap().has_kind("click"));
    }

    #[test]
    fn mouse_clicks_are_recorded_with_real_timing() {
        let steps = record(&[
            (0, "a", true),
            (20, "a", false),
            (300, "mouse:left", true),
            (322, "mouse:left", false),
            (700, "mouse:right", true),
            (1200, "mouse:right", false),
        ]);
        let kinds: Vec<&str> = steps.iter().map(|step| step.kind.as_str()).collect();
        assert_eq!(
            kinds,
            [
                "tap",
                "delay",
                "click",
                "delay",
                "mouse_down",
                "delay",
                "mouse_up"
            ]
        );
        assert_eq!(steps[1].ms, 280);
        assert_eq!(steps[2].button, "left");
        assert_eq!(steps[3].ms, 378);
        assert_eq!(steps[5].ms, 500);
        assert_eq!(steps[6].button, "right");
    }

    #[test]
    fn mouse_steps_round_trip_and_describe_themselves() {
        let spec = spec();
        let value = json!({"mode": "once", "steps": [{"type": "click", "button": "right"}]});
        let draft = MacroDraft::from_value(Some(&value), &spec);
        assert_eq!(draft.steps[0].describe(), "click right");
        assert_eq!(draft.to_value(&spec)["steps"][0], value["steps"][0]);
        assert!(spec.supports_mouse_button("left") && !spec.supports_mouse_button("back"));

        let mut draft = MacroDraft::blank(&spec);
        draft.add_step(&spec, "click");
        assert_eq!(draft.steps[0].button, "left");
        draft.steps[0].set_field_text(" Back ");
        assert_eq!(draft.steps[0].button, "back");
        // Cycling between key and mouse kinds clears the field that no longer applies.
        draft.steps[0].keys = "x".to_owned();
        draft.cycle_step_kind(&spec, 0);
        assert_eq!(draft.steps[0].kind, "mouse_down");
        draft.cycle_step_kind(&spec, 0);
        draft.cycle_step_kind(&spec, 0);
        assert_eq!(draft.steps[0].kind, "delay");
        assert!(draft.steps[0].button.is_empty());
    }

    #[test]
    fn a_quick_key_press_becomes_a_tap_with_default_hold() {
        let steps = record(&[(0, "a", true), (21, "a", false)]);
        assert_eq!(
            steps,
            vec![Step {
                kind: "tap".to_owned(),
                keys: "a".to_owned(),
                ..Step::default()
            }]
        );
    }

    #[test]
    fn a_long_press_keeps_its_hold_time_and_gaps_become_waits() {
        let steps = record(&[
            (0, "a", true),
            (250, "a", false),
            (900, "b", true),
            (915, "b", false),
        ]);
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].hold_ms, 250);
        assert_eq!(steps[1].kind, "delay");
        assert_eq!(steps[1].ms, 650);
        assert_eq!(steps[2].keys, "b");
    }

    #[test]
    fn a_shortcut_becomes_one_chord() {
        let steps = record(&[
            (0, "ctrl", true),
            (30, "c", true),
            (110, "c", false),
            (130, "ctrl", false),
        ]);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].keys, "ctrl+c");
        assert_eq!(steps[0].hold_ms, 80);
    }

    #[test]
    fn overlapping_keys_that_are_not_a_chord_stay_as_raw_steps() {
        // `a` is still down when `b` goes down 300 ms later: not a chord.
        let steps = record(&[
            (0, "a", true),
            (300, "b", true),
            (320, "b", false),
            (400, "a", false),
        ]);
        let kinds: Vec<&str> = steps.iter().map(|step| step.kind.as_str()).collect();
        assert!(
            kinds.contains(&"down") && kinds.contains(&"up"),
            "{kinds:?}"
        );
        assert!(!kinds.contains(&"tap") || steps.iter().any(|step| step.keys == "b"));
    }

    #[test]
    fn autorepeat_and_stray_releases_are_ignored() {
        let steps = record(&[
            (0, "a", true),
            (500, "a", true),
            (520, "a", true),
            (600, "a", false),
            (700, "z", false),
        ]);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].keys, "a");
        assert_eq!(steps[0].hold_ms, 600);
    }

    #[test]
    fn long_waits_are_capped_at_the_module_limit() {
        let steps = record(&[
            (0, "a", true),
            (10, "a", false),
            (900_000, "b", true),
            (900_010, "b", false),
        ]);
        assert_eq!(steps[1].kind, "delay");
        assert_eq!(steps[1].ms, 65_535);
    }

    #[test]
    fn modules_without_tap_get_raw_steps() {
        let mut spec = spec();
        spec.step_kinds.retain(|kind| kind.value != "tap");
        let mut recorder = Recorder::default();
        recorder.event(0, "a", true);
        recorder.event(20, "a", false);
        let kinds: Vec<String> = recorder
            .steps(&spec)
            .into_iter()
            .map(|step| step.kind)
            .collect();
        assert_eq!(kinds, vec!["down", "delay", "up"]);
    }

    #[test]
    fn combo_capture_reports_modifiers_in_a_fixed_order() {
        let mut combo = ComboCapture::default();
        assert_eq!(combo.event("shift", true), None);
        assert_eq!(combo.event("ctrl", true), None);
        assert_eq!(combo.event("a", true).as_deref(), Some("ctrl+shift+a"));
        assert_eq!(combo.event("a", false), None);
        combo.event("ctrl", false);
        assert_eq!(combo.event("f5", true).as_deref(), Some("shift+f5"));
        assert_eq!(
            ComboCapture::default().event("f5", true).as_deref(),
            Some("f5")
        );
    }
}
