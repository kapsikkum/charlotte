//! `0x8080` PER_KEY_LIGHTING (legacy per-key RGB).
//!
//! Keys are addressed by `(key_type, key_id)`: `key_type` is a single-bit
//! `u16` and `key_id` is a USB HID usage on the keyboard key type. Function 0
//! returns the type-flags bitmask; function 1 returns one type's reported key
//! count; function 2 pages the live `(key_id, R, G, B)` entries, 14 per
//! very-long (`0x12`) frame; function 3 stages colours, up to 14 entries per
//! frame; function 5 flushes the staged colours to the LEDs. The reported
//! count from function 1 can disagree with the live ids function 2 lists
//! (on a G512 it reports 104 keyboard keys while function 2 lists 111 ids),
//! so function 2 is the authority for which keys exist.
//!
//! The sibling feature `0x8081` (zone-addressed per-key lighting v2) is a
//! different payload family and is not implemented here; a device answers
//! one or the other.

use std::thread;
use std::time::Duration;

use crate::device::Device;
use crate::features::lighting::Rgb;
use crate::{HidppError, HidppTransport};

/// Feature id.
pub const FEATURE_ID: u16 = 0x8080;

/// Entries one function-2 page or function-3 frame can carry.
pub const KEYS_PER_FRAME: usize = 14;

/// Upper bound on function-2 pages read for one key type.
const MAX_PAGES: usize = 32;

/// Key types this wrapper probes. Bits outside this set are never probed:
/// there is no public legend for them.
const KNOWN_KEY_TYPES: [u16; 6] = [0x0001, 0x0002, 0x0004, 0x0008, 0x0010, 0x0040];

/// HID++ error byte for "device busy" on the flush function.
const ERROR_BUSY: u8 = 0x08;

/// One key's colour under one key type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyColor {
    /// Single-bit key type (`0x01` keyboard, `0x40` indicators, …).
    pub key_type: u16,
    /// USB HID usage (keyboard key type) or a vendor-local id elsewhere.
    pub key_id: u8,
    /// Colour staged for the key.
    pub color: Rgb,
}

/// One probed key type and its live keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerKeyTypeState {
    /// The key type.
    pub key_type: u16,
    /// Count function 1 reported for this type. Informational only: on a
    /// G512 it disagrees with the live ids, so nothing gates on it.
    pub reported_count: u16,
    /// Live keys from function 2, in page order.
    pub keys: Vec<KeyColor>,
}

/// Every probed key type and its live keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerKeyState {
    /// `(key_type, keys)` pairs, in [`KNOWN_KEY_TYPES`] probe order.
    pub types: Vec<PerKeyTypeState>,
}

impl PerKeyState {
    /// Every live key across all probed types.
    pub fn all_keys(&self) -> Vec<KeyColor> {
        self.types
            .iter()
            .flat_map(|state| state.keys.iter().copied())
            .collect()
    }
}

/// Read the feature info (`getInfo`): the key-type flags bitmask.
pub fn info<T: HidppTransport>(device: &mut Device<T>) -> Result<u16, HidppError> {
    let reply = device.call(FEATURE_ID, 0x00, &[])?;
    parse_info(&reply)
}

/// Parse a `getInfo` reply: type flags are the big-endian `u16` at byte 0.
pub fn parse_info(reply: &[u8]) -> Result<u16, HidppError> {
    if reply.len() < 2 {
        return Err(HidppError::Short);
    }
    Ok(u16::from_be_bytes([reply[0], reply[1]]))
}

/// Read one key type's info (`getKeyTypeInfo`).
pub fn key_type_info<T: HidppTransport>(
    device: &mut Device<T>,
    key_type: u16,
) -> Result<(u16, [u8; 3]), HidppError> {
    let reply = device.call(FEATURE_ID, 0x01, &key_type.to_be_bytes())?;
    parse_key_type_info(&reply)
}

