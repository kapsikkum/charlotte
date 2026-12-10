//! Per-key lighting (`lighting.keys`, a `matrix` setting) for `0x8080`.
//!
//! The layout is the G512's physical grid: six rows (function, number,
//! QWERTY, ASDF, ZXCV, bottom) holding its 104 keys. Key identities are USB
//! HID usages (keyboard page); the row breaks and per-row counts match both
//! the probed live ids on the G512 (111 keyboard ids: the 104 physical keys
//! plus seven firmware-enumerated extras with no key) and the key grid in
//! `tools/wireframes/overlays.py`, which was read off the product photo.
//! Only keys the device actually enumerated enter the layout, and the
//! setting is declared only for a pid with a verified mapping, so an
//! unknown device never gets a guessed grid.

use std::collections::{BTreeMap, BTreeSet};

use charlotte_device_core::{Extra, LedKey, LedLayout, ModuleError};
use charlotte_hidpp::features::lighting::Rgb;
use charlotte_hidpp::features::perkey::{KeyColor, PerKeyState};
use serde_json::{Map, Value as JsonValue};

/// Setting key for the per-key matrix.
pub const SETTING_KEY: &str = "lighting.keys";

/// USB pid of the G512, the device this mapping was verified on.
const G512_PID: u16 = 0xc33c;

/// Keyboard key type under `0x8080`.
const KEYBOARD_TYPE: u16 = 0x0001;

struct NamedKey {
    usage: u8,
    name: &'static str,
}

fn named(usage: u8, name: &'static str) -> NamedKey {
    NamedKey { usage, name }
}

/// The G512's 104 physical keys by row, left to right. Usages are USB HID
/// keyboard-page codes. Row counts are 16, 21, 21, 16, 17, 13.
fn g512_rows() -> Vec<Vec<NamedKey>> {
    let function: Vec<NamedKey> = std::iter::once(named(41, "esc"))
        .chain((1..=12u8).map(|n| NamedKey {
            usage: 57 + n,
            name: match n {
                1 => "f1",
                2 => "f2",
                3 => "f3",
                4 => "f4",
                5 => "f5",
                6 => "f6",
                7 => "f7",
                8 => "f8",
                9 => "f9",
                10 => "f10",
                11 => "f11",
                _ => "f12",
            },
        }))
        .chain([named(70, "print"), named(71, "scroll"), named(72, "pause")])
        .collect();

    let digits: Vec<NamedKey> = (1..=10u8)
        .map(|n| NamedKey {
            usage: 29 + n,
            name: match n {
                1 => "1",
                2 => "2",
                3 => "3",
                4 => "4",
                5 => "5",
                6 => "6",
                7 => "7",
                8 => "8",
                9 => "9",
                _ => "0",
            },
        })
        .collect();
    let number: Vec<NamedKey> = std::iter::once(named(53, "grave"))
        .chain(digits)
        .chain([
            named(45, "minus"),
            named(46, "equal"),
            named(42, "backspace"),
            named(73, "insert"),
            named(74, "home"),
            named(75, "pgup"),
            named(83, "numlock"),
            named(84, "kp_div"),
            named(85, "kp_mul"),
            named(86, "kp_minus"),
        ])
        .collect();

    // QWERTY row left to right: q w e r t y u i o p, then [ ] \.
    let qwerty_letters: [(u8, &str); 10] = [
        (20, "q"),
        (26, "w"),
        (8, "e"),
        (21, "r"),
        (23, "t"),
        (28, "y"),
        (24, "u"),
        (12, "i"),
        (18, "o"),
        (19, "p"),
    ];
    let qwerty: Vec<NamedKey> = std::iter::once(named(43, "tab"))
        .chain(
            qwerty_letters
                .iter()
                .map(|(usage, name)| named(*usage, name)),
        )
        .chain([
            named(47, "lbracket"),
            named(48, "rbracket"),
            named(49, "backslash"),
            named(76, "delete"),
            named(77, "end"),
            named(78, "pgdn"),
            named(95, "kp7"),
            named(96, "kp8"),
            named(97, "kp9"),
            named(87, "kp_plus"),
        ])
        .collect();

    // ASDF row left to right: a s d f g h j k l, then ; '.
    let asdf_letters: [(u8, &str); 9] = [
        (4, "a"),
        (22, "s"),
        (7, "d"),
        (9, "f"),
        (10, "g"),
        (11, "h"),
        (13, "j"),
        (14, "k"),
        (15, "l"),
    ];
    let asdf: Vec<NamedKey> = std::iter::once(named(57, "caps"))
        .chain(asdf_letters.iter().map(|(usage, name)| named(*usage, name)))
        .chain([
            named(51, "semicolon"),
            named(52, "apostrophe"),
            named(40, "enter"),
            named(92, "kp4"),
            named(93, "kp5"),
            named(94, "kp6"),
        ])
        .collect();

    // ZXCV row left to right: z x c v b n m, then , . /.
    let zxcv_letters: [(u8, &str); 7] = [
        (29, "z"),
        (27, "x"),
        (6, "c"),
        (25, "v"),
        (5, "b"),
        (17, "n"),
        (16, "m"),
    ];
    let zxcv: Vec<NamedKey> = std::iter::once(named(225, "lshift"))
        .chain(zxcv_letters.iter().map(|(usage, name)| named(*usage, name)))
        .chain([
            named(54, "comma"),
            named(55, "dot"),
            named(56, "slash"),
            named(229, "rshift"),
            named(82, "up"),
            named(89, "kp1"),
            named(90, "kp2"),
            named(91, "kp3"),
            named(88, "kp_enter"),
        ])
        .collect();

    let bottom: Vec<NamedKey> = [
        named(224, "lctrl"),
        named(227, "lwin"),
        named(226, "lalt"),
        named(44, "space"),
        named(230, "ralt"),
        named(231, "rwin"),
        named(101, "menu"),
        named(228, "rctrl"),
        named(80, "left"),
        named(81, "down"),
        named(79, "right"),
        named(98, "kp0"),
        named(99, "kp_dot"),
    ]
    .into_iter()
    .collect();

    vec![function, number, qwerty, asdf, zxcv, bottom]
}

