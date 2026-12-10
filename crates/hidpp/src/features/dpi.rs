//! `0x2201` ADJUSTABLE_DPI.
//!
//! Function 0 returns the sensor count, function 1 returns a sensor's DPI list,
//! function 2 returns the current and default DPI, and function 3 sets it.
//! DPI values are 16-bit big-endian. Only sensor 0 is exposed; multi-sensor
//! devices report the same logical pointer on every sensor in practice.

use crate::device::Device;
use crate::{HidppError, HidppTransport};

/// Feature id.
pub const FEATURE_ID: u16 = 0x2201;

/// Largest sensor count this wrapper accepts.
const MAX_SENSORS: u8 = 8;

/// Marker in a DPI list entry that carries the step size instead of a value.
const DPI_STEP_MARKER: u16 = 0xe000;

/// A DPI range reported by the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DpiRange {
    /// Lowest settable DPI.
    pub min: u16,
    /// Highest settable DPI.
    pub max: u16,
    /// Quantisation step in DPI.
    pub step: u16,
}

impl DpiRange {
    /// Clamp `dpi` into the range, then snap it to the nearest step.
    pub fn quantise(self, dpi: u16) -> u16 {
        let clamped = dpi.max(self.min).min(self.max);
        if self.step <= 1 {
            return clamped;
        }
        let offset = clamped.saturating_sub(self.min);
        let steps = (u32::from(offset) + u32::from(self.step) / 2) / u32::from(self.step);
        let snapped = u32::from(self.min) + steps * u32::from(self.step);
        snapped.min(u32::from(self.max)) as u16
    }
}

/// A sensor's current and default DPI, plus the range if the device reported it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DpiState {
    /// Current DPI.
    pub current: u16,
    /// Default DPI from the same reply.
    pub default: u16,
    /// Range parsed from the DPI list, when one was available.
    pub range: Option<DpiRange>,
}

/// Read sensor 0's DPI, its default, and its range.
pub fn read<T: HidppTransport>(device: &mut Device<T>) -> Result<DpiState, HidppError> {
    let count = device.call(FEATURE_ID, 0x00, &[])?;
    if *count.first().ok_or(HidppError::Short)? == 0 {
        return Err(HidppError::Unsupported);
    }
    let range = list(device, 0).ok();
    let reply = device.call(FEATURE_ID, 0x02, &[0x00])?;
    let (current, default) = parse_dpi(&reply)?;
    Ok(DpiState {
        current,
        default,
        range,
    })
}

/// Read the supported range for sensor 0.
pub fn range<T: HidppTransport>(device: &mut Device<T>) -> Result<DpiRange, HidppError> {
    let count = device.call(FEATURE_ID, 0x00, &[])?;
    let sensors = *count.first().ok_or(HidppError::Short)?;
    if sensors == 0 || sensors > MAX_SENSORS {
        return Err(HidppError::Unsupported);
    }
    list(device, 0)
}

fn list<T: HidppTransport>(device: &mut Device<T>, sensor: u8) -> Result<DpiRange, HidppError> {
    let reply = device.call(FEATURE_ID, 0x01, &[sensor])?;
    parse_list(&reply)
}

/// Parse a `getSensorDpiList` reply.
///
/// The reply starts with the sensor index, then big-endian entries. A zero entry
/// terminates the list. A value above `0xE000` is `0xE000 + step`, not a DPI.
pub fn parse_list(reply: &[u8]) -> Result<DpiRange, HidppError> {
    if reply.len() < 3 {
        return Err(HidppError::Short);
    }
    let mut min = 0u16;
    let mut max = 0u16;
    let mut step = 1u16;
    let mut index = 1;
    while index + 1 < reply.len() {
        let value = u16::from_be_bytes([reply[index], reply[index + 1]]);
        index += 2;
        if value == 0 {
            break;
        }
        if value > DPI_STEP_MARKER {
            step = value - DPI_STEP_MARKER;
        } else {
            if min == 0 || value < min {
                min = value;
            }
            if value > max {
                max = value;
            }
        }
    }
    if min == 0 || max == 0 || min > max {
        return Err(HidppError::Short);
    }
    Ok(DpiRange { min, max, step })
}

/// Parse a `getSensorDpi` reply: `[sensor, dpi_hi, dpi_lo, default_hi, ...]`.
pub fn parse_dpi(reply: &[u8]) -> Result<(u16, u16), HidppError> {
    if reply.len() < 5 {
        return Err(HidppError::Short);
    }
    let current = u16::from_be_bytes([reply[1], reply[2]]);
    let default = u16::from_be_bytes([reply[3], reply[4]]);
    if current == 0 {
        return Err(HidppError::Short);
    }
    Ok((current, default))
}

/// Encode a `setSensorDpi` parameter list.
pub fn encode_set(sensor: u8, dpi: u16) -> [u8; 3] {
    let bytes = dpi.to_be_bytes();
    [sensor, bytes[0], bytes[1]]
}

/// Set sensor 0's DPI and return what the device reads back.
///
/// The probed range is required: if the list call fails nothing is written.
/// After the write the value is read back; a read-back that still differs from
/// the quantised value after the retries is a [`HidppError::Verify`] error,
/// never a silent success.
pub fn set<T: HidppTransport>(device: &mut Device<T>, dpi: u16) -> Result<u16, HidppError> {
    let clamped = list(device, 0)?.quantise(dpi);
    device.call(FEATURE_ID, 0x03, &encode_set(0, clamped))?;
    let mut current = clamped;
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let reply = device.call(FEATURE_ID, 0x02, &[0x00])?;
        current = parse_dpi(&reply)?.0;
        if current == clamped {
            return Ok(current);
        }
    }
    Err(HidppError::Verify(format!(
        "dpi read-back {current} does not match written {clamped}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_encodes_16_bit_big_endian() {
        assert_eq!(encode_set(0, 1600), [0x00, 0x06, 0x40]);
        assert_eq!(encode_set(1, 25600), [0x01, 0x64, 0x00]);
    }

    #[test]
    fn dpi_reply_decodes_current_and_default() {
        let reply = [0x00, 0x06, 0x40, 0x0c, 0x80];
        assert_eq!(parse_dpi(&reply), Ok((1600, 3200)));
    }

    #[test]
    fn list_parses_min_max_and_step() {
        let reply = [
            0x00, 0x00, 0x64, 0x03, 0xe8, 0x00, 0x64, 0xe0, 0x32, 0x00, 0x00,
        ];
        let range = parse_list(&reply).unwrap();
        assert_eq!(
            range,
            DpiRange {
                min: 100,
                max: 1000,
                step: 50
            }
        );
    }

    #[test]
    fn list_ignores_trailing_zero_and_requires_a_value() {
        assert_eq!(
            parse_list(&[0x00, 0x00, 0x00, 0x00]),
            Err(HidppError::Short)
        );
    }

    #[test]
    fn quantise_clamps_and_snaps() {
        let range = DpiRange {
            min: 100,
            max: 1000,
            step: 50,
        };
        assert_eq!(range.quantise(51), 100);
        assert_eq!(range.quantise(523), 500);
        assert_eq!(range.quantise(526), 550);
        assert_eq!(range.quantise(5000), 1000);
    }

    #[test]
    fn short_dpi_reply_is_rejected() {
        assert_eq!(parse_dpi(&[0x00, 0x06]), Err(HidppError::Short));
        assert_eq!(
            parse_dpi(&[0x00, 0x00, 0x00, 0x00, 0x00]),
            Err(HidppError::Short)
        );
    }
}