/// Parse a `getKeyTypeInfo` reply: reported count `u16` BE at byte 0, then
/// three parameter bytes.
pub fn parse_key_type_info(reply: &[u8]) -> Result<(u16, [u8; 3]), HidppError> {
    if reply.len() < 5 {
        return Err(HidppError::Short);
    }
    Ok((
        u16::from_be_bytes([reply[0], reply[1]]),
        [reply[2], reply[3], reply[4]],
    ))
}

/// Encode a `getKeyColors` request: key type, page start index, persistence 0.
pub fn encode_get(key_type: u16, start_index: u16) -> [u8; 5] {
    let mut params = [0u8; 5];
    params[0..2].copy_from_slice(&key_type.to_be_bytes());
    params[2..4].copy_from_slice(&start_index.to_be_bytes());
    params
}

/// Parse one `getKeyColors` page.
///
/// The reply starts with the echoed `(key_type, start_index)` header, then
/// `(key_id, R, G, B)` entries. Entries with key id 0 are padding and are
/// dropped. A header that does not echo the request is [`HidppError::Short`].
pub fn parse_color_page(
    key_type: u16,
    start_index: u16,
    reply: &[u8],
) -> Result<Vec<KeyColor>, HidppError> {
    if reply.len() < 4 {
        return Err(HidppError::Short);
    }
    let echoed_type = u16::from_be_bytes([reply[0], reply[1]]);
    let echoed_start = u16::from_be_bytes([reply[2], reply[3]]);
    if echoed_type != key_type || echoed_start != start_index {
        return Err(HidppError::Short);
    }
    let mut keys = Vec::new();
    for entry in reply[4..].chunks_exact(4).take(KEYS_PER_FRAME) {
        if entry[0] == 0 {
            continue;
        }
        keys.push(KeyColor {
            key_type,
            key_id: entry[0],
            color: Rgb {
                r: entry[1],
                g: entry[2],
                b: entry[3],
            },
        });
    }
    Ok(keys)
}

/// Read every live key of one key type, paging until an empty page.
///
/// Each page either contributes new ids or ends the walk, so a duplicate id
/// (or more than [`MAX_PAGES`] pages) is a malformed reply.
pub fn get_colors<T: HidppTransport>(
    device: &mut Device<T>,
    key_type: u16,
) -> Result<Vec<KeyColor>, HidppError> {
    let mut keys: Vec<KeyColor> = Vec::new();
    for page in 0..MAX_PAGES {
        let start_index = (page * KEYS_PER_FRAME) as u16;
        let reply = device.call(FEATURE_ID, 0x02, &encode_get(key_type, start_index))?;
        let page_keys = parse_color_page(key_type, start_index, &reply)?;
        if page_keys.is_empty() {
            return Ok(keys);
        }
        for key in page_keys {
            if keys.iter().any(|seen| seen.key_id == key.key_id) {
                return Err(HidppError::Short);
            }
            keys.push(key);
        }
    }
    Err(HidppError::Short)
}

/// Encode one `setKeyColors` frame payload: key type, entry count, then
/// `(key_id, R, G, B)` entries. At most [`KEYS_PER_FRAME`] entries fit.
pub fn encode_set(key_type: u16, entries: &[(u8, Rgb)]) -> Result<Vec<u8>, HidppError> {
    if entries.is_empty() || entries.len() > KEYS_PER_FRAME || key_type == 0 {
        return Err(HidppError::Unsupported);
    }
    let mut params = Vec::with_capacity(4 + entries.len() * 4);
    params.extend_from_slice(&key_type.to_be_bytes());
    params.extend_from_slice(&(entries.len() as u16).to_be_bytes());
    for (key_id, color) in entries {
        params.push(*key_id);
        params.extend_from_slice(&[color.r, color.g, color.b]);
    }
    Ok(params)
}