fn g512_name(usage: u8) -> Option<&'static str> {
    g512_rows()
        .iter()
        .flatten()
        .find(|key| key.usage == usage)
        .map(|key| key.name)
}

/// Stable id for one probed key in state maps and apply values.
///
/// Mapped G512 keys use their key name. Every other probed key uses a
/// scheme that claims no identity: `u<usage>` on the keyboard type,
/// `ind<usage>` on the indicator type, `t<type>u<usage>` elsewhere.
pub fn id_for(pid: u16, key: &KeyColor) -> String {
    match key.key_type {
        KEYBOARD_TYPE if pid == G512_PID => match g512_name(key.key_id) {
            Some(name) => name.to_owned(),
            None => format!("u{}", key.key_id),
        },
        KEYBOARD_TYPE => format!("u{}", key.key_id),
        0x0040 => format!("ind{}", key.key_id),
        other => format!("t{other:02x}u{}", key.key_id),
    }
}

/// Every probed key by its state id. Colliding ids keep the first key.
pub fn probed_ids(pid: u16, state: &PerKeyState) -> BTreeMap<String, (u16, u8)> {
    let mut ids = BTreeMap::new();
    for key in state.all_keys() {
        ids.entry(id_for(pid, &key))
            .or_insert((key.key_type, key.key_id));
    }
    ids
}

/// The matrix layout for a probed state, when this pid has a verified
/// physical mapping. Only mapped keys the device enumerated are placed.
pub fn layout_for(pid: u16, state: &PerKeyState) -> Option<LedLayout> {
    if pid != G512_PID {
        return None;
    }
    let probed: BTreeSet<u8> = state
        .types
        .iter()
        .filter(|state| state.key_type == KEYBOARD_TYPE)
        .flat_map(|state| state.keys.iter().map(|key| key.key_id))
        .collect();
    let rows = g512_rows();
    let mut keys = Vec::new();
    for (row, row_keys) in rows.iter().enumerate() {
        for (col, named_key) in row_keys.iter().enumerate() {
            if probed.contains(&named_key.usage) {
                keys.push(LedKey {
                    row: row as u16,
                    col: col as u16,
                    id: Some(named_key.name.to_owned()),
                    extra: Extra::new(),
                });
            }
        }
    }
    if keys.is_empty() {
        return None;
    }
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0) as u16;
    Some(LedLayout {
        rows: rows.len() as u16,
        cols,
        keys,
        extra: Extra::new(),
    })
}

/// State value for the matrix setting: probed id → `#rrggbb` for every key
/// that is not black. Black keys are absent, which is how the host matrix
/// renders an unlit cell.
pub fn state_json(pid: u16, state: &PerKeyState) -> JsonValue {
    let mut object = Map::new();
    for key in state.all_keys() {
        if key.color.r == 0 && key.color.g == 0 && key.color.b == 0 {
            continue;
        }
        object.insert(id_for(pid, &key), JsonValue::String(key.color.to_hex()));
    }
    JsonValue::Object(object)
}

