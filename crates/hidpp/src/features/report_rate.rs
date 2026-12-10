//! `0x1814` REPORT_RATE.
//!
//! Function 1 returns the current rate code; function 2 sets it. The code is
//! the report period in milliseconds, so code 1 is 1000 Hz and code 8 is
//! 125 Hz. That direction is fixed by the HID++ definition (libratbag
//! `hidpp20.h`: "bit 0 equals 1ms, bit 1 2ms, ..."). Only 1, 2, 4 and 8 ms are
//! exposed here; the other periods are not useful for a gaming device.

use crate::device::Device;
use crate::{HidppError, HidppTransport};

/// Legacy feature id.
pub const FEATURE_ID: u16 = 0x1814;

/// Newer devices expose the same get/set functions under `0x8060`.
pub const FEATURE_ID_8060: u16 = 0x8060;

fn active_feature<T: HidppTransport>(device: &mut Device<T>) -> Result<u16, HidppError> {
    for id in [FEATURE_ID, FEATURE_ID_8060] {
        if device.feature(id).is_some() {
            return Ok(id);
        }
    }
    Err(HidppError::Unsupported)
}

/// The rate codes this crate exposes and their frequencies in Hz.
pub const RATE_CODES: [(u8, u16); 4] = [(1, 1000), (2, 500), (4, 250), (8, 125)];

/// Frequency for a rate code, or `None` for codes outside the exposed set.
pub const fn rate_for_code(code: u8) -> Option<u16> {
    match code {
        1 => Some(1000),
        2 => Some(500),
        4 => Some(250),
        8 => Some(125),
        _ => None,
    }
}

/// Exact rate code for a frequency.
pub const fn code_for_rate(hz: u16) -> Option<u8> {
    match hz {
        1000 => Some(1),
        500 => Some(2),
        250 => Some(4),
        125 => Some(8),
        _ => None,
    }
}

/// Closest exposed frequency to `hz`.
pub fn nearest_rate(hz: u16) -> u16 {
    RATE_CODES
        .iter()
        .map(|(_, rate)| *rate)
        .min_by_key(|rate| rate.abs_diff(hz))
        .unwrap_or(1000)
}

/// Read the current report rate in Hz.
pub fn get<T: HidppTransport>(device: &mut Device<T>) -> Result<u16, HidppError> {
    let id = active_feature(device)?;
    let reply = device.call(id, 0x01, &[])?;
    rate_for_code(*reply.first().ok_or(HidppError::Short)?).ok_or(HidppError::Short)
}

/// Convert supported-rate bit flags to Hz.
///
/// Bit `n` advertises the period `1 << n` ms (bit 0 = 1 ms, bit 1 = 2 ms,
/// bit 2 = 4 ms, bit 3 = 8 ms), so the bit for a rate code is
/// `code.trailing_zeros()`.
fn rates_from_flags(flags: u8) -> Vec<u16> {
    RATE_CODES
        .iter()
        .filter(|(code, _)| flags & (1u8 << code.trailing_zeros()) != 0)
        .map(|(_, rate)| *rate)
        .collect()
}

/// Read the supported-rate bit flags and convert them to Hz.
///
/// A device that does not answer function 0 is not an error here: an empty
/// list is `Ok(vec![])`, and no rates are invented for it.
pub fn options<T: HidppTransport>(device: &mut Device<T>) -> Result<Vec<u16>, HidppError> {
    let id = active_feature(device)?;
    let reply = match device.call(id, 0x00, &[]) {
        Ok(reply) => reply,
        Err(HidppError::Unsupported) => return Ok(Vec::new()),
        Err(HidppError::Error(0x07)) => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let flags = *reply.first().ok_or(HidppError::Short)?;
    Ok(rates_from_flags(flags))
}

/// Set the closest advertised rate and return what the device reads back.
///
/// Only rates the device advertised via function 0 may be written; with no
/// advertised rates the request is [`HidppError::Unsupported`] and nothing is
/// written.
pub fn set<T: HidppTransport>(device: &mut Device<T>, hz: u16) -> Result<u16, HidppError> {
    let id = active_feature(device)?;
    let advertised = options(device)?;
    let rate = advertised
        .iter()
        .copied()
        .min_by_key(|rate| rate.abs_diff(hz))
        .ok_or(HidppError::Unsupported)?;
    let code = code_for_rate(rate).ok_or(HidppError::Short)?;
    device.call(id, 0x02, &[code])?;
    // Function 0 has already been read by `options` when the descriptor was
    // built, so function 1 is the authoritative read-back.
    get(device)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_and_code_tables_are_inverses() {
        for (code, rate) in RATE_CODES {
            assert_eq!(rate_for_code(code), Some(rate));
            assert_eq!(code_for_rate(rate), Some(code));
        }
        assert_eq!(rate_for_code(0x03), None);
        assert_eq!(code_for_rate(300), None);
    }

    #[test]
    fn nearest_rate_snaps_to_supported_values() {
        assert_eq!(nearest_rate(900), 1000);
        assert_eq!(nearest_rate(600), 500);
        assert_eq!(nearest_rate(300), 250);
        assert_eq!(nearest_rate(100), 125);
        assert_eq!(nearest_rate(0), 125);
    }

    #[test]
    fn option_flags_map_to_frequencies() {
        // Bit 0 = 1 ms, bit 1 = 2 ms, bit 2 = 4 ms, bit 3 = 8 ms.
        assert_eq!(rates_from_flags(0b0000_0111), vec![1000, 500, 250]);
        assert_eq!(rates_from_flags(0b0000_1011), vec![1000, 500, 125]);
        assert_eq!(rates_from_flags(0b0000_1111), vec![1000, 500, 250, 125]);
        assert_eq!(rates_from_flags(0b0000_0000), Vec::<u16>::new());
    }
}
