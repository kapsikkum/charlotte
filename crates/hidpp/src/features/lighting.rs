//! `0x8070` COLOR_LED_EFFECTS.
//!
//! Function 0 returns `[zone_count, nv_caps_u16, ext_caps_u16]`; function 1
//! returns one zone (`[index, location_u16, effect_count, persistency]`);
//! function 2 returns one effect description; function 3 writes a zone effect;
//! function 14 reads the current effect. The set payload is a long report:
//! `[zone, mode, 10 effect bytes, 1]`, where the trailing `1` asks the device to
//! persist the effect to flash.
//!
//! Only `off`, `fixed`, `breathing` and `cycle` are written. A device may report
//! other modes; they are read and reported as `unknown` rather than guessed.

use crate::device::Device;
use crate::{HidppError, HidppTransport};

/// Feature id.
pub const FEATURE_ID: u16 = 0x8070;

/// Largest zone count this wrapper accepts.
const MAX_ZONES: u8 = 16;

/// Effect mode bytes.
pub mod mode {
    /// LEDs off.
    pub const OFF: u8 = 0x00;
    /// Constant colour.
    pub const FIXED: u8 = 0x01;
    /// Breathing.
    pub const BREATHING: u8 = 0x02;
    /// Colour cycling.
    pub const CYCLE: u8 = 0x03;
    /// Colour wave.
    pub const WAVE: u8 = 0x04;
    /// Starlight (two colours).
    pub const STARLIGHT: u8 = 0x05;
    /// Custom animation.
    pub const CUSTOM: u8 = 0x0a;
}

/// One RGB colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    /// Red channel.
    pub r: u8,
    /// Green channel.
    pub g: u8,
    /// Blue channel.
    pub b: u8,
}

impl Rgb {
    /// Parse `#rrggbb` (case-insensitive).
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.strip_prefix('#')?;
        if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some(Self { r, g, b })
    }

    /// Lowercase `#rrggbb`.
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    const fn bytes(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }
}

/// One lighting zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedZone {
    /// Zone index used in requests.
    pub index: u8,
    /// HID++ location code: 1 primary, 2 logo, 3 left, 4 right, 5 combined.
    pub location: u16,
    /// Number of effects the zone advertises.
    pub effect_count: u8,
    /// Persistency capability bits.
    pub persistency: u8,
}

impl LedZone {
    /// Stable lowercase id derived from the location code.
    pub fn id(self) -> String {
        match self.location {
            0x01 => "primary".to_owned(),
            0x02 => "logo".to_owned(),
            0x03 => "left".to_owned(),
            0x04 => "right".to_owned(),
            0x05 => "combined".to_owned(),
            0x06..=0x0b => format!("primary{}", self.location - 0x05),
            other => format!("zone{other}"),
        }
    }

    /// Human-readable label.
    pub fn label(self) -> String {
        match self.location {
            0x00 => format!("Zone {}", self.index),
            0x01 => "Primary".to_owned(),
            0x02 => "Logo".to_owned(),
            0x03 => "Left side".to_owned(),
            0x04 => "Right side".to_owned(),
            0x05 => "Combined".to_owned(),
            0x06..=0x0b => format!("Primary {}", self.location - 0x05),
            other => format!("Zone {other:#04x}"),
        }
    }
}

/// One zone's effective lighting state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedEffect {
    /// Raw HID++ effect mode.
    pub mode: u8,
    /// Colour, when the mode carries one.
    pub color: Option<Rgb>,
    /// Intensity 0..=100.
    pub intensity: u8,
    /// Period or speed in milliseconds, when the mode carries one.
    pub period: u16,
}