fn parse_color(value: &JsonValue) -> Option<Rgb> {
    match value {
        JsonValue::String(text) => Rgb::parse(text),
        JsonValue::Object(object) => object
            .get("color")
            .and_then(JsonValue::as_str)
            .and_then(Rgb::parse),
        _ => None,
    }
}

/// Plan an apply for `lighting.keys`.
///
/// The value is the complete desired map for layout keys: listed keys are
/// written with their colour and layout keys absent from the map are
/// written black, which is what the host matrix toggle-off sends. Keys
/// outside the layout (firmware extras, indicators) are written only when
/// listed. Unknown ids and bad colours are rejected before anything is
/// written.
pub fn plan_apply(
    pid: u16,
    state: &PerKeyState,
    value: &JsonValue,
) -> Result<Vec<KeyColor>, ModuleError> {
    let object = value
        .as_object()
        .ok_or_else(|| ModuleError::Rejected("per-key value must be an object".to_owned()))?;
    let probed = probed_ids(pid, state);
    let mut updates: Vec<KeyColor> = Vec::new();
    for (id, color_value) in object {
        let (key_type, key_id) = probed
            .get(id)
            .copied()
            .ok_or_else(|| ModuleError::Rejected(format!("unknown per-key id {id:?}")))?;
        let color = parse_color(color_value)
            .ok_or_else(|| ModuleError::Rejected(format!("bad colour for {id:?}")))?;
        updates.push(KeyColor {
            key_type,
            key_id,
            color,
        });
    }

    if pid == G512_PID {
        let probed_keyboard: BTreeSet<u8> = state
            .types
            .iter()
            .filter(|state| state.key_type == KEYBOARD_TYPE)
            .flat_map(|state| state.keys.iter().map(|key| key.key_id))
            .collect();
        for row in g512_rows() {
            for named_key in row {
                if probed_keyboard.contains(&named_key.usage)
                    && !object.contains_key(named_key.name)
                {
                    updates.push(KeyColor {
                        key_type: KEYBOARD_TYPE,
                        key_id: named_key.usage,
                        color: Rgb { r: 0, g: 0, b: 0 },
                    });
                }
            }
        }
    }
    Ok(updates)
}

#[cfg(test)]
mod tests {
    use super::*;
    use charlotte_hidpp::features::perkey::PerKeyTypeState;
    use serde_json::json;

    fn black(key_type: u16, key_id: u8) -> KeyColor {
        KeyColor {
            key_type,
            key_id,
            color: Rgb { r: 0, g: 0, b: 0 },
        }
    }

    /// The G512's probed keyboard ids (111) plus indicator ids (5), as read
    /// from the device: usages 4..=101, 135..=139, 224..=231 and 1..=5.
    fn g512_state() -> PerKeyState {
        let mut keyboard: Vec<KeyColor> = (4..=101u8).map(|id| black(0x0001, id)).collect();
        keyboard.extend((135..=139u8).map(|id| black(0x0001, id)));
        keyboard.extend((224..=231u8).map(|id| black(0x0001, id)));
        PerKeyState {
            types: vec![
                PerKeyTypeState {
                    key_type: 0x0001,
                    reported_count: 104,
                    keys: keyboard,
                },
                PerKeyTypeState {
                    key_type: 0x0040,
                    reported_count: 3,
                    keys: (1..=5u8).map(|id| black(0x0040, id)).collect(),
                },
            ],
        }
    }

    #[test]
    fn layout_places_the_104_physical_keys_in_six_rows() {
        let layout = layout_for(G512_PID, &g512_state()).expect("layout");
        assert_eq!((layout.rows, layout.cols), (6, 21));
        assert_eq!(layout.keys.len(), 104);

        let at = |row: u16, col: u16| {
            layout
                .keys
                .iter()
                .find(|key| key.row == row && key.col == col)
                .and_then(|key| key.id.clone())
        };
        assert_eq!(at(0, 0).as_deref(), Some("esc"));
        assert_eq!(at(0, 1).as_deref(), Some("f1"));
        assert_eq!(at(0, 15).as_deref(), Some("pause"));
        assert_eq!(at(1, 0).as_deref(), Some("grave"));
        assert_eq!(at(1, 13).as_deref(), Some("backspace"));
        assert_eq!(at(1, 20).as_deref(), Some("kp_minus"));
        assert_eq!(at(2, 1).as_deref(), Some("q"));
        assert_eq!(at(2, 20).as_deref(), Some("kp_plus"));
        assert_eq!(at(3, 1).as_deref(), Some("a"));
        assert_eq!(at(3, 12).as_deref(), Some("enter"));
        assert_eq!(at(4, 0).as_deref(), Some("lshift"));
        assert_eq!(at(4, 12).as_deref(), Some("up"));
        assert_eq!(at(5, 3).as_deref(), Some("space"));
        assert_eq!(at(5, 7).as_deref(), Some("rctrl"));
        assert_eq!(at(5, 12).as_deref(), Some("kp_dot"));
        assert_eq!(at(0, 16), None);

        let cells: BTreeSet<(u16, u16)> =
            layout.keys.iter().map(|key| (key.row, key.col)).collect();
        assert_eq!(cells.len(), 104, "no two keys share a cell");
        let ids: BTreeSet<&str> = layout
            .keys
            .iter()
            .filter_map(|key| key.id.as_deref())
            .collect();
        assert_eq!(ids.len(), 104, "ids are unique");
    }

