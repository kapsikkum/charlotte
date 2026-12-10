//! `0x1b04` REPROG_CONTROLS_V4 (SpecialKeysMseButtons).
//!
//! Function 0 returns the control count; function 1 returns one row of the
//! control table; function 2 returns a control's current reporting state;
//! function 3 sets it and echoes the request packet back.
//!
//! Layouts, from the public Logitech HID++ 2.0 specification for this
//! feature (cross-checked against libratbag and Solaar as references only):
//!
//! - `getCidInfo(index)` reply:
//!   `[cid_u16, task_id_u16, flags, pos, group, group_mask, extra_flags]`
//!   where `flags` bits are mouse `0x01`, fkey `0x02`, hotkey `0x04`,
//!   fn-toggle `0x08`, reprogrammable `0x10`, divertable `0x20`,
//!   persistently divertable `0x40`, virtual `0x80`, and `extra_flags`
//!   bit 0 is the raw-XY capability (`0x100` in the combined value).
//! - `getCidReporting(cid)` reply:
//!   `[cid_u16, flags, remapped_u16, flags_high]`; flags bit 0 is diverted,
//!   bit 2 persistently diverted, bit 4 raw-XY diverted. `remapped` is the
//!   control id this control is mapped to, or 0 for "itself".
//! - `setCidReporting(cid, flags, remap)` request: five parameter bytes
//!   `[cid_u16, flags, remap_u16]`. In the flags byte each value bit has a
//!   sibling valid bit (divert `0x01`/`0x02`, persist `0x04`/`0x08`, raw-XY
//!   `0x10`/`0x20`); a flag whose valid bit is clear is left unchanged.
//!   `remap` is the target control id, the control's own id to restore its
//!   default action, or 0 to keep the current mapping. The device echoes
//!   the request packet as the response.
//!
//! A remap target is only valid when it sits in a group the source
//! control's group mask names (group mask bit `1 << (group - 1)`), besides
//! the source control itself. Remapping is temporary device state: the
//! specification says it resets when the device applies a HID++
//! configuration reset. Persistent per-profile bindings are a different
//! mechanism (`0x8100` onboard memory; see [`super::onboard`]).

use crate::device::Device;
use crate::{HidppError, HidppTransport};

/// Feature id.
pub const FEATURE_ID: u16 = 0x1b04;

/// Largest control table this wrapper reads.
const MAX_CONTROLS: usize = 32;

/// `getCidInfo` flag: control is a mouse button.
pub const FLAG_MOUSE: u16 = 0x0001;
/// `getCidInfo` flag: control is an F-key.
pub const FLAG_FKEY: u16 = 0x0002;
/// `getCidInfo` flag: control is a non-standard (hot) key.
pub const FLAG_HOTKEY: u16 = 0x0004;
/// `getCidInfo` flag: fn-toggle affects this control.
pub const FLAG_FN_TOGGLE: u16 = 0x0008;
/// `getCidInfo` flag: the control may be reprogrammed by software.
pub const FLAG_REPROGRAMMABLE: u16 = 0x0010;
/// `getCidInfo` flag: control may be temporarily diverted to software.
pub const FLAG_DIVERTABLE: u16 = 0x0020;
/// `getCidInfo` flag: control may be persistently diverted to software.
pub const FLAG_PERSISTENTLY_DIVERTABLE: u16 = 0x0040;
/// `getCidInfo` flag: entry is a virtual/native function, not a physical control.
pub const FLAG_VIRTUAL: u16 = 0x0080;
/// `getCidInfo` extra flag (combined bit 8): raw-XY diversion capability.
pub const FLAG_RAW_XY: u16 = 0x0100;

/// Reporting flag: control is temporarily diverted to software.
pub const MAPPING_DIVERTED: u16 = 0x0001;
/// Reporting flag: control is persistently diverted to software.
pub const MAPPING_PERSISTENTLY_DIVERTED: u16 = 0x0004;
/// Reporting flag: control is diverted together with raw mouse XY reports.
pub const MAPPING_RAW_XY_DIVERTED: u16 = 0x0010;

/// Reporting flag bits a remap write must preserve.
const PRESERVED_MAPPING_FLAGS: u16 =
    MAPPING_DIVERTED | MAPPING_PERSISTENTLY_DIVERTED | MAPPING_RAW_XY_DIVERTED;

