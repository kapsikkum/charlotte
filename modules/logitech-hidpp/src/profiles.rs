//! Onboard button bindings and macros as module settings.
//!
//! Two settings, both only offered when the device passed every check in
//! [`probe`]:
//!
//! * `onboard.buttons`: object `{"b1": "mouse:left", ...}` for the **active**
//!   profile. Writing changes only the listed buttons.
//! * `onboard.macros`: object `{"1": {"mode": ..., "steps": [...]}, ...}`, the
//!   macros stored in the first macro sectors (see [`crate::macro_model`]).
//!   Writing changes only the listed slots and accepts either that object or
//!   plain script text per slot.
//!
//! Every write reads the sector first, edits only the bytes it owns, reseals the
//! CRC and verifies by read-back (done inside `onboard::write_sector`).

use std::collections::BTreeMap;

use charlotte_device_core::{
    ButtonCaps, EnumOption, Extra, ModuleError, SettingCaps, SettingKind, Value,
};
use charlotte_hidpp::features::onboard::{
    self, Binding, Description, decode_macro, macro_sector, seal_sector,
};
use charlotte_hidpp::{Device, HidppError, HidppTransport};
use serde_json::{Map, Value as JsonValue, json};

use crate::{macro_model, script};

/// Setting key for button bindings.
pub const BUTTONS_KEY: &str = "onboard.buttons";

/// Setting key for macro scripts.
pub const MACROS_KEY: &str = "onboard.macros";

/// Macro slots offered. Only the first sectors after the profiles are used; the
/// rest are left untouched.
pub const MAX_SLOTS: u8 = 4;

/// What probing proved about a device's onboard memory.
#[derive(Debug, Clone, Copy)]
pub struct Caps {
    /// Memory layout from the device.
    pub description: Description,
    /// Number of macro slots offered.
    pub slots: u8,
}

/// Decoded onboard state shown to the host.
#[derive(Debug, Clone, Default)]
pub struct State {
    /// Button id to action string.
    pub buttons: JsonValue,
    /// Slot to macro script.
    pub macros: JsonValue,
}

/// Check the device speaks the one layout this code was verified against.
///
/// Anything else (another profile format, host mode, a bad CRC, a disabled or
/// ROM profile) returns `None`, so no setting is shown rather than a risky one.
pub fn probe<T: HidppTransport>(device: &mut Device<T>) -> Option<Caps> {
    device.feature(onboard::FEATURE_ID)?;
    let description = onboard::description(device).ok()?;
    if description.profile_format != 2 || description.macro_format != 1 {
        return None;
    }
    if !onboard::onboard_mode_active(device).ok()? {
        return None;
    }
    let slots = MAX_SLOTS.min(description.sector_count - description.first_macro_sector());
    if slots == 0 {
        return None;
    }
    // The active profile must resolve to an editable, CRC-clean sector.
    active_profile_sector(device, &description).ok()?;
    Some(Caps { description, slots })
}

fn active_profile_sector<T: HidppTransport>(
    device: &mut Device<T>,
    description: &Description,
) -> Result<(u8, Vec<u8>), HidppError> {
    let directory = onboard::read_sector(device, description, 0)?;
    if !onboard::sector_crc_ok(&directory) {
        return Err(HidppError::Verify(
            "profile directory CRC is bad".to_owned(),
        ));
    }
    let profile = onboard::current_profile(device)?;
    let sector = onboard::profile_sector(&directory, profile)?;
    if sector == 0 || sector > description.profile_count {
        return Err(HidppError::Short);
    }
    let data = onboard::read_sector(device, description, sector)?;
    if !onboard::sector_crc_ok(&data) {
        return Err(HidppError::Verify(format!(
            "profile sector {sector} CRC is bad"
        )));
    }
    Ok((sector, data))
}