    #[test]
    fn layout_row_counts_match_the_wireframe_grid() {
        let layout = layout_for(G512_PID, &g512_state()).unwrap();
        let mut counts = vec![0u16; 6];
        for key in &layout.keys {
            counts[key.row as usize] += 1;
        }
        assert_eq!(counts, [16, 21, 21, 16, 17, 13]);
    }

    #[test]
    fn unmapped_probed_keys_get_generic_ids_outside_the_layout() {
        let state = g512_state();
        let ids = probed_ids(G512_PID, &state);
        for extra in ["u50", "u100", "u135", "u139"] {
            assert!(ids.contains_key(extra), "{extra} is probed");
        }
        for indicator in ["ind1", "ind5"] {
            assert!(ids.contains_key(indicator), "{indicator} is probed");
        }
        let layout = layout_for(G512_PID, &state).unwrap();
        let layout_ids: BTreeSet<&str> = layout
            .keys
            .iter()
            .filter_map(|key| key.id.as_deref())
            .collect();
        assert!(!layout_ids.contains("u50"));
        assert!(!layout_ids.contains("ind1"));
    }

    #[test]
    fn unknown_pid_gets_no_layout() {
        assert!(layout_for(0xc099, &g512_state()).is_none());
        let empty = PerKeyState { types: Vec::new() };
        assert!(layout_for(G512_PID, &empty).is_none());
    }

    #[test]
    fn state_json_omits_black_keys() {
        let mut state = g512_state();
        state.types[0].keys[0].color = Rgb {
            r: 0xff,
            g: 0x00,
            b: 0xff,
        };
        let value = state_json(G512_PID, &state);
        assert_eq!(value, json!({"a": "#ff00ff"}));
    }

    #[test]
    fn apply_writes_listed_keys_and_blacks_absent_layout_keys() {
        let state = g512_state();
        let updates = plan_apply(G512_PID, &state, &json!({"a": "#00ff00"})).unwrap();
        // One listed key plus 103 layout blackouts; extras untouched.
        assert_eq!(updates.len(), 104);
        let a = updates.iter().find(|key| key.key_id == 4).unwrap();
        assert_eq!(a.color, Rgb { r: 0, g: 255, b: 0 });
        assert!(updates.iter().all(|key| key.key_type == 0x0001));
        assert!(!updates.iter().any(|key| key.key_id == 135));
        assert!(!updates.iter().any(|key| key.key_type == 0x0040));
    }

    #[test]
    fn apply_accepts_clearing_everything_and_named_colours() {
        let state = g512_state();
        let updates = plan_apply(G512_PID, &state, &json!({})).unwrap();
        assert_eq!(updates.len(), 104);
        assert!(updates.iter().all(|key| key.color.r == 0));

        let updates = plan_apply(G512_PID, &state, &json!({"esc": {"color": "#102030"}})).unwrap();
        let esc = updates
            .iter()
            .find(|key| key.key_id == 41)
            .expect("esc written");
        assert_eq!(
            esc.color,
            Rgb {
                r: 0x10,
                g: 0x20,
                b: 0x30
            }
        );
    }

    #[test]
    fn apply_rejects_unknown_ids_and_bad_colours_before_writing() {
        let state = g512_state();
        assert!(plan_apply(G512_PID, &state, &json!({"bogus": "#ffffff"})).is_err());
        assert!(plan_apply(G512_PID, &state, &json!({"a": "red"})).is_err());
        assert!(plan_apply(G512_PID, &state, &json!({"a": 3})).is_err());
        assert!(plan_apply(G512_PID, &state, &json!(["a"])).is_err());
    }
}