/// One row of the control table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Control {
    /// Table index.
    pub index: u8,
    /// HID++ control id (`0x00c4` is the left button, for example).
    pub control_id: u16,
    /// Task this control performs by default.
    pub task_id: u16,
    /// Capability flags: the `getCidInfo` flags byte plus the extra-flags
    /// byte shifted by 8 (see the `FLAG_*` constants).
    pub flags: u16,
    /// Position on the device (F-key number 1..=16, else 0).
    pub position: u8,
    /// Mapping group this control belongs to (0 = none, 1..=8 = g1..g8).
    pub group: u8,
    /// Groups this control may be remapped to, one bit per group.
    pub group_mask: u8,
}

/// Current reporting state of one control (`getCidReporting`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reporting {
    /// Control id the reply names.
    pub control_id: u16,
    /// Reporting flags (diverted / persistently diverted / raw-XY and the
    /// high byte from parameter 5, when the device sends one).
    pub flags: u16,
    /// Raw remap field: the control id this control is mapped to, or 0
    /// when it is mapped to itself.
    pub mapped_to: u16,
}

impl Reporting {
    /// The control id whose native action this control currently performs.
    pub const fn effective_mapped_to(&self) -> u16 {
        if self.mapped_to == 0 {
            self.control_id
        } else {
            self.mapped_to
        }
    }
}

/// Read the control table.
pub fn read<T: HidppTransport>(device: &mut Device<T>) -> Result<Vec<Control>, HidppError> {
    let count = device.call(FEATURE_ID, 0x00, &[])?;
    let count = *count.first().ok_or(HidppError::Short)? as usize;
    if count == 0 {
        return Err(HidppError::Unsupported);
    }

    let mut controls = Vec::new();
    for index in 0..count.min(MAX_CONTROLS) {
        let reply = match device.call(FEATURE_ID, 0x01, &[index as u8]) {
            Ok(reply) => reply,
            Err(_) => continue,
        };
        if let Some(control) = parse_control(index as u8, &reply) {
            controls.push(control);
        }
    }
    if controls.is_empty() {
        return Err(HidppError::Short);
    }
    Ok(controls)
}

/// Parse a `getCidInfo` reply. Trailing position/group fields default to 0
/// on short (pre-v4 style) replies.
pub fn parse_control(index: u8, reply: &[u8]) -> Option<Control> {
    if reply.len() < 5 {
        return None;
    }
    let extra = reply.get(8).copied().unwrap_or(0);
    Some(Control {
        index,
        control_id: u16::from_be_bytes([reply[0], reply[1]]),
        task_id: u16::from_be_bytes([reply[2], reply[3]]),
        flags: u16::from(reply[4]) | (u16::from(extra) << 8),
        position: reply.get(5).copied().unwrap_or(0),
        group: reply.get(6).copied().unwrap_or(0),
        group_mask: reply.get(7).copied().unwrap_or(0),
    })
}

/// Read one control's current reporting state.
pub fn reporting<T: HidppTransport>(
    device: &mut Device<T>,
    cid: u16,
) -> Result<Reporting, HidppError> {
    let reply = device.call(FEATURE_ID, 0x02, &cid.to_be_bytes())?;
    let parsed = parse_reporting(&reply).ok_or(HidppError::Short)?;
    if parsed.control_id != cid {
        return Err(HidppError::Short);
    }
    Ok(parsed)
}

/// Parse a `getCidReporting` reply.
pub fn parse_reporting(reply: &[u8]) -> Option<Reporting> {
    if reply.len() < 5 {
        return None;
    }
    let flags_high = reply.get(5).copied().unwrap_or(0);
    Some(Reporting {
        control_id: u16::from_be_bytes([reply[0], reply[1]]),
        flags: u16::from(reply[2]) | (u16::from(flags_high) << 8),
        mapped_to: u16::from_be_bytes([reply[3], reply[4]]),
    })
}

/// Control ids `cid` may be remapped to: itself, plus every table entry in
/// a group named by its group mask. Empty when `cid` is not in the table.
pub fn remappable_targets(controls: &[Control], cid: u16) -> Vec<u16> {
    let Some(source) = controls.iter().find(|control| control.control_id == cid) else {
        return Vec::new();
    };
    let mut targets = vec![cid];
    for target in controls {
        if target.control_id == cid || target.group == 0 || target.group > 8 {
            continue;
        }
        if source.group_mask & (1u8 << (target.group - 1)) != 0 {
            targets.push(target.control_id);
        }
    }
    targets
}