/// Probe every advertised known key type.
///
/// A type is included only when function 1 answers for it and function 2
/// lists at least one live key. When no type survives, the feature is
/// treated as absent.
pub fn read<T: HidppTransport>(device: &mut Device<T>) -> Result<PerKeyState, HidppError> {
    let flags = info(device)?;
    if flags & KNOWN_KEY_TYPES.iter().fold(0u16, |mask, kt| mask | kt) == 0 {
        return Err(HidppError::Unsupported);
    }
    let mut types = Vec::new();
    for key_type in KNOWN_KEY_TYPES {
        if flags & key_type == 0 {
            continue;
        }
        let (reported_count, _) = match key_type_info(device, key_type) {
            Ok(info) => info,
            Err(_) => continue,
        };
        let keys = match get_colors(device, key_type) {
            Ok(keys) if !keys.is_empty() => keys,
            _ => continue,
        };
        types.push(PerKeyTypeState {
            key_type,
            reported_count,
            keys,
        });
    }
    if types.is_empty() {
        return Err(HidppError::Unsupported);
    }
    Ok(PerKeyState { types })
}

/// Flush staged colours (`flushLeds`), retrying briefly while the device
/// reports busy. The device is still applying the staged writes then.
fn flush<T: HidppTransport>(device: &mut Device<T>) -> Result<(), HidppError> {
    let mut last = HidppError::Error(ERROR_BUSY);
    for _ in 0..5 {
        match device.call(FEATURE_ID, 0x05, &[]) {
            Ok(_) => return Ok(()),
            Err(HidppError::Error(ERROR_BUSY)) => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error),
        }
        last = HidppError::Error(ERROR_BUSY);
    }
    Err(last)
}

