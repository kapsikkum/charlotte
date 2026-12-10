//! Text forms for button actions and macros.
//!
//! Macro script: statements separated by `;`, some with a `{ ... }` body.
//!
//! * `a+b` presses the keys in order, holds them (20 ms by default), releases
//!   them in reverse.
//! * `down:x` / `up:x` press or release one key.
//! * `delay 50` or `50ms` wait that many milliseconds (1..=65535).
//! * `hold 100ms` sets how long later chords stay pressed in this scope.
//! * `repeat 5 interval 50ms { f12 }` runs the body 5 times. `interval` is the
//!   period from the start of one run to the start of the next.
//! * `while pressed interval 50ms hold 10ms { f12 }` repeats while the button is
//!   held. It must be the whole macro.
//! * `toggle interval 50ms { f12 }` starts on one press and stops on the next. It
//!   must be the whole macro.
//! * `hold f14 until release` holds the keys for as long as the button is
//!   down. It must be the whole macro.
//!
//! The device repeats a whole macro, so `while pressed` and `toggle` are encoded
//! as the body followed by one control opcode. `repeat` is unrolled, so the
//! result has to fit one sector.
//!
//! * `click:left`, `mousedown:left` and `mouseup:left` click, press or release a
//!   mouse button (left, right, middle, back, forward). Only the buttons listed
//!   in [`VERIFIED_MOUSE_BUTTONS`] compile; the others are refused with a reason
//!   because their opcodes have not been confirmed on hardware.
//!
//! Button action: `mouse:left|right|middle|back|forward|<n>|0x<mask>`,
//! `key:f13`, `special:<name>`, `macro:<slot>`, `disabled`.

use charlotte_hidpp::features::onboard::{Binding, MacroOp};

/// Milliseconds between the press and release of a chord.
const CHORD_HOLD_MS: u16 = 20;

const MODIFIERS: [(&str, u8, u8); 8] = [
    ("ctrl", 0x01, 0xe0),
    ("shift", 0x02, 0xe1),
    ("alt", 0x04, 0xe2),
    ("super", 0x08, 0xe3),
    ("rctrl", 0x10, 0xe4),
    ("rshift", 0x20, 0xe5),
    ("ralt", 0x40, 0xe6),
    ("rsuper", 0x80, 0xe7),
];

const NAMED_KEYS: [(&str, u8); 28] = [
    ("enter", 0x28),
    ("esc", 0x29),
    ("backspace", 0x2a),
    ("tab", 0x2b),
    ("space", 0x2c),
    ("minus", 0x2d),
    ("equals", 0x2e),
    ("capslock", 0x39),
    ("printscreen", 0x46),
    ("pause", 0x48),
    ("insert", 0x49),
    ("home", 0x4a),
    ("pageup", 0x4b),
    ("delete", 0x4c),
    ("end", 0x4d),
    ("pagedown", 0x4e),
    ("right", 0x4f),
    ("left", 0x50),
    ("down", 0x51),
    ("up", 0x52),
    ("comma", 0x36),
    ("period", 0x37),
    ("slash", 0x38),
    ("semicolon", 0x33),
    ("quote", 0x34),
    ("grave", 0x35),
    ("lbracket", 0x2f),
    ("rbracket", 0x30),
];

const SPECIALS: [(&str, u8); 12] = [
    ("noop", 0x00),
    ("tilt_left", 0x01),
    ("tilt_right", 0x02),
    ("next_dpi", 0x03),
    ("prev_dpi", 0x04),
    ("cycle_dpi", 0x05),
    ("default_dpi", 0x06),
    ("shift_dpi", 0x07),
    ("next_profile", 0x08),
    ("prev_profile", 0x09),
    ("cycle_profile", 0x0a),
    ("gshift", 0x0b),
];

const MOUSE_NAMES: [(&str, u16); 5] = [
    ("left", 0x0001),
    ("right", 0x0002),
    ("middle", 0x0004),
    ("back", 0x0008),
    ("forward", 0x0010),
];

/// Mouse buttons whose macro opcodes have been confirmed on a real mouse.
/// Confirmed on a G502 HERO with evdev capture (see CLEANROOM.md): opcodes
/// `0x41`/`0x42` with masks 1, 2, 4, 8 and 0x10 produced the matching button
/// down/up events with the requested timing. List a button here only after it
/// was seen to press and release correctly.
pub const VERIFIED_MOUSE_BUTTONS: &[&str] = &["left", "right", "middle", "back", "forward"];

/// Mouse button names a macro may use on this build, in display order.
pub fn macro_mouse_buttons() -> Vec<String> {
    MOUSE_NAMES
        .iter()
        .filter(|(name, _)| VERIFIED_MOUSE_BUTTONS.contains(name))
        .map(|(name, _)| (*name).to_owned())
        .collect()
}

/// Bit mask of one mouse button for a macro step, or why it is not allowed.
fn macro_mouse_mask(name: &str) -> Result<u16, String> {
    mouse_mask_in(name, VERIFIED_MOUSE_BUTTONS)
}

fn mouse_mask_in(name: &str, verified: &[&str]) -> Result<u16, String> {
    let name = name.trim();
    let (label, mask) = MOUSE_NAMES
        .iter()
        .find(|(label, _)| *label == name)
        .ok_or_else(|| {
            format!("unknown mouse button {name:?} (use left, right, middle, back or forward)")
        })?;
    if verified.contains(label) {
        Ok(*mask)
    } else {
        Err(format!(
            "the {label} mouse button cannot be stored in a macro: the mouse's button opcodes \
             have not been verified on hardware yet"
        ))
    }
}