/// Label for button `number` (1-based). Only controls whose function was seen
/// on a real G502 HERO get a name: buttons 1 to 5, the wheel tilts (10, 11) and
/// the small button behind the scroll wheel (9) were each pressed while the
/// result was captured. Buttons 6 to 8 carry factory bindings (DPI shift, DPI
/// down, DPI up) but the owner reports no such buttons on their mouse, so they
/// stay "Button N" rather than a guess.
fn button_label(pid: u16, count: u8, number: u8) -> String {
    const G502_HERO: u16 = 0xc08b;
    let known = match (pid, count, number) {
        (G502_HERO, 11, 1) => Some("Left click"),
        (G502_HERO, 11, 2) => Some("Right click"),
        (G502_HERO, 11, 3) => Some("Middle click (wheel press)"),
        (G502_HERO, 11, 4) => Some("Back (thumb)"),
        (G502_HERO, 11, 5) => Some("Forward (thumb)"),
        (G502_HERO, 11, 9) => Some("DPI / profile cycle"),
        (G502_HERO, 11, 10) => Some("Wheel tilt right"),
        (G502_HERO, 11, 11) => Some("Wheel tilt left"),
        _ => None,
    };
    match known {
        Some(name) => name.to_owned(),
        None => format!("Button {number}"),
    }
}

/// Actions any button can be set to: `(value, label)`, in display order. The
/// values are exactly what [`script::parse_action`] accepts.
///
/// Only actions whose behaviour was seen on a real mouse are listed. DPI
/// cycle, DPI reset, next/previous profile and G-Shift are decoded and can be
/// typed as `special:<name>` in the advanced field, but their effect has not
/// been confirmed on hardware, so the picker does not offer them.
const ACTIONS: [(&str, &str); 12] = [
    ("mouse:left", "Left click"),
    ("mouse:right", "Right click"),
    ("mouse:middle", "Middle click"),
    ("mouse:back", "Back"),
    ("mouse:forward", "Forward"),
    ("special:next_dpi", "DPI up"),
    ("special:prev_dpi", "DPI down"),
    ("special:shift_dpi", "DPI shift (sniper)"),
    ("special:cycle_profile", "Profile cycle"),
    ("special:tilt_left", "Wheel tilt left"),
    ("special:tilt_right", "Wheel tilt right"),
    ("disabled", "Disabled"),
];

/// Keyboard shortcuts offered next to the plain actions. Only ctrl-based ones:
/// ctrl and shift are verified on hardware (`80 02 01 06` = ctrl+c); alt+tab
/// stays out until alt is verified.
const SHORTCUTS: [(&str, &str); 4] = [
    ("key:ctrl+c", "Key: Copy (Ctrl+C)"),
    ("key:ctrl+v", "Key: Paste (Ctrl+V)"),
    ("key:ctrl+x", "Key: Cut (Ctrl+X)"),
    ("key:ctrl+z", "Key: Undo (Ctrl+Z)"),
];

fn option(value: &str, label: &str) -> EnumOption {
    EnumOption {
        value: Value::String(value.to_owned()),
        label: label.to_owned(),
        extra: Extra::new(),
    }
}

/// Setting descriptors for a device that passed [`probe`]. `pid` only picks
/// the button names.
pub fn settings(caps: &Caps, pid: u16) -> Vec<(String, SettingCaps)> {
    let count = caps.description.button_count;
    let mut buttons = SettingCaps::new(SettingKind::Buttons, "Button assignments");
    buttons.buttons = (1..=count)
        .map(|number| ButtonCaps {
            id: format!("b{number}"),
            label: button_label(pid, count, number),
            extra: Extra::new(),
        })
        .collect();
    // Every action a button can take, so the host can offer a picker. Macro
    // entries point at the macro setting so their names can follow edits.
    buttons.options = ACTIONS
        .iter()
        .chain(SHORTCUTS.iter())
        .map(|(value, label)| option(value, label))
        .collect();
    for slot in 1..=caps.slots {
        let mut entry = option(&format!("macro:{slot}"), &format!("Macro {slot}"));
        entry.extra.insert(
            "label_from".to_owned(),
            json!({"setting": MACROS_KEY, "id": slot.to_string(), "field": "name"}),
        );
        buttons.options.push(entry);
    }
    buttons.extra.insert(
        "custom_hint".to_owned(),
        json!("key:ctrl+shift+a, mouse:left, macro:1, disabled"),
    );

    buttons
        .extra
        .insert("keys".to_owned(), json!(script::supported_keys()));

    let mut macros = SettingCaps::new(SettingKind::Other("macro_editor".to_owned()), "Macros");
    macros.buttons = (1..=caps.slots)
        .map(|slot| ButtonCaps {
            id: slot.to_string(),
            label: format!("Macro {slot}"),
            extra: Extra::new(),
        })
        .collect();
    macros
        .extra
        .insert("modes".to_owned(), macro_model::modes());
    macros
        .extra
        .insert("step_kinds".to_owned(), macro_model::step_kinds());
    macros
        .extra
        .insert("mouse_buttons".to_owned(), macro_model::mouse_buttons());
    macros
        .extra
        .insert("limits".to_owned(), macro_model::limits());
    macros
        .extra
        .insert("keys".to_owned(), json!(script::supported_keys()));

    vec![
        (BUTTONS_KEY.to_owned(), buttons),
        (MACROS_KEY.to_owned(), macros),
    ]
}