impl LedEffect {
    /// Name used in module state: `off`, `fixed`, `breathing`, `cycle` or
    /// `unknown`.
    pub const fn name(self) -> &'static str {
        match self.mode {
            mode::OFF => "off",
            mode::FIXED => "fixed",
            mode::BREATHING => "breathing",
            mode::CYCLE => "cycle",
            _ => "unknown",
        }
    }

    /// A constant colour.
    pub const fn fixed(color: Rgb) -> Self {
        Self {
            mode: mode::FIXED,
            color: Some(color),
            intensity: 100,
            period: 0,
        }
    }

    /// Breathing, with intensity clamped to 1..=100.
    pub fn breathing(color: Rgb, intensity: u8, period: u16) -> Self {
        Self {
            mode: mode::BREATHING,
            color: Some(color),
            intensity: intensity.clamp(1, 100),
            period,
        }
    }

    /// Colour cycling, with intensity clamped to 1..=100.
    pub fn cycle(intensity: u8, period: u16) -> Self {
        Self {
            mode: mode::CYCLE,
            color: None,
            intensity: intensity.clamp(1, 100),
            period,
        }
    }

    /// LEDs off.
    pub const fn off() -> Self {
        Self {
            mode: mode::OFF,
            color: None,
            intensity: 0,
            period: 0,
        }
    }
}

/// One zone and its current effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedZoneState {
    /// The zone description.
    pub zone: LedZone,
    /// The effect currently applied to that zone.
    pub effect: LedEffect,
}

/// All discovered zones and their effects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedState {
    /// `(zone, effect)` pairs, in zone order.
    pub zones: Vec<LedZoneState>,
}

/// Read the feature info (`getInfo`).
///
/// Returns the zone count and capability words.
pub fn info<T: HidppTransport>(device: &mut Device<T>) -> Result<(u8, u16, u16), HidppError> {
    let reply = device.call(FEATURE_ID, 0x00, &[])?;
    if reply.len() < 5 {
        return Err(HidppError::Short);
    }
    let count = reply[0].min(MAX_ZONES);
    let nv_caps = u16::from_be_bytes([reply[1], reply[2]]);
    let ext_caps = u16::from_be_bytes([reply[3], reply[4]]);
    Ok((count, nv_caps, ext_caps))
}

/// Read one zone's description.
pub fn zone_info<T: HidppTransport>(
    device: &mut Device<T>,
    index: u8,
) -> Result<LedZone, HidppError> {
    let reply = device.call(FEATURE_ID, 0x01, &[index])?;
    parse_zone(index, &reply)
}

/// Parse a `getZoneInfo` reply.
pub fn parse_zone(requested: u8, reply: &[u8]) -> Result<LedZone, HidppError> {
    if reply.len() < 5 {
        return Err(HidppError::Short);
    }
    if reply[0] != 0 && reply[0] != requested {
        return Err(HidppError::Short);
    }
    Ok(LedZone {
        index: if reply[0] == 0 { requested } else { reply[0] },
        location: u16::from_be_bytes([reply[1], reply[2]]),
        effect_count: reply[3],
        persistency: reply[4],
    })
}

/// Read one zone's current effect.
pub fn zone_effect<T: HidppTransport>(
    device: &mut Device<T>,
    index: u8,
) -> Result<LedEffect, HidppError> {
    let reply = device.call(FEATURE_ID, 0x0e, &[index])?;
    parse_effect(index, &reply)
}

/// Parse a `getZoneEffect` reply.
pub fn parse_effect(zone: u8, reply: &[u8]) -> Result<LedEffect, HidppError> {
    if reply.len() < 10 {
        return Err(HidppError::Short);
    }
    if reply[0] != zone {
        return Err(HidppError::Short);
    }
    let effect_mode = reply[1];
    let color = Some(Rgb {
        r: reply[2],
        g: reply[3],
        b: reply[4],
    });
    Ok(match effect_mode {
        mode::OFF => LedEffect::off(),
        mode::FIXED => LedEffect {
            mode: effect_mode,
            color,
            intensity: 100,
            period: 0,
        },
        mode::BREATHING => LedEffect {
            mode: effect_mode,
            color,
            intensity: normalize_intensity(reply[8]),
            period: u16::from_be_bytes([reply[5], reply[6]]),
        },
        mode::CYCLE => LedEffect {
            mode: effect_mode,
            color: None,
            intensity: normalize_intensity(reply[9]),
            period: u16::from_be_bytes([reply[7], reply[8]]),
        },
        _ => LedEffect {
            mode: effect_mode,
            color: None,
            intensity: 0,
            period: 0,
        },
    })
}