/// HID usage id for a key name, `None` when unknown. Modifier names are keys too.
pub fn key_usage(name: &str) -> Option<u8> {
    let name = name.trim().to_ascii_lowercase();
    if let Some((_, _, usage)) = MODIFIERS.iter().find(|(label, _, _)| *label == name) {
        return Some(*usage);
    }
    if let Some((_, usage)) = NAMED_KEYS.iter().find(|(label, _)| *label == name) {
        return Some(*usage);
    }
    let bytes = name.as_bytes();
    match bytes {
        [letter @ b'a'..=b'z'] => Some(0x04 + (letter - b'a')),
        [b'0'] => Some(0x27),
        [digit @ b'1'..=b'9'] => Some(0x1e + (digit - b'1')),
        _ => {
            let number: u8 = name.strip_prefix('f')?.parse().ok()?;
            match number {
                1..=12 => Some(0x3a + (number - 1)),
                13..=24 => Some(0x68 + (number - 13)),
                _ => None,
            }
        }
    }
}

/// Every key name [`key_usage`] accepts, in a stable display order: letters,
/// digits, function keys, named keys, then modifiers.
pub fn supported_keys() -> Vec<String> {
    let mut names: Vec<String> = ('a'..='z').map(String::from).collect();
    names.extend(('0'..='9').map(String::from));
    names.extend((1..=24).map(|number| format!("f{number}")));
    names.extend(NAMED_KEYS.iter().map(|(name, _)| (*name).to_owned()));
    // Only the modifiers verified on hardware.
    names.extend(["ctrl".to_owned(), "shift".to_owned()]);
    names
}

/// Name for a HID usage id; unknown usages come back as `0xNN`.
pub fn key_name(usage: u8) -> String {
    if let Some((label, _, _)) = MODIFIERS.iter().find(|(_, _, code)| *code == usage) {
        return (*label).to_owned();
    }
    if let Some((label, _)) = NAMED_KEYS.iter().find(|(_, code)| *code == usage) {
        return (*label).to_owned();
    }
    match usage {
        0x04..=0x1d => char::from(b'a' + (usage - 0x04)).to_string(),
        0x1e..=0x26 => char::from(b'1' + (usage - 0x1e)).to_string(),
        0x27 => "0".to_owned(),
        0x3a..=0x45 => format!("f{}", usage - 0x39),
        0x68..=0x73 => format!("f{}", usage - 0x68 + 13),
        other => format!("{other:#04x}"),
    }
}

fn modifier_bit(name: &str) -> Option<u8> {
    let name = name.trim().to_ascii_lowercase();
    MODIFIERS
        .iter()
        .find(|(label, _, _)| *label == name)
        .map(|(_, bit, _)| *bit)
}

fn parse_ms(text: &str) -> Option<u16> {
    let text = text.trim();
    let text = text.strip_suffix("ms").unwrap_or(text).trim();
    text.parse::<u16>().ok().filter(|ms| *ms > 0)
}

fn parse_delay(step: &str) -> Option<u16> {
    let text = step
        .strip_prefix("delay")
        .or_else(|| step.strip_prefix("wait"))
        .unwrap_or(step);
    parse_ms(text)
}

/// Largest repeat count `repeat N { }` accepts. The sector limit usually bites
/// first.
const MAX_REPEAT: u32 = 1000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoopKind {
    WhilePressed,
    Toggle,
}

/// One statement: text before `{`, and the body when there was one.
struct Stmt {
    head: String,
    body: Option<String>,
}

fn split_statements(text: &str) -> Result<Vec<Stmt>, String> {
    let mut out = Vec::new();
    let mut head = String::new();
    let mut body = String::new();
    let mut depth = 0usize;
    for c in text.chars() {
        match c {
            '{' => {
                if depth > 0 {
                    body.push(c);
                }
                depth += 1;
            }
            '}' => {
                if depth == 0 {
                    return Err("unmatched `}`".to_owned());
                }
                depth -= 1;
                if depth == 0 {
                    out.push(Stmt {
                        head: head.trim().to_ascii_lowercase(),
                        body: Some(std::mem::take(&mut body)),
                    });
                    head.clear();
                } else {
                    body.push(c);
                }
            }
            ';' if depth == 0 => {
                if !head.trim().is_empty() {
                    out.push(Stmt {
                        head: head.trim().to_ascii_lowercase(),
                        body: None,
                    });
                }
                head.clear();
            }
            _ if depth > 0 => body.push(c),
            _ => head.push(c),
        }
    }
    if depth > 0 {
        return Err("missing `}`".to_owned());
    }
    if !head.trim().is_empty() {
        out.push(Stmt {
            head: head.trim().to_ascii_lowercase(),
            body: None,
        });
    }
    Ok(out)
}

/// Header options after a block keyword: `interval 50ms`, `hold 10ms`.
fn block_options(words: &[&str]) -> Result<(Option<u16>, Option<u16>), String> {
    let (mut interval, mut hold) = (None, None);
    let mut at = 0;
    while at < words.len() {
        let value = words
            .get(at + 1)
            .and_then(|text| parse_ms(text))
            .ok_or_else(|| format!("`{}` needs a time like 50ms (1..=65535)", words[at]))?;
        match words[at] {
            "interval" => interval = Some(value),
            "hold" => hold = Some(value),
            other => return Err(format!("unknown option {other:?} (use interval or hold)")),
        }
        at += 2;
    }
    Ok((interval, hold))
}

fn duration_ms(ops: &[MacroOp]) -> u32 {
    ops.iter()
        .map(|op| match op {
            MacroOp::Delay(ms) => u32::from(*ms),
            _ => 0,
        })
        .sum()
}

fn has_delay(ops: &[MacroOp]) -> bool {
    ops.iter().any(|op| matches!(op, MacroOp::Delay(_)))
}

/// Modifier bits whose encoding was confirmed on a G502 HERO: ctrl and shift.
pub const VERIFIED_MODIFIER_MASK: u8 = 0x03;

/// Why the other modifier keys are refused in macros and key bindings.
pub const MODIFIERS_UNVERIFIED: &str = "this modifier key (alt, super, or a right-hand modifier) is not verified on this device yet; only ctrl and shift are";