/// Read the active profile's bindings and the macro slots.
pub fn read_state<T: HidppTransport>(
    device: &mut Device<T>,
    caps: &Caps,
) -> Result<State, HidppError> {
    let (_, sector) = active_profile_sector(device, &caps.description)?;
    let bindings = onboard::parse_bindings(&sector, usize::from(caps.description.button_count))?;
    let base = caps.description.first_macro_sector();
    let mut buttons = Map::new();
    for (index, binding) in bindings.into_iter().enumerate() {
        buttons.insert(
            format!("b{}", index + 1),
            JsonValue::String(script::format_action(binding, base, caps.slots)),
        );
    }

    let saved = macro_model::Store::open().load();
    let mut macros = Map::new();
    for slot in 1..=caps.slots {
        let data = onboard::read_sector(device, &caps.description, base + slot - 1)?;
        let value = if onboard::sector_crc_ok(&data) {
            match decode_macro(&data) {
                Ok(ops) => macro_model::describe(&ops, saved.get(&slot.to_string())),
                Err(_) => macro_model::unreadable(),
            }
        } else {
            // Never written, or written by another tool: show it as empty.
            macro_model::empty()
        };
        macros.insert(slot.to_string(), value);
    }
    Ok(State {
        buttons: JsonValue::Object(buttons),
        macros: JsonValue::Object(macros),
    })
}

fn reject(message: impl Into<String>) -> ModuleError {
    ModuleError::Rejected(message.into())
}

pub(crate) fn hardware_error(error: HidppError, action: &str) -> ModuleError {
    match error {
        HidppError::Verify(message) => {
            ModuleError::Rejected(format!("{action}: {message}; the device may need a replug"))
        }
        HidppError::PermissionDenied => {
            ModuleError::Busy("permission denied opening the device".to_owned())
        }
        HidppError::NoReply | HidppError::Io(_) => {
            ModuleError::Busy(format!("device did not answer while trying to {action}"))
        }
        HidppError::Unsupported => {
            ModuleError::Unsupported(format!("device does not support {action}"))
        }
        HidppError::Error(code) => {
            ModuleError::Rejected(format!("device rejected {action} with error {code:#04x}"))
        }
        HidppError::Short => {
            ModuleError::Rejected(format!("device sent a malformed reply for {action}"))
        }
    }
}