const fn normalize_intensity(value: u8) -> u8 {
    if value == 0 || value > 100 {
        100
    } else {
        value
    }
}

/// Encode a `setZoneEffect` parameter list. The result is a long report.
pub fn encode_set(zone: u8, effect: &LedEffect) -> Result<Vec<u8>, HidppError> {
    let mut body = [0u8; 10];
    match effect.mode {
        mode::OFF => {}
        mode::FIXED => {
            let color = effect.color.ok_or(HidppError::Unsupported)?;
            body[0..3].copy_from_slice(&color.bytes());
        }
        mode::BREATHING => {
            let color = effect.color.ok_or(HidppError::Unsupported)?;
            body[0..3].copy_from_slice(&color.bytes());
            let period = effect.period.to_be_bytes();
            body[3] = period[0];
            body[4] = period[1];
            body[6] = effect.intensity.clamp(1, 100);
        }
        mode::CYCLE => {
            let period = effect.period.to_be_bytes();
            body[5] = period[0];
            body[6] = period[1];
            body[7] = effect.intensity.clamp(1, 100);
        }
        _ => return Err(HidppError::Unsupported),
    }

    let mut params = Vec::with_capacity(13);
    params.push(zone);
    params.push(effect.mode);
    params.extend_from_slice(&body);
    params.push(1);
    Ok(params)
}

/// Encode a `setZoneEffect` payload with an explicit persist byte.
fn encode_set_persist(zone: u8, effect: &LedEffect, persist: bool) -> Result<Vec<u8>, HidppError> {
    let mut params = encode_set(zone, effect)?;
    *params.last_mut().ok_or(HidppError::Short)? = u8::from(persist);
    Ok(params)
}

/// Read every zone and its current effect.
///
/// Zones whose description or effect reply does not parse are skipped. When no
/// zone can be read the feature is treated as absent, so the module never
/// advertises a lighting control it cannot read.
pub fn read<T: HidppTransport>(device: &mut Device<T>) -> Result<LedState, HidppError> {
    let (count, _, _) = info(device)?;
    if count == 0 {
        return Err(HidppError::Unsupported);
    }
    let mut zones = Vec::new();
    for index in 0..count {
        let zone = match zone_info(device, index) {
            Ok(zone) => zone,
            Err(_) => continue,
        };
        let effect = match zone_effect(device, index) {
            Ok(effect) => effect,
            Err(_) => continue,
        };
        zones.push(LedZoneState { zone, effect });
    }
    if zones.is_empty() {
        return Err(HidppError::Unsupported);
    }
    Ok(LedState { zones })
}