/// Whether any control in the table can be remapped to a different action:
/// reprogrammable, with at least one non-self target its group mask allows.
pub fn any_remappable(controls: &[Control]) -> bool {
    controls.iter().any(|control| {
        control.flags & FLAG_REPROGRAMMABLE != 0
            && remappable_targets(controls, control.control_id)
                .iter()
                .any(|target| *target != control.control_id)
    })
}

/// The `setCidReporting` flags byte that rewrites the divert / persist /
/// raw-XY values already in effect (each value bit with its valid bit set).
pub fn preserved_flags_byte(current_flags: u16) -> u8 {
    // divert value + valid, persist value + valid, raw-XY value + valid.
    let mut byte = 0x02 | 0x08 | 0x20;
    if current_flags & MAPPING_DIVERTED != 0 {
        byte |= 0x01;
    }
    if current_flags & MAPPING_PERSISTENTLY_DIVERTED != 0 {
        byte |= 0x04;
    }
    if current_flags & MAPPING_RAW_XY_DIVERTED != 0 {
        byte |= 0x10;
    }
    byte
}

/// Encode a `setCidReporting` parameter list: `[cid, flags, remap]`, all
/// big-endian. Five bytes, so it travels in a long report.
pub fn encode_set_reporting(cid: u16, flags_byte: u8, remap_to: u16) -> [u8; 5] {
    let cid_bytes = cid.to_be_bytes();
    let remap_bytes = remap_to.to_be_bytes();
    [
        cid_bytes[0],
        cid_bytes[1],
        flags_byte,
        remap_bytes[0],
        remap_bytes[1],
    ]
}

