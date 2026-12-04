//! `0x1300` LED_CONTROL (legacy, monochrome).
//!
//! Function 0 returns the LED count, function 4 returns one LED's state, and
//! function 5 sets it. This feature has no percentage brightness: an LED is
//! either on or off (or blinking/breathing with a fixed pattern). The module
//! exposes that as 0 or 100 percent, and reports the quantised value it reads
//! back rather than pretending a slider worked.

use crate::device::Device;
use crate::{HidppError, HidppTransport};

/// Feature id.
pub const FEATURE_ID: u16 = 0x1300;

/// Legacy LED mode values.
pub mod mode {
    /// LED off.
    pub const OFF: u16 = 0x01;
    /// LED on.
    pub const ON: u16 = 0x02;
    /// Blinking.
    pub const BLINK: u16 = 0x04;
    /// Breathing.
    pub const BREATHING: u16 = 0x80;
}

/// Read LED 0's on/off state.
pub fn get<T: HidppTransport>(device: &mut Device<T>) -> Result<bool, HidppError> {
    let count = device.call(FEATURE_ID, 0x00, &[])?;
    if *count.first().ok_or(HidppError::Short)? == 0 {
        return Err(HidppError::Unsupported);
    }
    let reply = device.call(FEATURE_ID, 0x04, &[0x00])?;
    parse_state(&reply)
}

/// Parse a `getLedState` reply: `[index, mode_hi, mode_lo, ...]`.
pub fn parse_state(reply: &[u8]) -> Result<bool, HidppError> {
    if reply.len() < 3 {
        return Err(HidppError::Short);
    }
    let state = u16::from_be_bytes([reply[1], reply[2]]);
    Ok(matches!(state, mode::ON | mode::BREATHING))
}

const fn encode_state(on: bool) -> [u8; 9] {
    let state = if on { mode::ON } else { mode::OFF }.to_be_bytes();
    [0x00, state[0], state[1], 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]
}

/// Set LED 0 on or off and return what the device reads back.
pub fn set<T: HidppTransport>(device: &mut Device<T>, on: bool) -> Result<bool, HidppError> {
    let count = device.call(FEATURE_ID, 0x00, &[])?;
    if *count.first().ok_or(HidppError::Short)? == 0 {
        return Err(HidppError::Unsupported);
    }
    device.call(FEATURE_ID, 0x05, &encode_state(on))?;
    let reply = device.call(FEATURE_ID, 0x04, &[0x00])?;
    parse_state(&reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_parser_accepts_on_and_breathing() {
        assert_eq!(parse_state(&[0, 0x00, 0x02, 0]), Ok(true));
        assert_eq!(parse_state(&[0, 0x00, 0x80, 0]), Ok(true));
        assert_eq!(parse_state(&[0, 0x00, 0x01, 0]), Ok(false));
    }

    #[test]
    fn state_encoder_is_nine_bytes() {
        assert_eq!(encode_state(true), [0, 0, 2, 0, 0, 0, 0, 0, 0]);
        assert_eq!(encode_state(false), [0, 0, 1, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn short_state_reply_is_rejected() {
        assert_eq!(parse_state(&[0, 0]), Err(HidppError::Short));
    }
}