/// True for `ctrl`, `shift`, `alt`, `super` and their right-hand twins.
#[cfg(test)]
pub fn is_modifier_name(name: &str) -> bool {
    modifier_bit(name).is_some()
}

/// A key press as the device stores it: `(modifier mask, key usage)`. A
/// modifier alone has usage 0. Verified on hardware: the mask byte carries
/// ctrl (0x01) and shift (0x02); a modifier usage in the key field does not
/// work.
pub(crate) type Press = (u8, u8);

/// Split `ctrl+shift+a` into presses: modifiers become the mask of the first
/// plain key (or a lone `(mask, 0)`), further plain keys follow unmasked.
pub(crate) fn parse_presses(text: &str) -> Result<Vec<Press>, String> {
    let mut mask = 0u8;
    let mut keys = Vec::new();
    for part in text.split('+') {
        if let Some(bit) = modifier_bit(part) {
            if bit & VERIFIED_MODIFIER_MASK == 0 {
                return Err(format!("{}: {MODIFIERS_UNVERIFIED}", part.trim()));
            }
            mask |= bit;
        } else {
            keys.push(key_usage(part).ok_or_else(|| format!("unknown key {:?}", part.trim()))?);
        }
    }
    if keys.is_empty() {
        return Ok(vec![(mask, 0)]);
    }
    Ok(keys
        .into_iter()
        .enumerate()
        .map(|(at, key)| (if at == 0 { mask } else { 0 }, key))
        .collect())
}

/// Key check used by the structured editor: `single` steps (press or release)
/// take one key, optionally with ctrl or shift.
pub fn check_keys(text: &str, single: bool) -> Result<(), String> {
    if single {
        single_press(text).map(|_| ())
    } else {
        parse_presses(text).map(|_| ())
    }
}

fn single_press(text: &str) -> Result<Press, String> {
    match parse_presses(text)?.as_slice() {
        [press] => Ok(*press),
        _ => Err("this step takes one key, optionally with ctrl or shift".to_owned()),
    }
}

pub(crate) fn press_name(press: Press) -> String {
    let (mask, key) = press;
    let mut parts: Vec<String> = MODIFIERS
        .iter()
        .filter(|(_, bit, _)| mask & bit != 0)
        .map(|(name, _, _)| (*name).to_owned())
        .collect();
    if key != 0 || parts.is_empty() {
        parts.push(key_name(key));
    }
    parts.join("+")
}

fn chord(presses: &[Press], hold: u16, ops: &mut Vec<MacroOp>) {
    for (modifiers, key) in presses {
        ops.push(MacroOp::KeyDown {
            modifiers: *modifiers,
            key: *key,
        });
    }
    ops.push(MacroOp::Delay(hold));
    for (modifiers, key) in presses.iter().rev() {
        ops.push(MacroOp::KeyUp {
            modifiers: *modifiers,
            key: *key,
        });
    }
}

/// Refuse ops that leave a key or mouse button held. A repeating body that
/// presses without releasing would stay down on the next round, and a macro
/// that ends held would leave the key stuck.
fn check_balanced(ops: &[MacroOp], what: &str) -> Result<(), String> {
    let mut keys: Vec<Press> = Vec::new();
    let mut buttons: u16 = 0;
    for op in ops {
        match *op {
            MacroOp::KeyDown { modifiers, key } => {
                if !keys.contains(&(modifiers, key)) {
                    keys.push((modifiers, key));
                }
            }
            MacroOp::KeyUp { modifiers, key } => keys.retain(|held| *held != (modifiers, key)),
            MacroOp::MouseDown(mask) => buttons |= mask,
            MacroOp::MouseUp(mask) => buttons &= !mask,
            _ => {}
        }
    }
    if keys.is_empty() && buttons == 0 {
        return Ok(());
    }
    let mut held: Vec<String> = keys.iter().map(|press| press_name(*press)).collect();
    for (name, mask) in MOUSE_NAMES {
        if buttons & mask != 0 {
            held.push(format!("mouse {name}"));
        }
    }
    Err(format!(
        "{what} leaves {} held down; add a matching release (up:) for every press (down:)",
        held.join(", ")
    ))
}