/// Remap one control to another control's native action and return the
/// reporting state the device reads back.
///
/// `mapped_to` is a target control id from `controls`; pass the control's
/// own id (or 0) to restore its default action. The target must be the
/// control itself or in `remappable_targets`; anything else is refused
/// before anything is written. The current divert/persist/raw-XY state is
/// preserved. After writing, the echo must match the request and
/// `getCidReporting` must read back the requested mapping with the
/// preserved flags, otherwise this is a [`HidppError::Verify`] error.
pub fn set_mapped<T: HidppTransport>(
    device: &mut Device<T>,
    controls: &[Control],
    cid: u16,
    mapped_to: u16,
) -> Result<Reporting, HidppError> {
    let target = if mapped_to == 0 { cid } else { mapped_to };
    let source = controls
        .iter()
        .find(|control| control.control_id == cid)
        .ok_or(HidppError::Unsupported)?;
    if source.flags & FLAG_REPROGRAMMABLE == 0 {
        return Err(HidppError::Unsupported);
    }
    if !remappable_targets(controls, cid).contains(&target) {
        // HID++ error 0x02: argument rejected.
        return Err(HidppError::Error(0x02));
    }

    let current = reporting(device, cid)?;
    let params = encode_set_reporting(cid, preserved_flags_byte(current.flags), target);
    let echo = device.call(FEATURE_ID, 0x03, &params)?;
    if echo.len() < params.len() || echo[..params.len()] != params {
        return Err(HidppError::Verify(format!(
            "setCidReporting echo {echo:02x?} does not match request {params:02x?}"
        )));
    }

    let mut after = current;
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        after = reporting(device, cid)?;
        if after.effective_mapped_to() == target
            && after.flags & PRESERVED_MAPPING_FLAGS == current.flags & PRESERVED_MAPPING_FLAGS
        {
            return Ok(after);
        }
    }
    Err(HidppError::Verify(format!(
        "control {cid:#06x} read-back maps to {:#06x} with flags {:#06x}, \
         expected {:#06x} with flags {:#06x}",
        after.effective_mapped_to(),
        after.flags,
        target,
        current.flags & PRESERVED_MAPPING_FLAGS,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_reply_decodes_big_endian_ids() {
        let control = parse_control(3, &[0x00, 0xc4, 0x00, 0xc4, 0x11]).unwrap();
        assert_eq!(
            control,
            Control {
                index: 3,
                control_id: 0x00c4,
                task_id: 0x00c4,
                flags: 0x0011,
                position: 0,
                group: 0,
                group_mask: 0,
            }
        );
    }

    #[test]
    fn control_reply_decodes_v4_tail_fields() {
        // cid, tid, flags, pos, group, gmask, extra flags (raw-XY bit).
        let reply = [0x00, 0x50, 0x00, 0x50, 0x7b, 0x01, 0x02, 0x06, 0x01];
        let control = parse_control(0, &reply).unwrap();
        assert_eq!(control.position, 1);
        assert_eq!(control.group, 2);
        assert_eq!(control.group_mask, 0x06);
        assert_eq!(control.flags, 0x017b);
    }

    #[test]
    fn short_control_reply_is_none() {
        assert!(parse_control(0, &[0x00, 0xc4, 0x00]).is_none());
    }

    #[test]
    fn reporting_reply_decodes_flags_and_remap() {
        let reporting = parse_reporting(&[0x00, 0x53, 0x15, 0x00, 0x56, 0x02]).unwrap();
        assert_eq!(reporting.control_id, 0x0053);
        assert_eq!(reporting.flags, 0x0215);
        assert_eq!(reporting.mapped_to, 0x0056);
        assert_eq!(reporting.effective_mapped_to(), 0x0056);
    }

    #[test]
    fn reporting_zero_remap_means_self() {
        let reporting = parse_reporting(&[0x00, 0x53, 0x00, 0x00, 0x00]).unwrap();
        assert_eq!(reporting.effective_mapped_to(), 0x0053);
        assert!(parse_reporting(&[0x00, 0x53, 0x00]).is_none());
    }

    #[test]
    fn preserved_flags_byte_sets_valid_bits_around_current_values() {
        assert_eq!(preserved_flags_byte(0x0000), 0x2a);
        assert_eq!(preserved_flags_byte(MAPPING_DIVERTED), 0x2b);
        assert_eq!(preserved_flags_byte(MAPPING_PERSISTENTLY_DIVERTED), 0x2e);
        assert_eq!(preserved_flags_byte(MAPPING_RAW_XY_DIVERTED), 0x3a);
        assert_eq!(
            preserved_flags_byte(
                MAPPING_DIVERTED | MAPPING_PERSISTENTLY_DIVERTED | MAPPING_RAW_XY_DIVERTED
            ),
            0x3f
        );
        // High-byte bits are not part of this byte.
        assert_eq!(preserved_flags_byte(0xff00), 0x2a);
    }

    #[test]
    fn set_reporting_encodes_cid_flags_remap_big_endian() {
        assert_eq!(
            encode_set_reporting(0x00f7, 0x2a, 0x00f7),
            [0x00, 0xf7, 0x2a, 0x00, 0xf7]
        );
        assert_eq!(
            encode_set_reporting(0x1234, 0x2b, 0x0000),
            [0x12, 0x34, 0x2b, 0x00, 0x00]
        );
    }

    fn table() -> Vec<Control> {
        let mk = |index, cid, flags, group, gmask| Control {
            index,
            control_id: cid,
            task_id: cid,
            flags,
            position: 0,
            group,
            group_mask: gmask,
        };
        vec![
            mk(0, 0x50, FLAG_REPROGRAMMABLE | FLAG_MOUSE, 0, 0),
            mk(1, 0x53, FLAG_REPROGRAMMABLE | FLAG_MOUSE, 1, 0b110),
            mk(2, 0x56, FLAG_REPROGRAMMABLE | FLAG_MOUSE, 2, 0),
            mk(3, 0x57, FLAG_MOUSE, 3, 0),
            mk(4, 0x58, FLAG_REPROGRAMMABLE | FLAG_VIRTUAL, 3, 0),
        ]
    }

    #[test]
    fn remappable_targets_follow_group_mask() {
        let controls = table();
        // 0x53 may go to group 2 (0x56) and group 3 (0x57, 0x58), plus itself.
        assert_eq!(
            remappable_targets(&controls, 0x53),
            vec![0x53, 0x56, 0x57, 0x58]
        );
        // No group mask: only itself.
        assert_eq!(remappable_targets(&controls, 0x50), vec![0x50]);
        assert_eq!(remappable_targets(&controls, 0x9999), Vec::<u16>::new());
    }

    #[test]
    fn any_remappable_needs_a_non_self_target() {
        assert!(any_remappable(&table()));
        let mut flat = table();
        for control in &mut flat {
            control.group_mask = 0;
        }
        assert!(!any_remappable(&flat));
    }
}
