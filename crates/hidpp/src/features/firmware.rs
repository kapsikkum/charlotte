//! `0x0003` DEVICE_FW_VERSION.
//!
//! Function 0 returns the entity count; function 1 returns one entity:
//! entity index/kind, three ASCII name bytes, major, minor, and a 16-bit build
//! number. Firmware entities use kind 0 or 1; hardware entities (kind 3) carry a
//! hardware revision instead of a version and are not shown as firmware.

use crate::device::Device;
use crate::{HidppError, HidppTransport};

/// Feature id.
pub const FEATURE_ID: u16 = 0x0003;

/// Largest entity table this wrapper reads.
const MAX_ENTITIES: usize = 8;

/// One firmware entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmwareEntity {
    /// Entity index in the device table.
    pub index: u8,
    /// Low nibble of the first reply byte: 0 main, 1 other firmware, 3 hardware.
    pub kind: u8,
    /// Three-character ASCII name, trailing NULs removed.
    pub name: String,
    /// Version text, `MM.mm` or `MM.mm.BBBBB` when a build number is present.
    pub version: String,
}

/// Read every firmware entity the device exposes.
pub fn read<T: HidppTransport>(device: &mut Device<T>) -> Result<Vec<FirmwareEntity>, HidppError> {
    let count_reply = device.call(FEATURE_ID, 0x00, &[])?;
    let count = count_reply.first().copied().ok_or(HidppError::Short)?;
    if count == 0 {
        return Err(HidppError::Unsupported);
    }

    let mut entities = Vec::new();
    for index in 0..count.min(MAX_ENTITIES as u8) {
        let reply = match device.call(FEATURE_ID, 0x01, &[index]) {
            Ok(reply) => reply,
            Err(_) => continue,
        };
        if reply.len() < 8 {
            continue;
        }
        let kind = reply[0] & 0x0f;
        if kind > 1 {
            continue;
        }
        entities.push(parse_entity(index, &reply));
    }

    if entities.is_empty() {
        return Err(HidppError::Short);
    }
    Ok(entities)
}

/// Parse one `getEntityInfo` reply. `index` is the index that was requested.
pub fn parse_entity(index: u8, reply: &[u8]) -> FirmwareEntity {
    let name = reply
        .get(1..reply.len().min(4))
        .map(|bytes| {
            String::from_utf8_lossy(bytes)
                .trim_end_matches('\0')
                .trim()
                .to_owned()
        })
        .unwrap_or_default();
    let major = reply.get(4).copied().unwrap_or(0);
    let minor = reply.get(5).copied().unwrap_or(0);
    let build = reply
        .get(6..8)
        .map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
        .unwrap_or(0);
    let mut version = format!("{major:02X}.{minor:02X}");
    if build != 0 {
        version.push_str(&format!(".B{build:04X}"));
    }
    FirmwareEntity {
        index,
        kind: reply.first().copied().unwrap_or(0) & 0x0f,
        name,
        version,
    }
}

/// Render the firmware table as one line for the `device.firmware` readout.
pub fn display(entities: &[FirmwareEntity]) -> String {
    entities
        .iter()
        .map(|entity| {
            if entity.name.is_empty() {
                entity.version.clone()
            } else {
                format!("{} {}", entity.name, entity.version)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entity_layout_parses_name_version_and_build() {
        let reply = [0x00, b'R', b'Q', b'M', 0x23, 0x01, 0x00, 0x1e];
        let entity = parse_entity(0, &reply);
        assert_eq!(entity.name, "RQM");
        assert_eq!(entity.version, "23.01.B001E");
        assert_eq!(display(&[entity]), "RQM 23.01.B001E");
    }

    #[test]
    fn entity_without_build_has_no_suffix() {
        let reply = [0x01, b'A', b'B', b'C', 0x02, 0x03, 0x00, 0x00];
        assert_eq!(parse_entity(1, &reply).version, "02.03");
    }

    #[test]
    fn short_entity_reply_does_not_panic() {
        let entity = parse_entity(0, &[0x00, b'X']);
        assert_eq!(entity.name, "X");
        assert_eq!(entity.version, "00.00");
    }
}