/// Compile one scope. `top` is true only for the outermost script. Returns the
/// ops and, when the script is one repeating block, its kind.
fn compile_scope(
    text: &str,
    mut hold: u16,
    top: bool,
) -> Result<(Vec<MacroOp>, Option<LoopKind>), String> {
    let stmts = split_statements(text)?;
    let only = stmts.len() == 1;
    let mut ops = Vec::new();
    let mut kind = None;
    for stmt in &stmts {
        let words: Vec<&str> = stmt.head.split_whitespace().collect();
        let first = words.first().copied().unwrap_or("");
        if let Some(body) = &stmt.body {
            match first {
                "repeat" => {
                    let count: u32 = words
                        .get(1)
                        .and_then(|text| text.parse().ok())
                        .filter(|count| (1..=MAX_REPEAT).contains(count))
                        .ok_or_else(|| format!("`repeat` needs a count 1..={MAX_REPEAT}"))?;
                    let (interval, local_hold) = block_options(&words[2..])?;
                    let (inner, inner_kind) =
                        compile_scope(body, local_hold.unwrap_or(hold), false)?;
                    debug_assert!(inner_kind.is_none());
                    if inner.is_empty() {
                        return Err("`repeat` body is empty".to_owned());
                    }
                    check_balanced(&inner, "the `repeat` body")?;
                    let pad = match interval {
                        None => 0,
                        Some(interval) => {
                            let used = duration_ms(&inner);
                            u32::from(interval).checked_sub(used).ok_or_else(|| {
                                format!(
                                    "the body takes {used} ms but interval is {interval} ms; \
                                     raise the interval or shorten the body"
                                )
                            })?
                        }
                    };
                    for round in 0..count {
                        if round > 0 && pad > 0 {
                            ops.push(MacroOp::Delay(pad as u16));
                        }
                        ops.extend_from_slice(&inner);
                    }
                }
                "while" | "hold" | "toggle" => {
                    let (loop_kind, option_words) = match (first, words.get(1), words.get(2)) {
                        ("while", Some(&"pressed"), _) => (LoopKind::WhilePressed, &words[2..]),
                        ("hold", Some(&"while"), Some(&"pressed")) => {
                            (LoopKind::WhilePressed, &words[3..])
                        }
                        ("toggle", _, _) => (LoopKind::Toggle, &words[1..]),
                        _ => return Err(format!("unknown block {:?}", stmt.head)),
                    };
                    if !top || !only {
                        return Err(format!(
                            "`{}` repeats the whole macro on the device, so it must be the \
                             only statement and cannot be nested",
                            if loop_kind == LoopKind::Toggle {
                                "toggle"
                            } else {
                                "while pressed"
                            }
                        ));
                    }
                    let (interval, local_hold) = block_options(option_words)?;
                    let (mut inner, _) = compile_scope(body, local_hold.unwrap_or(hold), false)?;
                    if inner.is_empty() {
                        return Err("the repeating body is empty".to_owned());
                    }
                    check_balanced(&inner, "the repeating body")?;
                    if let Some(interval) = interval {
                        let used = duration_ms(&inner);
                        let pad = u32::from(interval).checked_sub(used).ok_or_else(|| {
                            format!(
                                "the body takes {used} ms but interval is {interval} ms; \
                                 raise the interval or shorten the body"
                            )
                        })?;
                        if pad > 0 {
                            inner.push(MacroOp::Delay(pad as u16));
                        }
                    }
                    if !has_delay(&inner) {
                        return Err(
                            "a repeating macro needs a delay or an interval, otherwise it \
                             would type as fast as the mouse can"
                                .to_owned(),
                        );
                    }
                    ops.extend(inner);
                    kind = Some(loop_kind);
                }
                _ => return Err(format!("unknown block {:?}", stmt.head)),
            }
            continue;
        }

        // Plain statements.
        if first == "hold" && words.len() == 2 {
            hold = parse_ms(words[1])
                .ok_or_else(|| format!("bad hold time {:?} (1..=65535 ms)", words[1]))?;
        } else if first == "hold" && stmt.head.ends_with("until release") {
            if !top || !only {
                return Err(
                    "`hold ... until release` must be the only statement in the macro".to_owned(),
                );
            }
            let keys = stmt
                .head
                .strip_prefix("hold")
                .and_then(|rest| rest.strip_suffix("until release"))
                .map(str::trim)
                .filter(|keys| !keys.is_empty())
                .ok_or_else(|| "`hold` needs keys: hold ctrl+f14 until release".to_owned())?;
            let presses = parse_presses(keys)?;
            for (modifiers, key) in &presses {
                ops.push(MacroOp::KeyDown {
                    modifiers: *modifiers,
                    key: *key,
                });
            }
            ops.push(MacroOp::WaitRelease);
            for (modifiers, key) in presses.iter().rev() {
                ops.push(MacroOp::KeyUp {
                    modifiers: *modifiers,
                    key: *key,
                });
            }
        } else if first == "interval" {
            return Err(
                "`interval` belongs in a block header: repeat 5 interval 50ms { ... }".to_owned(),
            );
        } else if first == "delay"
            || first == "wait"
            || stmt.head.strip_suffix("ms").is_some_and(|n| {
                !n.trim().is_empty() && n.trim().chars().all(|c| c.is_ascii_digit())
            })
        {
            let ms = parse_delay(&stmt.head)
                .ok_or_else(|| format!("bad delay {:?} (1..=65535 ms)", stmt.head))?;
            ops.push(MacroOp::Delay(ms));
        } else if let Some(name) = stmt.head.strip_prefix("click:") {
            let mask = macro_mouse_mask(name)?;
            ops.push(MacroOp::MouseDown(mask));
            ops.push(MacroOp::Delay(hold));
            ops.push(MacroOp::MouseUp(mask));
        } else if let Some(name) = stmt.head.strip_prefix("mousedown:") {
            ops.push(MacroOp::MouseDown(macro_mouse_mask(name)?));
        } else if let Some(name) = stmt.head.strip_prefix("mouseup:") {
            ops.push(MacroOp::MouseUp(macro_mouse_mask(name)?));
        } else if let Some(name) = stmt.head.strip_prefix("down:") {
            let (modifiers, key) = single_press(name)?;
            ops.push(MacroOp::KeyDown { modifiers, key });
        } else if let Some(name) = stmt.head.strip_prefix("up:") {
            let (modifiers, key) = single_press(name)?;
            ops.push(MacroOp::KeyUp { modifiers, key });
        } else {
            chord(&parse_presses(&stmt.head)?, hold, &mut ops);
        }
    }
    Ok((ops, kind))
}

/// Compile a macro script into device ops, including the trailing control
/// opcode for `while pressed` and `toggle`.
pub fn parse_script(text: &str) -> Result<Vec<MacroOp>, String> {
    let (mut ops, kind) = compile_scope(text, CHORD_HOLD_MS, true)?;
    check_balanced(&ops, "the macro")?;
    match kind {
        Some(LoopKind::WhilePressed) => ops.push(MacroOp::RepeatWhilePressed),
        Some(LoopKind::Toggle) => ops.push(MacroOp::RepeatUntilCancelled),
        None => {}
    }
    Ok(ops)
}

/// Name of a single-button mask; `None` for combined or unknown masks.
pub(crate) fn mouse_label(mask: u16) -> Option<&'static str> {
    MOUSE_NAMES
        .iter()
        .find(|(_, bit)| *bit == mask)
        .map(|(name, _)| *name)
}

