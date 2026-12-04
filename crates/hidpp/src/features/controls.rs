//! `0x1b04` REPROG_CONTROLS_V4.
//!
//! Function 0 returns the control count; function 1 returns
//! `[control_id_u16, task_id_u16, flags]` for one index. This wrapper is
//! read-only on purpose: remapping needs the full `setCidReporting` layout and
//! the device's control/task tables, which are not verified on hardware yet.

use crate::device::Device;
use crate::{HidppError, HidppTransport};

/// Feature id.
pub const FEATURE_ID: u16 = 0x1b04;

/// Largest control table this wrapper reads.
const MAX_CONTROLS: usize = 32;

/// One reprogrammable control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Control {
    /// Table index.
    pub index: u8,
    /// HID++ control id (`0x00c4` is the left button, for example).
    pub control_id: u16,
    /// Task currently assigned to the control.
    pub task_id: u16,
    /// Capability/flag byte.
    pub flags: u8,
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

/// Parse a `getCidInfo` reply.
pub fn parse_control(index: u8, reply: &[u8]) -> Option<Control> {
    if reply.len() < 5 {
        return None;
    }
    Some(Control {
        index,
        control_id: u16::from_be_bytes([reply[0], reply[1]]),
        task_id: u16::from_be_bytes([reply[2], reply[3]]),
        flags: reply[4],
    })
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
                flags: 0x11,
            }
        );
    }

    #[test]
    fn short_control_reply_is_none() {
        assert!(parse_control(0, &[0x00, 0xc4, 0x00]).is_none());
    }
}