/// Apply `onboard.buttons`. Returns the full decoded button map.
pub fn apply_buttons<T: HidppTransport>(
    device: &mut Device<T>,
    caps: &Caps,
    value: &JsonValue,
) -> Result<State, ModuleError> {
    let changes = value
        .as_object()
        .ok_or_else(|| reject("button assignments must be an object like {\"b4\": \"macro:1\"}"))?;
    if changes.is_empty() {
        return Err(reject("no buttons given"));
    }
    let count = usize::from(caps.description.button_count);
    let base = caps.description.first_macro_sector();

    // Validate everything before touching the device.
    let mut edits = Vec::new();
    for (id, action) in changes {
        let number: usize = id
            .strip_prefix('b')
            .and_then(|digits| digits.parse().ok())
            .filter(|number| (1..=count).contains(number))
            .ok_or_else(|| reject(format!("unknown button {id:?} (b1..b{count})")))?;
        let text = action
            .as_str()
            .ok_or_else(|| reject(format!("action for {id} must be a string")))?;
        let binding = script::parse_action(text, base, caps.slots).map_err(reject)?;
        edits.push((number - 1, binding));
    }

    let (sector_id, original) = active_profile_sector(device, &caps.description)
        .map_err(|error| hardware_error(error, "read the active profile"))?;
    let mut edited = original.clone();
    for (button, binding) in &edits {
        onboard::set_binding(&mut edited, count, *button, *binding)
            .map_err(|error| hardware_error(error, "edit the profile"))?;
    }

    // A mouse with no left click is hard to put right again.
    let bindings = onboard::parse_bindings(&edited, count)
        .map_err(|error| hardware_error(error, "decode the profile"))?;
    if !bindings.contains(&Binding::Mouse(0x0001)) {
        return Err(reject(
            "refusing to leave the mouse without a left-click button",
        ));
    }

    seal_sector(&mut edited);
    if edited != original {
        onboard::write_sector(device, &caps.description, sector_id, &edited)
            .map_err(|error| hardware_error(error, "write the profile"))?;
    }
    read_state(device, caps).map_err(|error| hardware_error(error, "read back the profile"))
}