fn flat_step(op: &MacroOp) -> Option<String> {
    Some(match *op {
        MacroOp::Delay(ms) => format!("delay {ms}"),
        MacroOp::KeyDown { modifiers, key } => format!("down:{}", press_name((modifiers, key))),
        MacroOp::KeyUp { modifiers, key } => format!("up:{}", press_name((modifiers, key))),
        MacroOp::MouseDown(mask) => format!("mousedown:{}", mouse_label(mask)?),
        MacroOp::MouseUp(mask) => format!("mouseup:{}", mouse_label(mask)?),
        _ => return None,
    })
}

fn flat_steps(ops: &[MacroOp]) -> Option<String> {
    let steps: Option<Vec<String>> = ops.iter().map(flat_step).collect();
    Some(steps?.join("; "))
}

/// Render a macro as a script; `None` for ops with modifier bytes the script
/// form cannot express, or control opcodes in a place the script cannot say.
pub fn format_script(ops: &[MacroOp]) -> Option<String> {
    match ops.split_last() {
        Some((MacroOp::RepeatWhilePressed, body)) => {
            return Some(format!("while pressed {{ {} }}", flat_steps(body)?));
        }
        Some((MacroOp::RepeatUntilCancelled, body)) => {
            return Some(format!("toggle {{ {} }}", flat_steps(body)?));
        }
        _ => {}
    }
    if let Some(at) = ops.iter().position(|op| *op == MacroOp::WaitRelease) {
        let (downs, rest) = (&ops[..at], &ops[at + 1..]);
        let keys: Vec<Press> = downs
            .iter()
            .map(|op| match op {
                MacroOp::KeyDown { modifiers, key } => Some((*modifiers, *key)),
                _ => None,
            })
            .collect::<Option<_>>()?;
        let ups: Vec<Press> = rest
            .iter()
            .map(|op| match op {
                MacroOp::KeyUp { modifiers, key } => Some((*modifiers, *key)),
                _ => None,
            })
            .collect::<Option<_>>()?;
        let reversed: Vec<Press> = keys.iter().rev().copied().collect();
        if keys.is_empty() || ups != reversed {
            return None;
        }
        let names: Vec<String> = keys.into_iter().map(press_name).collect();
        return Some(format!("hold {} until release", names.join("+")));
    }
    flat_steps(ops)
}

/// Compile a button action. `macro_base` is the first macro sector and `slots`
/// the number of macro slots.
pub fn parse_action(text: &str, macro_base: u8, slots: u8) -> Result<Binding, String> {
    let text = text.trim().to_ascii_lowercase();
    if text == "disabled" {
        return Ok(Binding::Disabled);
    }
    let (kind, rest) = text
        .split_once(':')
        .ok_or_else(|| format!("action {text:?} needs a kind like mouse:left"))?;
    let rest = rest.trim();
    match kind {
        "mouse" => {
            if let Some((_, mask)) = MOUSE_NAMES.iter().find(|(name, _)| *name == rest) {
                return Ok(Binding::Mouse(*mask));
            }
            if let Some(hex) = rest.strip_prefix("0x") {
                let mask =
                    u16::from_str_radix(hex, 16).map_err(|_| format!("bad mask {rest:?}"))?;
                return Ok(Binding::Mouse(mask));
            }
            let number: u32 = rest
                .parse()
                .map_err(|_| format!("unknown mouse button {rest:?}"))?;
            if (1..=16).contains(&number) {
                Ok(Binding::Mouse(1 << (number - 1)))
            } else {
                Err(format!("mouse button {number} is outside 1..=16"))
            }
        }
        "key" => {
            let presses = parse_presses(rest).map_err(|error| format!("key action: {error}"))?;
            match presses.as_slice() {
                [(modifiers, key)] if *key != 0 => Ok(Binding::Key {
                    modifiers: *modifiers,
                    key: *key,
                }),
                [(modifiers, 0)] if *modifiers != 0 => Ok(Binding::Key {
                    modifiers: *modifiers,
                    key: 0,
                }),
                _ => Err("a key action takes modifiers plus exactly one key".to_owned()),
            }
        }
        "special" => SPECIALS
            .iter()
            .find(|(name, _)| *name == rest)
            .map(|(_, id)| Binding::Special {
                id: *id,
                tail: [0, 0],
            })
            .ok_or_else(|| format!("unknown special action {rest:?}")),
        "macro" => {
            let slot: u8 = rest
                .parse()
                .map_err(|_| format!("bad macro slot {rest:?}"))?;
            if slot == 0 || slot > slots {
                return Err(format!("macro slot must be 1..={slots}"));
            }
            Ok(Binding::Macro {
                sector: macro_base + slot - 1,
                offset: 0,
            })
        }
        other => Err(format!("unknown action kind {other:?}")),
    }
}