/// Write one zone effect and return the effect the device reads back.
///
/// The zone is probed first: the persist byte is `1` only when the zone
/// reports a non-zero persistency capability, else `0`. A read-back that does
/// not match the written effect is a [`HidppError::Verify`] error.
pub fn set<T: HidppTransport>(
    device: &mut Device<T>,
    zone: u8,
    effect: &LedEffect,
) -> Result<LedEffect, HidppError> {
    let info = zone_info(device, zone)?;
    let params = encode_set_persist(zone, effect, info.persistency != 0)?;
    device.call(FEATURE_ID, 0x03, &params)?;
    let reply = device.call(FEATURE_ID, 0x0e, &[zone])?;
    let actual = parse_effect(zone, &reply)?;
    let expected_intensity = match effect.mode {
        mode::OFF => 0,
        _ => normalize_intensity(effect.intensity),
    };
    if actual.mode != effect.mode
        || actual.color != effect.color
        || actual.period != effect.period
        || actual.intensity != expected_intensity
    {
        return Err(HidppError::Verify(format!(
            "lighting read-back for zone {zone} does not match written effect"
        )));
    }
    Ok(actual)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color() -> Rgb {
        Rgb {
            r: 0x12,
            g: 0x34,
            b: 0x56,
        }
    }

    #[test]
    fn colour_round_trips_through_hex() {
        assert_eq!(
            Rgb::parse("#12AB56"),
            Some(Rgb {
                r: 0x12,
                g: 0xab,
                b: 0x56
            })
        );
        assert_eq!(color().to_hex(), "#123456");
        assert_eq!(Rgb::parse("123456"), None);
        assert_eq!(Rgb::parse("#12345"), None);
        assert_eq!(Rgb::parse("#zzzzzz"), None);
    }

    #[test]
    fn fixed_set_payload_is_a_long_report() {
        let params = encode_set(2, &LedEffect::fixed(color())).unwrap();
        assert_eq!(params.len(), 13);
        assert_eq!(&params[..7], &[2, 0x01, 0x12, 0x34, 0x56, 0x00, 0x00]);
        assert_eq!(params[12], 1);
    }

    #[test]
    fn breathing_set_encodes_period_and_intensity() {
        let params = encode_set(0, &LedEffect::breathing(color(), 60, 3000)).unwrap();
        assert_eq!(params[0], 0);
        assert_eq!(params[1], mode::BREATHING);
        assert_eq!(&params[2..5], &[0x12, 0x34, 0x56]);
        assert_eq!(u16::from_be_bytes([params[5], params[6]]), 3000);
        assert_eq!(params[8], 60);
    }

    #[test]
    fn cycle_set_encodes_period_and_intensity() {
        let params = encode_set(1, &LedEffect::cycle(80, 5000)).unwrap();
        assert_eq!(params[1], mode::CYCLE);
        assert_eq!(u16::from_be_bytes([params[7], params[8]]), 5000);
        assert_eq!(params[9], 80);
    }

    #[test]
    fn unknown_effect_cannot_be_written() {
        let effect = LedEffect {
            mode: mode::WAVE,
            color: Some(color()),
            intensity: 50,
            period: 0,
        };
        assert_eq!(encode_set(0, &effect), Err(HidppError::Unsupported));
    }

    #[test]
    fn effect_replies_decode_fixed_and_breathing() {
        let fixed = parse_effect(0, &[0, mode::FIXED, 0x12, 0x34, 0x56, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(fixed, LedEffect::fixed(color()));

        let breath = parse_effect(
            0,
            &[0, mode::BREATHING, 0x12, 0x34, 0x56, 0x0b, 0xb8, 0, 70, 0],
        )
        .unwrap();
        assert_eq!(breath.intensity, 70);
        assert_eq!(breath.period, 3000);
    }

    #[test]
    fn persist_byte_follows_the_capability() {
        let effect = LedEffect::fixed(color());
        assert_eq!(encode_set_persist(0, &effect, true).unwrap()[12], 1);
        assert_eq!(encode_set_persist(0, &effect, false).unwrap()[12], 0);
    }

    #[test]
    fn zone_reply_for_a_different_zone_is_rejected() {
        assert_eq!(
            parse_zone(1, &[0, 0x00, 0x02, 3, 1]),
            Ok(LedZone {
                index: 1,
                location: 2,
                effect_count: 3,
                persistency: 1,
            })
        );
        assert_eq!(
            parse_zone(1, &[2, 0x00, 0x02, 3, 1]),
            Err(HidppError::Short)
        );
        assert_eq!(parse_zone(1, &[1, 0x00, 0x02, 3, 1]).unwrap().index, 1);
    }

    #[test]
    fn effect_reply_for_a_different_zone_is_rejected() {
        assert_eq!(
            parse_effect(1, &[0, mode::OFF, 0, 0, 0, 0, 0, 0, 0, 0]),
            Err(HidppError::Short)
        );
    }

    #[test]
    fn zone_ids_and_labels_follow_locations() {
        let zone = LedZone {
            index: 0,
            location: 2,
            effect_count: 3,
            persistency: 0,
        };
        assert_eq!(zone.id(), "logo");
        assert_eq!(zone.label(), "Logo");
    }
}