/// Apply `onboard.macros`. Returns the full decoded state.
pub fn apply_macros<T: HidppTransport>(
    device: &mut Device<T>,
    caps: &Caps,
    value: &JsonValue,
) -> Result<State, ModuleError> {
    let changes = value
        .as_object()
        .ok_or_else(|| reject("macros must be an object like {\"1\": \"a+b\"}"))?;
    if changes.is_empty() {
        return Err(reject("no macro slots given"));
    }
    let base = caps.description.first_macro_sector();
    let size = usize::from(caps.description.sector_size);

    let mut sectors = BTreeMap::new();
    // Structured edits to remember (`Some`) and plain script edits that make an
    // old structured record stale (`None`).
    let mut remember: BTreeMap<String, Option<JsonValue>> = BTreeMap::new();
    for (slot, entry) in changes {
        let number: u8 = slot
            .parse()
            .ok()
            .filter(|number| (1..=caps.slots).contains(number))
            .ok_or_else(|| reject(format!("unknown macro slot {slot:?} (1..={})", caps.slots)))?;
        let (text, structured) = match entry {
            JsonValue::String(text) => (text.clone(), None),
            JsonValue::Object(_) => {
                let text = macro_model::to_script(entry)
                    .map_err(|error| reject(format!("macro {slot}: {error}")))?;
                let mut saved = entry.clone();
                if let Some(object) = saved.as_object_mut() {
                    object.remove("script");
                    object.remove("unreadable");
                }
                (text, Some(saved))
            }
            _ => {
                return Err(reject(format!(
                    "macro {slot} must be script text or a macro object"
                )));
            }
        };
        let ops = script::parse_script(&text)
            .map_err(|error| reject(format!("macro {slot}: {error}")))?;
        let sector = macro_sector(&ops, size)
            .map_err(|_| reject(format!("macro {slot} is too long for one sector")))?;
        sectors.insert(base + number - 1, sector);
        remember.insert(slot.clone(), structured);
    }

    // Guards before anything is written: no profile may live in the macro
    // sectors, and a macro this module did not write is dumped first.
    let directory = onboard::read_sector(device, &caps.description, 0)
        .map_err(|error| hardware_error(error, "read profile directory"))?;
    if macro_model::directory_points_into(&directory, base, caps.slots) {
        return Err(reject(
            "the profile directory has a profile stored in the macro sectors; \
             refusing to overwrite it",
        ));
    }
    let store = macro_model::Store::open();
    let known = store.load();
    for sector_id in sectors.keys() {
        let old = onboard::read_sector(device, &caps.description, *sector_id)
            .map_err(|error| hardware_error(error, "read macro slot"))?;
        let slot = (sector_id - base + 1).to_string();
        if macro_model::foreign_macro(&old, known.get(&slot)) {
            let path = store.dump_sector(*sector_id, &old).map_err(|error| {
                reject(format!(
                    "macro slot {slot} holds a macro this app did not write, and \
                     saving a copy of it first failed ({error}); nothing was changed"
                ))
            })?;
            eprintln!(
                "logitech-hidpp: kept a copy of the old macro slot {slot} at {}",
                path.display()
            );
        }
    }

    for (sector_id, sector) in sectors {
        onboard::write_sector(device, &caps.description, sector_id, &sector)
            .map_err(|error| hardware_error(error, "write macro"))?;
    }

    let mut saved = known;
    for (slot, structured) in remember {
        match structured {
            Some(value) => {
                saved.insert(slot, value);
            }
            None => {
                saved.remove(&slot);
            }
        }
    }
    store.save(&saved);
    read_state(device, caps).map_err(|error| hardware_error(error, "read back the macros"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use charlotte_hidpp::features::onboard::{MacroOp, macro_sector, seal_sector};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// A G502-shaped mouse memory answering the onboard functions.
    struct Inner {
        memory: Vec<u8>,
        pending: Option<(usize, usize)>,
        writes_to: Vec<u8>,
    }

    struct Sim(Rc<RefCell<Inner>>);

    fn sim(directory_profile_sector: u8) -> (Sim, Rc<RefCell<Inner>>) {
        let mut memory = vec![0xffu8; 16 * 256];
        let mut directory = vec![0xffu8; 256];
        for (at, sector) in [1u8, 2, directory_profile_sector].iter().enumerate() {
            directory[at * 4..at * 4 + 4].copy_from_slice(&[0, *sector, 1, 0]);
        }
        directory[12..16].copy_from_slice(&[0xff, 0xff, 0, 0]);
        seal_sector(&mut directory);
        memory[..256].copy_from_slice(&directory);
        for profile in 1..=2usize {
            let mut sector = vec![0xffu8; 256];
            for button in 0..11usize {
                let at = 32 + button * 4;
                sector[at..at + 4].copy_from_slice(&[0x80, 0x01, 0x00, 1]);
            }
            seal_sector(&mut sector);
            memory[profile * 256..(profile + 1) * 256].copy_from_slice(&sector);
        }
        let inner = Rc::new(RefCell::new(Inner {
            memory,
            pending: None,
            writes_to: Vec::new(),
        }));
        (Sim(Rc::clone(&inner)), inner)
    }

    impl HidppTransport for Sim {
        fn request(&mut self, report: &[u8], _timeout_ms: i32) -> Result<Vec<u8>, HidppError> {
            let mut inner = self.0.borrow_mut();
            let (feature, function) = (report[2], report[3] >> 4);
            let params = &report[4..];
            let reply = |out: &[u8]| {
                let mut bytes = vec![0x11, report[1], report[2], report[3]];
                bytes.extend_from_slice(out);
                bytes.resize(20, 0);
                Ok(bytes)
            };
            if feature == 0 {
                return reply(&[12, 0, 1]);
            }
            match function {
                4 => reply(&[0, 1]),
                5 => {
                    let sector = usize::from(u16::from_be_bytes([params[0], params[1]]));
                    let offset = usize::from(u16::from_be_bytes([params[2], params[3]]));
                    let at = sector * 256 + offset;
                    reply(&inner.memory[at..at + 16])
                }
                6 => {
                    let sector = usize::from(u16::from_be_bytes([params[0], params[1]]));
                    inner.writes_to.push(sector as u8);
                    inner.pending = Some((sector * 256, 0));
                    reply(&[])
                }
                7 => {
                    let (base, done) = inner.pending.expect("started");
                    inner.memory[base + done..base + done + 16].copy_from_slice(&params[..16]);
                    inner.pending = Some((base, done + 16));
                    reply(&[])
                }
                8 => {
                    inner.pending = None;
                    reply(&[])
                }
                other => panic!("unexpected function {other}"),
            }
        }
    }

    fn caps() -> Caps {
        Caps {
            description: onboard::parse_description(&[1, 2, 1, 5, 5, 11, 16, 1, 0, 10, 1])
                .expect("description"),
            slots: 4,
        }
    }

    fn hand_made(key: u8) -> Vec<MacroOp> {
        vec![
            MacroOp::KeyDown { modifiers: 0, key },
            MacroOp::Delay(20),
            MacroOp::KeyUp { modifiers: 0, key },
        ]
    }

    #[test]
    fn a_profile_inside_the_macro_sectors_blocks_every_macro_write() {
        let (transport, inner) = sim(7);
        let before = inner.borrow().memory.clone();
        let mut device = Device::at(transport, 0xff);
        let error = apply_macros(&mut device, &caps(), &json!({"1": "a"})).unwrap_err();
        assert!(format!("{error:?}").contains("macro sectors"), "{error:?}");
        assert!(
            inner.borrow().writes_to.is_empty(),
            "nothing may be written"
        );
        assert_eq!(inner.borrow().memory, before);
    }

    #[test]
    fn a_macro_this_app_did_not_write_is_dumped_before_it_is_replaced() {
        let dir = std::env::temp_dir().join(format!("charlotte-apply-{}", std::process::id()));
        // SAFETY: only this test in the module touches the environment.
        unsafe { std::env::set_var("CHARLOTTE_DATA_DIR", &dir) };
        let (transport, inner) = sim(3);
        let old = macro_sector(&hand_made(0x05), 256).unwrap();
        inner.borrow_mut().memory[6 * 256..7 * 256].copy_from_slice(&old);
        let mut device = Device::at(transport, 0xff);
        apply_macros(&mut device, &caps(), &json!({"1": "a"})).expect("applies");
        let dumps: Vec<_> = std::fs::read_dir(dir.join("module-data/logitech-hidpp/macro-backups"))
            .expect("dump directory")
            .collect();
        assert_eq!(dumps.len(), 1);
        let kept = std::fs::read(dumps[0].as_ref().unwrap().path()).unwrap();
        assert_eq!(kept, old, "the old sector is kept byte for byte");
        assert_eq!(
            inner.borrow().writes_to,
            vec![6],
            "only that macro sector is written"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn labels_claim_only_what_was_observed() {
        let label = |number| button_label(0xc08b, 11, number);
        assert_eq!(label(9), "DPI / profile cycle");
        for number in [6, 7, 8] {
            assert_eq!(label(number), format!("Button {number}"));
        }
        assert_eq!(label(10), "Wheel tilt right");
        // A different mouse gets no guessed names at all.
        assert_eq!(button_label(0x1234, 11, 9), "Button 9");
    }

    #[test]
    fn only_verified_keyboard_shortcuts_are_offered() {
        let offered: Vec<&str> = SHORTCUTS.iter().map(|(value, _)| *value).collect();
        assert_eq!(
            offered,
            ["key:ctrl+c", "key:ctrl+v", "key:ctrl+x", "key:ctrl+z"]
        );
        assert!(script::parse_action("key:alt+tab", 6, 4).is_err());
        assert!(script::parse_action("key:super+a", 6, 4).is_err());
    }

    #[test]
    fn the_picker_offers_no_unverified_special_actions() {
        let offered: Vec<&str> = ACTIONS.iter().map(|(value, _)| *value).collect();
        for hidden in [
            "special:cycle_dpi",
            "special:default_dpi",
            "special:next_profile",
            "special:prev_profile",
            "special:gshift",
        ] {
            assert!(!offered.contains(&hidden), "{hidden}");
            // Still accepted when typed in the advanced field.
            assert!(script::parse_action(hidden, 6, 4).is_ok(), "{hidden}");
        }
        // Every offered action still compiles.
        for (value, _) in ACTIONS.iter() {
            assert!(script::parse_action(value, 6, 4).is_ok(), "{value}");
        }
    }
}