/// Describe a binding in the same form [`parse_action`] accepts.
pub fn format_action(binding: Binding, macro_base: u8, slots: u8) -> String {
    match binding {
        Binding::Mouse(mask) => {
            if let Some((name, _)) = MOUSE_NAMES.iter().find(|(_, bit)| *bit == mask) {
                format!("mouse:{name}")
            } else if mask.count_ones() == 1 {
                format!("mouse:{}", mask.trailing_zeros() + 1)
            } else {
                format!("mouse:{mask:#06x}")
            }
        }
        Binding::Key { modifiers, key } => {
            let mut parts: Vec<String> = MODIFIERS
                .iter()
                .filter(|(_, bit, _)| modifiers & bit != 0)
                .map(|(name, _, _)| (*name).to_owned())
                .collect();
            parts.push(key_name(key));
            format!("key:{}", parts.join("+"))
        }
        Binding::Consumer(usage) => format!("consumer:{usage:#06x}"),
        Binding::Special { id, .. } => SPECIALS.iter().find(|(_, code)| *code == id).map_or_else(
            || format!("special:{id:#04x}"),
            |(name, _)| format!("special:{name}"),
        ),
        Binding::Macro { sector, offset } => {
            if offset == 0 && sector >= macro_base && sector < macro_base + slots {
                format!("macro:{}", sector - macro_base + 1)
            } else {
                format!("macro-at:{sector}:{offset}")
            }
        }
        Binding::Disabled => "disabled".to_owned(),
        Binding::Raw(bytes) => format!(
            "raw:{:02x}{:02x}{:02x}{:02x}",
            bytes[0], bytes[1], bytes[2], bytes[3]
        ),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mouse_steps_follow_the_verified_list() {
        // The mask lookup honours an explicit list, whatever the build allows.
        assert_eq!(mouse_mask_in("left", &["left"]), Ok(0x0001));
        assert_eq!(mouse_mask_in("forward", &["forward"]), Ok(0x0010));
        let refused = mouse_mask_in("right", &["left"]).unwrap_err();
        assert!(refused.contains("not been verified"), "{refused}");
        assert!(
            mouse_mask_in("wheel", &["left"])
                .unwrap_err()
                .contains("unknown")
        );

        // The shipped list decides what compiles.
        for name in ["left", "right", "middle", "back", "forward"] {
            for form in ["click", "mousedown", "mouseup"] {
                let result = parse_script(&format!("{form}:{name}"));
                if VERIFIED_MOUSE_BUTTONS.contains(&name) && form == "mousedown" {
                    // Verified, but a lone press would leave the button held.
                    assert!(result.unwrap_err().contains("held down"));
                } else if VERIFIED_MOUSE_BUTTONS.contains(&name) {
                    assert!(result.is_ok(), "{form}:{name}");
                } else {
                    assert!(result.unwrap_err().contains("not been verified"));
                }
            }
        }
        assert_eq!(
            macro_mouse_buttons().len(),
            VERIFIED_MOUSE_BUTTONS.len(),
            "advertised buttons are exactly the verified ones"
        );
    }

    #[test]
    fn all_five_verified_buttons_compile_to_the_confirmed_bytes() {
        use charlotte_hidpp::features::onboard::encode_macro;
        for (name, mask) in [
            ("left", 1u8),
            ("right", 2),
            ("middle", 4),
            ("back", 8),
            ("forward", 0x10),
        ] {
            let ops = parse_script(&format!("mousedown:{name}; delay 50; mouseup:{name}")).unwrap();
            let bytes = encode_macro(&ops, 256).unwrap();
            assert_eq!(
                bytes,
                [0x41, 0, mask, 0x40, 0, 50, 0x42, 0, mask, 0xff],
                "{name}"
            );
        }
        assert_eq!(macro_mouse_buttons().len(), 5);
        assert!(parse_script("mousedown:wheel").is_err());
        // A held click is balanced; a lone press is not.
        assert!(parse_script("click:left").is_ok());
        assert!(
            parse_script("mousedown:left")
                .unwrap_err()
                .contains("held down")
        );
    }

    #[test]
    fn mouse_ops_format_back_to_script_text() {
        let ops = [
            MacroOp::MouseDown(0x0008),
            MacroOp::Delay(30),
            MacroOp::MouseUp(0x0008),
        ];
        assert_eq!(
            format_script(&ops).unwrap(),
            "mousedown:back; delay 30; mouseup:back"
        );
        // A combined mask has no single-button name, so it is not shown.
        assert!(format_script(&[MacroOp::MouseDown(0x0003)]).is_none());
    }

    use super::*;

    #[test]
    fn key_names_round_trip() {
        for name in [
            "a", "z", "0", "1", "9", "f1", "f12", "enter", "ctrl", "space", "left",
        ] {
            let usage = key_usage(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(key_name(usage), name);
        }
        assert_eq!(key_usage("a"), Some(0x04));
        assert_eq!(key_usage("A"), Some(0x04));
        assert_eq!(key_usage("f13"), Some(0x68));
        assert_eq!(key_usage("f24"), Some(0x73));
        assert_eq!(key_name(0x68), "f13");
        assert_eq!(key_usage("f25"), None);
        assert_eq!(key_usage("nope"), None);
    }

    #[test]
    fn chord_presses_in_order_and_releases_in_reverse() {
        let ops = parse_script("a+c").unwrap();
        assert_eq!(
            ops,
            vec![
                MacroOp::KeyDown {
                    modifiers: 0,
                    key: 0x04
                },
                MacroOp::KeyDown {
                    modifiers: 0,
                    key: 0x06
                },
                MacroOp::Delay(20),
                MacroOp::KeyUp {
                    modifiers: 0,
                    key: 0x06
                },
                MacroOp::KeyUp {
                    modifiers: 0,
                    key: 0x04
                },
            ]
        );
    }

    #[test]
    fn delays_and_explicit_down_up_parse() {
        let ops = parse_script("down:x; delay 50; 100ms; 7ms; up:x").unwrap();
        assert_eq!(
            ops,
            vec![
                MacroOp::KeyDown {
                    modifiers: 0,
                    key: 0x1b
                },
                MacroOp::Delay(50),
                MacroOp::Delay(100),
                MacroOp::Delay(7),
                MacroOp::KeyUp {
                    modifiers: 0,
                    key: 0x1b
                },
            ]
        );
    }

    #[test]
    fn bad_scripts_are_rejected() {
        assert!(parse_script("ctrl+nope").is_err());
        assert!(parse_script("delay 0").is_err());
        assert!(parse_script("delay 70000").is_err());
        assert!(parse_script("delay abc").is_err());
        assert!(parse_script("down:").is_err());
        assert_eq!(parse_script("  ;; ").unwrap(), Vec::new());
    }

    #[test]
    fn scripts_format_back_to_something_that_parses_the_same() {
        let ops = parse_script("a+b+c; 30ms").unwrap();
        let text = format_script(&ops).unwrap();
        let again = parse_script(&text).unwrap();
        // The formatted text is explicit down/up steps, so compare the bytes.
        assert_eq!(ops.len(), again.len());
        assert_eq!(format_script(&again).unwrap(), text);
        let held = format_script(&[MacroOp::KeyDown {
            modifiers: 1,
            key: 6,
        }])
        .unwrap();
        assert_eq!(held, "down:ctrl+c");
        let ctrl_c = parse_script("ctrl+c").unwrap();
        assert_eq!(
            parse_script(&format_script(&ctrl_c).unwrap()).unwrap(),
            ctrl_c
        );
    }

    fn down(key: u8) -> MacroOp {
        MacroOp::KeyDown { modifiers: 0, key }
    }
    fn up(key: u8) -> MacroOp {
        MacroOp::KeyUp { modifiers: 0, key }
    }

    #[test]
    fn repeat_unrolls_with_an_exact_period() {
        // body is 20 ms, interval 50 ms -> 30 ms of padding between runs only.
        let ops = parse_script("repeat 3 interval 50ms { f12 }").unwrap();
        let run = [down(0x45), MacroOp::Delay(20), up(0x45)];
        let mut want = Vec::new();
        for round in 0..3 {
            if round > 0 {
                want.push(MacroOp::Delay(30));
            }
            want.extend_from_slice(&run);
        }
        assert_eq!(ops, want);
        // without an interval the runs are back to back
        assert_eq!(parse_script("repeat 2 { f12 }").unwrap().len(), 6);
    }

    #[test]
    fn hold_time_is_per_scope_and_adjustable() {
        let ops = parse_script("hold 100ms; a").unwrap();
        assert_eq!(ops, vec![down(0x04), MacroOp::Delay(100), up(0x04)]);
        let ops = parse_script("repeat 1 hold 7ms { a }; b").unwrap();
        assert_eq!(
            ops,
            vec![
                down(0x04),
                MacroOp::Delay(7),
                up(0x04),
                down(0x05),
                MacroOp::Delay(20),
                up(0x05)
            ]
        );
    }

    #[test]
    fn while_pressed_and_toggle_end_with_their_control_opcode() {
        // The layout that was run on hardware: key, 20 ms, key up, 100 ms, opcode.
        let ops = parse_script("while pressed { down:f13; delay 20; up:f13; delay 100 }").unwrap();
        assert_eq!(
            ops,
            vec![
                down(0x68),
                MacroOp::Delay(20),
                up(0x68),
                MacroOp::Delay(100),
                MacroOp::RepeatWhilePressed
            ]
        );
        let ops = parse_script("toggle interval 123ms { f15 }").unwrap();
        assert_eq!(
            ops,
            vec![
                down(0x6a),
                MacroOp::Delay(20),
                up(0x6a),
                MacroOp::Delay(103),
                MacroOp::RepeatUntilCancelled
            ]
        );
        assert_eq!(
            parse_script("hold while pressed { f12 }").unwrap(),
            parse_script("while pressed { f12 }").unwrap()
        );
    }

    #[test]
    fn hold_until_release_matches_the_verified_layout() {
        let ops = parse_script("hold f14 until release").unwrap();
        assert_eq!(ops, vec![down(0x69), MacroOp::WaitRelease, up(0x69)]);
        let ops = parse_script("hold f13+f14 until release").unwrap();
        assert_eq!(
            ops,
            vec![
                down(0x68),
                down(0x69),
                MacroOp::WaitRelease,
                up(0x69),
                up(0x68)
            ]
        );
    }

    #[test]
    fn unrepresentable_combinations_are_refused_with_a_reason() {
        let refused = [
            ("toggle { f12; delay 5 }; a", "only statement"),
            ("a; while pressed { f12 }", "only statement"),
            ("repeat 2 { toggle { f12 } }", "only statement"),
            ("toggle { while pressed { f12 } }", "only statement"),
            ("a; hold f14 until release", "only statement"),
            ("repeat 2 { hold f14 until release }", "only statement"),
            ("toggle interval 10ms { f12 }", "interval is 10"),
            ("repeat 2 interval 5ms { f12 }", "interval is 5"),
            ("toggle { down:a }", "held down"),
            ("toggle { down:a; delay 5 }", "held down"),
            ("while pressed { down:x; delay 5 }", "held down"),
            ("repeat 3 { down:a; delay 5 }", "held down"),
            ("down:z", "held down"),
            ("a; down:x; b", "held down"),
            ("toggle { up:a; down:b; delay 5 }", "held down"),
            ("toggle { down:a; up:a }", "needs a delay"),
            ("toggle { }", "empty"),
            ("repeat 0 { a }", "count"),
            ("repeat 5000 { a }", "count"),
            ("repeat { a }", "count"),
            ("repeat 2 { a", "missing `}`"),
            ("a }", "unmatched"),
            ("interval 50ms", "block header"),
            ("hold until release", "needs keys"),
            ("repeat 2 speed 5ms { a }", "unknown option"),
            ("repeat 2 interval { a }", "needs a time"),
            ("hold 0ms; a", "bad hold time"),
            ("wibble { a }", "unknown block"),
        ];
        for (script, why) in refused {
            let error = parse_script(script).expect_err(script);
            assert!(error.contains(why), "{script}: {error}");
        }
    }

    #[test]
    fn alt_super_and_right_hand_modifiers_are_refused_with_a_clear_message() {
        for text in [
            "alt+a",
            "down:alt; delay 5; up:alt",
            "up:super",
            "hold alt+f14 until release",
            "toggle { super+a; delay 5 }",
            "rctrl+c",
            "rshift+a",
            "key:alt+tab",
            "key:super+a",
            "key:ralt",
        ] {
            let error = if text.starts_with("key:") {
                parse_action(text, 6, 4).unwrap_err()
            } else {
                parse_script(text).unwrap_err()
            };
            assert!(
                error.contains("not verified on this device yet"),
                "{text}: {error}"
            );
        }
        assert!(parse_action("key:f13", 6, 4).is_ok());
        // Only ctrl and shift are offered as macro keys.
        let offered: Vec<String> = supported_keys()
            .into_iter()
            .filter(|key| is_modifier_name(key))
            .collect();
        assert_eq!(offered, ["ctrl", "shift"]);
    }

    /// Byte strings captured on a G502 HERO (mouse_exp3): the modifier lives in
    /// the mask byte of the key op; a modifier usage in the key byte does not work.
    #[test]
    fn modifier_encodings_match_the_hardware_captures() {
        use charlotte_hidpp::features::onboard::encode_macro;
        let bytes = |text: &str| encode_macro(&parse_script(text).unwrap(), 256).unwrap();
        // C1: ctrl alone, 43 01 00 / 44 01 00.
        assert_eq!(
            bytes("down:ctrl; delay 60; up:ctrl"),
            [0x43, 1, 0, 0x40, 0, 60, 0x44, 1, 0, 0xff]
        );
        // C2: ctrl+c as one op, 43 01 06 / 44 01 06.
        assert_eq!(
            bytes("down:ctrl+c; delay 60; up:ctrl+c"),
            [0x43, 1, 6, 0x40, 0, 60, 0x44, 1, 6, 0xff]
        );
        assert_eq!(bytes("ctrl+c"), [0x43, 1, 6, 0x40, 0, 20, 0x44, 1, 6, 0xff]);
        // C3: ctrl by mask, then a plain C.
        assert_eq!(
            bytes("down:ctrl; delay 30; down:c; delay 60; up:c; delay 30; up:ctrl"),
            [
                0x43, 1, 0, 0x40, 0, 30, 0x43, 0, 6, 0x40, 0, 60, 0x44, 0, 6, 0x40, 0, 30, 0x44, 1,
                0, 0xff
            ]
        );
        // shift uses mask 0x02; both modifiers add up.
        assert_eq!(bytes("shift+a")[..3], [0x43, 2, 4]);
        assert_eq!(bytes("ctrl+shift+a")[..3], [0x43, 3, 4]);
        // Direct button bindings: 80 02 <mask> <key>.
        for (text, raw) in [
            ("key:ctrl+c", [0x80, 0x02, 0x01, 0x06]),
            ("key:ctrl", [0x80, 0x02, 0x01, 0x00]),
            ("key:shift+a", [0x80, 0x02, 0x02, 0x04]),
            ("key:f13", [0x80, 0x02, 0x00, 0x68]),
        ] {
            assert_eq!(parse_action(text, 6, 4).unwrap().encode(), raw, "{text}");
        }
        // A held modifier is a balanced macro only when released.
        assert!(parse_script("down:ctrl").unwrap_err().contains("held down"));
        assert!(parse_script("hold ctrl+f14 until release").is_ok());
    }

    #[test]
    fn balanced_presses_are_accepted() {
        for script in [
            "down:x; a; up:x",
            "repeat 3 { down:a; delay 5; up:a }",
            "toggle { down:a; delay 5; up:a }",
            "while pressed interval 100ms { down:x; c; up:x }",
            "hold f13+f14 until release",
            "up:a",
        ] {
            assert!(parse_script(script).is_ok(), "{script}");
        }
    }

    #[test]
    fn mouse_buttons_left_down_are_refused_when_they_compile() {
        let ops = [MacroOp::MouseDown(1), MacroOp::Delay(10)];
        let error = check_balanced(&ops, "the macro").unwrap_err();
        assert!(error.contains("mouse left"), "{error}");
        assert!(check_balanced(&[MacroOp::MouseDown(1), MacroOp::MouseUp(1)], "x").is_ok());
    }

    #[test]
    fn new_forms_format_back_and_parse_the_same() {
        for script in [
            "while pressed { f12 }",
            "toggle interval 80ms { a+b }",
            "hold f13+f14 until release",
        ] {
            let ops = parse_script(script).unwrap();
            let text = format_script(&ops).unwrap();
            assert_eq!(parse_script(&text).unwrap(), ops, "{script} -> {text}");
        }
        assert!(format_script(&[MacroOp::WaitRelease, down(4)]).is_none());
        assert!(format_script(&[down(4), MacroOp::WaitRelease, up(5)]).is_none());
    }

    #[test]
    fn actions_parse_and_format() {
        let cases = [
            ("mouse:left", Binding::Mouse(1)),
            ("mouse:forward", Binding::Mouse(0x10)),
            ("mouse:6", Binding::Mouse(0x20)),
            (
                "key:f13",
                Binding::Key {
                    modifiers: 0,
                    key: 0x68,
                },
            ),
            (
                "special:shift_dpi",
                Binding::Special {
                    id: 7,
                    tail: [0, 0],
                },
            ),
            (
                "macro:2",
                Binding::Macro {
                    sector: 7,
                    offset: 0,
                },
            ),
            ("disabled", Binding::Disabled),
        ];
        for (text, binding) in cases {
            assert_eq!(parse_action(text, 6, 4), Ok(binding), "{text}");
            assert_eq!(format_action(binding, 6, 4), text, "{text}");
        }
        // A binding already on the device with modifiers is still described.
        let existing = Binding::Key {
            modifiers: 3,
            key: 0x04,
        };
        assert_eq!(format_action(existing, 6, 4), "key:ctrl+shift+a");
    }

    #[test]
    fn bad_actions_are_rejected() {
        assert!(parse_action("macro:0", 6, 4).is_err());
        assert!(parse_action("macro:5", 6, 4).is_err());
        assert!(parse_action("mouse:17", 6, 4).is_err());
        assert!(parse_action("key:a+b", 6, 4).is_err());
        assert!(parse_action("special:explode", 6, 4).is_err());
        assert!(parse_action("left", 6, 4).is_err());
    }

    #[test]
    fn foreign_bindings_still_describe_themselves() {
        assert_eq!(
            format_action(Binding::Raw([1, 2, 3, 4]), 6, 4),
            "raw:01020304"
        );
        assert_eq!(
            format_action(
                Binding::Macro {
                    sector: 12,
                    offset: 16
                },
                6,
                4
            ),
            "macro-at:12:16"
        );
        assert_eq!(format_action(Binding::Mouse(0x0003), 6, 4), "mouse:0x0003");
    }
}