/// Stage `updates`, flush, and return the colours read back for them.
///
/// Updates are grouped by key type and sent 14 entries per frame, waiting
/// for each frame's reply before sending the next. A read-back that is
/// missing a key or disagrees on its colour is a [`HidppError::Verify`]
/// error.
pub fn set<T: HidppTransport>(
    device: &mut Device<T>,
    updates: &[KeyColor],
) -> Result<Vec<KeyColor>, HidppError> {
    if updates.is_empty() {
        return Err(HidppError::Unsupported);
    }
    if updates.iter().any(|update| update.key_type == 0) {
        return Err(HidppError::Unsupported);
    }

    let mut order: Vec<u16> = Vec::new();
    for update in updates {
        if !order.contains(&update.key_type) {
            order.push(update.key_type);
        }
    }
    for key_type in &order {
        let entries: Vec<(u8, Rgb)> = updates
            .iter()
            .filter(|update| update.key_type == *key_type)
            .map(|update| (update.key_id, update.color))
            .collect();
        for chunk in entries.chunks(KEYS_PER_FRAME) {
            let params = encode_set(*key_type, chunk)?;
            device.call(FEATURE_ID, 0x03, &params)?;
        }
    }
    flush(device)?;

    let mut live_by_type: Vec<(u16, Vec<KeyColor>)> = Vec::new();
    for key_type in &order {
        live_by_type.push((*key_type, get_colors(device, *key_type)?));
    }
    let mut actual = Vec::with_capacity(updates.len());
    for update in updates {
        let empty: &[KeyColor] = &[];
        let live = live_by_type
            .iter()
            .find(|(key_type, _)| key_type == &update.key_type)
            .map(|(_, keys)| keys.as_slice())
            .unwrap_or(empty);
        let read_back = live
            .iter()
            .find(|key| key.key_id == update.key_id)
            .copied()
            .ok_or_else(|| {
                HidppError::Verify(format!(
                    "per-key read-back has no key {} for type {:#06x}",
                    update.key_id, update.key_type
                ))
            })?;
        if read_back.color != update.color {
            return Err(HidppError::Verify(format!(
                "per-key read-back for key {} type {:#06x} does not match written colour",
                update.key_id, update.key_type
            )));
        }
        actual.push(read_back);
    }
    Ok(actual)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }

    #[test]
    fn info_reply_decodes_type_flags() {
        // G512 fn0 reply params, captured on hardware.
        let reply = [0x00, 0x41, 0x00, 0x00, 0x01, 0x00, 0x02, 0x00];
        assert_eq!(parse_info(&reply), Ok(0x0041));
        assert_eq!(parse_info(&[0x00]), Err(HidppError::Short));
    }

    #[test]
    fn key_type_info_decodes_count_and_params() {
        assert_eq!(
            parse_key_type_info(&[0x00, 0x68, 0xff, 0xff, 0xff, 0x00]),
            Ok((104, [0xff, 0xff, 0xff]))
        );
        assert_eq!(
            parse_key_type_info(&[0x00, 0x03, 0xff, 0xff, 0xff]),
            Ok((3, [0xff, 0xff, 0xff]))
        );
        assert_eq!(parse_key_type_info(&[0x00, 0x68]), Err(HidppError::Short));
    }

    fn page(key_type: u16, start: u16, entries: &[(u8, Rgb)]) -> Vec<u8> {
        let mut reply = Vec::new();
        reply.extend_from_slice(&key_type.to_be_bytes());
        reply.extend_from_slice(&start.to_be_bytes());
        for (key_id, color) in entries {
            reply.extend_from_slice(&[*key_id, color.r, color.g, color.b]);
        }
        reply.resize(60, 0);
        reply
    }

    #[test]
    fn color_page_decodes_entries_and_skips_padding() {
        // First G512 keyboard page: usages 4..=17, all black.
        let entries: Vec<(u8, Rgb)> = (4..=17u8).map(|id| (id, rgb(0, 0, 0))).collect();
        let reply = page(0x0001, 0, &entries);
        let keys = parse_color_page(0x0001, 0, &reply).unwrap();
        assert_eq!(keys.len(), 14);
        assert_eq!(
            keys[0],
            KeyColor {
                key_type: 1,
                key_id: 4,
                color: rgb(0, 0, 0)
            }
        );
        assert_eq!(keys[13].key_id, 17);

        // Zero padding after the live entries is dropped, never a key.
        let reply = page(0x0040, 0, &[(1, rgb(1, 2, 3)), (2, rgb(0, 0, 0))]);
        let keys = parse_color_page(0x0040, 0, &reply).unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].color, rgb(1, 2, 3));
    }

    #[test]
    fn color_page_rejects_a_header_that_does_not_echo_the_request() {
        let reply = page(0x0001, 14, &[(18, rgb(0, 0, 0))]);
        assert_eq!(parse_color_page(0x0001, 0, &reply), Err(HidppError::Short));
        assert_eq!(parse_color_page(0x0040, 14, &reply), Err(HidppError::Short));
        assert_eq!(
            parse_color_page(0x0001, 14, &reply[..3]),
            Err(HidppError::Short)
        );
    }

    #[test]
    fn set_payload_encodes_type_count_and_entries() {
        let params = encode_set(0x0001, &[(4, rgb(0xff, 0x00, 0xff))]).unwrap();
        assert_eq!(params, vec![0x00, 0x01, 0x00, 0x01, 0x04, 0xff, 0x00, 0xff]);

        let entries: Vec<(u8, Rgb)> = (4..=17u8).map(|id| (id, rgb(1, 2, 3))).collect();
        let params = encode_set(0x0001, &entries).unwrap();
        assert_eq!(params.len(), 60);
        assert_eq!(&params[4..8], &[4, 1, 2, 3]);
    }

    #[test]
    fn set_payload_rejects_empty_oversized_and_typeless_frames() {
        assert_eq!(encode_set(0x0001, &[]), Err(HidppError::Unsupported));
        let entries: Vec<(u8, Rgb)> = (0..15u8).map(|id| (id, rgb(0, 0, 0))).collect();
        assert_eq!(encode_set(0x0001, &entries), Err(HidppError::Unsupported));
        assert_eq!(
            encode_set(0x0000, &[(4, rgb(0, 0, 0))]),
            Err(HidppError::Unsupported)
        );
    }

    #[test]
    fn get_request_encodes_type_start_and_zero_persistence() {
        assert_eq!(encode_get(0x0040, 14), [0x00, 0x40, 0x00, 0x0e, 0x00]);
    }
}
