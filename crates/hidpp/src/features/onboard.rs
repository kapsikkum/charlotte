//! Onboard profiles (`0x8100`): profile memory, button bindings and macros.
//!
//! The device keeps its profiles in a small flash memory split into fixed-size
//! sectors. Sector 0 is a directory; each enabled profile lives in its own
//! sector; the sectors after the profiles are free for macros. Every sector ends
//! in a big-endian CRC-16/CCITT-FALSE (init `0xffff`, polynomial `0x1021`) over
//! the bytes before it.
//!
//! Function numbers: `0` description, `1` set mode, `2` get mode, `3` set
//! profile, `4` get profile, `5` memory read, `6` memory write start, `7` memory
//! write chunk, `8` memory write end. Memory moves in 16-byte chunks.
//!
//! This layer never writes sector 0 and never touches anything outside the
//! sector range the device itself reports. Every write is read back and compared
//! before it is reported as done. Layouts were cross-checked against public
//! protocol notes and verified against a G502 HERO; see
//! `modules/logitech-hidpp/CLEANROOM.md`.

use crate::{Device, HidppError, HidppTransport};

/// Feature id of onboard profiles.
pub const FEATURE_ID: u16 = 0x8100;

const FN_DESCRIPTION: u8 = 0x00;
const FN_GET_MODE: u8 = 0x02;
const FN_GET_PROFILE: u8 = 0x04;
const FN_READ: u8 = 0x05;
const FN_WRITE_START: u8 = 0x06;
const FN_WRITE_CHUNK: u8 = 0x07;
const FN_WRITE_END: u8 = 0x08;

/// Bytes moved by one read or write request.
pub const CHUNK: usize = 16;

/// Offset of the first button binding inside a format-2 profile sector.
pub const BUTTONS_OFFSET: usize = 32;

/// Size of one button binding.
pub const BINDING_SIZE: usize = 4;

/// Memory layout reported by function 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Description {
    /// Memory model.
    pub memory_model: u8,
    /// Profile format (2 on the G502 HERO).
    pub profile_format: u8,
    /// Macro format.
    pub macro_format: u8,
    /// Number of profile slots.
    pub profile_count: u8,
    /// Number of buttons per profile.
    pub button_count: u8,
    /// Number of sectors, directory included.
    pub sector_count: u8,
    /// Size of one sector in bytes.
    pub sector_size: u16,
}

impl Description {
    /// First sector available for macros: the one after the last profile.
    pub const fn first_macro_sector(&self) -> u8 {
        self.profile_count + 1
    }
}

/// Parse a function-0 reply.
pub fn parse_description(reply: &[u8]) -> Result<Description, HidppError> {
    if reply.len() < 9 {
        return Err(HidppError::Short);
    }
    let description = Description {
        memory_model: reply[0],
        profile_format: reply[1],
        macro_format: reply[2],
        profile_count: reply[3],
        button_count: reply[5],
        sector_count: reply[6],
        sector_size: u16::from_be_bytes([reply[7], reply[8]]),
    };
    // A sector must hold a CRC and be a whole number of chunks, otherwise the
    // chunked transfers below would run off the end of it.
    if description.sector_size < 4
        || usize::from(description.sector_size) % CHUNK != 0
        || description.sector_count < 2
        || description.profile_count == 0
        || description.profile_count >= description.sector_count
    {
        return Err(HidppError::Short);
    }
    Ok(description)
}

/// Read the memory description.
pub fn description<T: HidppTransport>(device: &mut Device<T>) -> Result<Description, HidppError> {
    parse_description(&device.call(FEATURE_ID, FN_DESCRIPTION, &[])?)
}

/// `true` when the device runs its onboard profiles (mode 1) rather than host mode.
pub fn onboard_mode_active<T: HidppTransport>(device: &mut Device<T>) -> Result<bool, HidppError> {
    let reply = device.call(FEATURE_ID, FN_GET_MODE, &[])?;
    Ok(*reply.first().ok_or(HidppError::Short)? == 1)
}

/// The active profile, 1-based.
pub fn current_profile<T: HidppTransport>(device: &mut Device<T>) -> Result<u8, HidppError> {
    let reply = device.call(FEATURE_ID, FN_GET_PROFILE, &[])?;
    match reply.get(1) {
        Some(index) if *index > 0 => Ok(*index),
        _ => Err(HidppError::Short),
    }
}

/// CRC-16/CCITT-FALSE: init `0xffff`, polynomial `0x1021`, no reflection.
pub fn crc16_ccitt(data: &[u8]) -> u16 {
    let mut crc = 0xffffu16;
    for byte in data {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// `true` when the last two bytes of `sector` are the CRC of the rest.
pub fn sector_crc_ok(sector: &[u8]) -> bool {
    if sector.len() < 4 {
        return false;
    }
    let (body, tail) = sector.split_at(sector.len() - 2);
    crc16_ccitt(body) == u16::from_be_bytes([tail[0], tail[1]])
}

/// Overwrite the trailing two bytes of `sector` with the CRC of the rest.
pub fn seal_sector(sector: &mut [u8]) {
    let split = sector.len() - 2;
    let crc = crc16_ccitt(&sector[..split]);
    sector[split..].copy_from_slice(&crc.to_be_bytes());
}

/// Read one whole sector.
pub fn read_sector<T: HidppTransport>(
    device: &mut Device<T>,
    description: &Description,
    sector: u8,
) -> Result<Vec<u8>, HidppError> {
    if sector >= description.sector_count {
        return Err(HidppError::Error(0x02));
    }
    let size = usize::from(description.sector_size);
    let mut data = Vec::with_capacity(size);
    for offset in (0..size).step_by(CHUNK) {
        let mut params = [0u8; 4];
        params[..2].copy_from_slice(&u16::from(sector).to_be_bytes());
        params[2..].copy_from_slice(&(offset as u16).to_be_bytes());
        let reply = device.call(FEATURE_ID, FN_READ, &params)?;
        let chunk = reply.get(..CHUNK).ok_or(HidppError::Short)?;
        data.extend_from_slice(chunk);
    }
    Ok(data)
}

/// Write one whole sector and verify it by reading it back.
///
/// `data` must already be sealed (see [`seal_sector`]). Sector 0, the directory,
/// is refused, as is any sector the device did not declare. A failed
/// read-back returns [`HidppError::Verify`].
pub fn write_sector<T: HidppTransport>(
    device: &mut Device<T>,
    description: &Description,
    sector: u8,
    data: &[u8],
) -> Result<(), HidppError> {
    if sector == 0 || sector >= description.sector_count {
        return Err(HidppError::Error(0x02));
    }
    if data.len() != usize::from(description.sector_size) || !sector_crc_ok(data) {
        return Err(HidppError::Error(0x02));
    }
    // Keep what is there now, so a store that fails half way can be undone.
    let original = read_sector(device, description, sector).ok();
    match store_and_verify(device, description, sector, data) {
        Ok(()) => Ok(()),
        Err(error) => {
            let recovery = match original {
                Some(original) => match store_and_verify(device, description, sector, &original) {
                    Ok(()) => "the original sector was written back and verified".to_owned(),
                    Err(again) => format!(
                        "writing the original sector back also failed ({again}); \
                         the device may hold a damaged sector"
                    ),
                },
                None => {
                    "the original sector could not be read first, so it was not restored".to_owned()
                }
            };
            Err(HidppError::Verify(format!(
                "sector {sector} write failed ({error}); {recovery}"
            )))
        }
    }
}

/// Write the sector without any sanity checks, then read it back.
fn store_and_verify<T: HidppTransport>(
    device: &mut Device<T>,
    description: &Description,
    sector: u8,
    data: &[u8],
) -> Result<(), HidppError> {
    let mut start = [0u8; 6];
    start[..2].copy_from_slice(&u16::from(sector).to_be_bytes());
    start[4..].copy_from_slice(&description.sector_size.to_be_bytes());
    device.call(FEATURE_ID, FN_WRITE_START, &start)?;
    for chunk in data.chunks(CHUNK) {
        device.call(FEATURE_ID, FN_WRITE_CHUNK, chunk)?;
    }
    device.call(FEATURE_ID, FN_WRITE_END, &[])?;

    let stored = read_sector(device, description, sector)?;
    if stored != data {
        return Err(HidppError::Verify(format!(
            "sector {sector} differs after writing"
        )));
    }
    Ok(())
}

/// Sector that holds `profile` (1-based), from the directory sector.
pub fn profile_sector(directory: &[u8], profile: u8) -> Result<u8, HidppError> {
    let entry = usize::from(profile.checked_sub(1).ok_or(HidppError::Short)?) * 4;
    let bytes = directory.get(entry..entry + 4).ok_or(HidppError::Short)?;
    if bytes[0] == 0xff && bytes[1] == 0xff {
        return Err(HidppError::Short);
    }
    if bytes[0] != 0 || bytes[1] == 0 || bytes[2] == 0 {
        // High byte set (ROM profile) or profile disabled: not ours to edit.
        return Err(HidppError::Short);
    }
    Ok(bytes[1])
}

/// One button binding, four bytes in the profile sector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Binding {
    /// Mouse button mask (`0x0001` left, `0x0002` right, `0x0004` middle, ...).
    Mouse(u16),
    /// Keyboard key: HID modifier bits plus HID usage id.
    Key {
        /// HID modifier bits (`1` ctrl, `2` shift, `4` alt, `8` gui).
        modifiers: u8,
        /// HID keyboard usage id.
        key: u8,
    },
    /// Consumer-control usage.
    Consumer(u16),
    /// Built-in action such as DPI shift. `tail` is preserved verbatim.
    Special {
        /// Action id.
        id: u8,
        /// The two trailing bytes, kept so an unchanged binding re-encodes identically.
        tail: [u8; 2],
    },
    /// Run the macro stored at `sector`/`offset`.
    Macro {
        /// Macro sector.
        sector: u8,
        /// Byte offset inside that sector.
        offset: u8,
    },
    /// Button does nothing.
    Disabled,
    /// A binding this layer does not understand, preserved verbatim.
    Raw([u8; 4]),
}

impl Binding {
    /// Decode four bytes.
    pub fn parse(bytes: [u8; 4]) -> Self {
        match (bytes[0], bytes[1]) {
            (0x80, 0x01) => Self::Mouse(u16::from_be_bytes([bytes[2], bytes[3]])),
            (0x80, 0x02) => Self::Key {
                modifiers: bytes[2],
                key: bytes[3],
            },
            (0x80, 0x03) => Self::Consumer(u16::from_be_bytes([bytes[2], bytes[3]])),
            (0x90, id) => Self::Special {
                id,
                tail: [bytes[2], bytes[3]],
            },
            (0x00, sector) if bytes[2] == 0 => Self::Macro {
                sector,
                offset: bytes[3],
            },
            (0xff, _) => Self::Disabled,
            _ => Self::Raw(bytes),
        }
    }

    /// Encode to four bytes.
    pub fn encode(self) -> [u8; 4] {
        match self {
            Self::Mouse(mask) => {
                let mask = mask.to_be_bytes();
                [0x80, 0x01, mask[0], mask[1]]
            }
            Self::Key { modifiers, key } => [0x80, 0x02, modifiers, key],
            Self::Consumer(usage) => {
                let usage = usage.to_be_bytes();
                [0x80, 0x03, usage[0], usage[1]]
            }
            Self::Special { id, tail } => [0x90, id, tail[0], tail[1]],
            Self::Macro { sector, offset } => [0x00, sector, 0x00, offset],
            Self::Disabled => [0xff, 0x00, 0x00, 0x00],
            Self::Raw(bytes) => bytes,
        }
    }
}

/// Decode the `count` bindings of a profile sector.
pub fn parse_bindings(sector: &[u8], count: usize) -> Result<Vec<Binding>, HidppError> {
    let end = BUTTONS_OFFSET + count * BINDING_SIZE;
    let bytes = sector.get(BUTTONS_OFFSET..end).ok_or(HidppError::Short)?;
    Ok(bytes
        .as_chunks::<BINDING_SIZE>()
        .0
        .iter()
        .map(|chunk| Binding::parse(*chunk))
        .collect())
}

/// Replace one binding inside a profile sector, leaving every other byte alone.
/// The caller reseals the sector.
pub fn set_binding(
    sector: &mut [u8],
    count: usize,
    button: usize,
    binding: Binding,
) -> Result<(), HidppError> {
    if button >= count {
        return Err(HidppError::Error(0x02));
    }
    let start = BUTTONS_OFFSET + button * BINDING_SIZE;
    let slot = sector
        .get_mut(start..start + BINDING_SIZE)
        .ok_or(HidppError::Short)?;
    slot.copy_from_slice(&binding.encode());
    Ok(())
}

/// One macro instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacroOp {
    /// Wait this many milliseconds.
    Delay(u16),
    /// Press a key.
    KeyDown {
        /// HID modifier bits applied with the key.
        modifiers: u8,
        /// HID keyboard usage id.
        key: u8,
    },
    /// Release a key.
    KeyUp {
        /// HID modifier bits applied with the key.
        modifiers: u8,
        /// HID keyboard usage id.
        key: u8,
    },
    /// Press mouse buttons, as a bit mask (`0x41`, two operand bytes, big
    /// endian, bit 0 = left). UNVERIFIED: the opcode and operand layout come
    /// from the reference header only; the logitech-hidpp module refuses to
    /// emit it until a hardware test confirms them.
    MouseDown(u16),
    /// Release mouse buttons (`0x42`), same operand as [`MacroOp::MouseDown`].
    /// UNVERIFIED.
    MouseUp(u16),
    /// Pause until the button is released (`0x01`, one byte). Verified on a
    /// G502 HERO: a key pressed before it stays down until the button comes up.
    WaitRelease,
    /// Repeat the whole macro while the button is held (`0x02`, one byte).
    /// Verified on a G502 HERO as the last op; the cycle in progress finishes
    /// before the macro stops. Not verified anywhere else in a macro.
    RepeatWhilePressed,
    /// Repeat the whole macro until the button is pressed again (`0x03`, one
    /// byte). Verified on a G502 HERO as the last op: one press starts it and
    /// the next press stops it. Not verified anywhere else in a macro.
    RepeatUntilCancelled,
}

const OP_NOOP: u8 = 0x00;
const OP_WAIT_RELEASE: u8 = 0x01;
const OP_REPEAT_WHILE_PRESSED: u8 = 0x02;
const OP_REPEAT_UNTIL_CANCELLED: u8 = 0x03;
const OP_DELAY: u8 = 0x40;
const OP_MOUSE_DOWN: u8 = 0x41;
const OP_MOUSE_UP: u8 = 0x42;
const OP_KEY_DOWN: u8 = 0x43;
const OP_KEY_UP: u8 = 0x44;
const OP_END: u8 = 0xff;

/// Encode a macro, terminated by the end opcode.
///
/// Fails when the result would not fit in one sector body (the sector's last two
/// bytes are the CRC).
pub fn encode_macro(ops: &[MacroOp], sector_size: usize) -> Result<Vec<u8>, HidppError> {
    let mut out = Vec::with_capacity(ops.len() * 3 + 1);
    for op in ops {
        match *op {
            MacroOp::Delay(ms) => {
                out.push(OP_DELAY);
                out.extend_from_slice(&ms.to_be_bytes());
            }
            MacroOp::KeyDown { modifiers, key } => {
                out.extend_from_slice(&[OP_KEY_DOWN, modifiers, key])
            }
            MacroOp::KeyUp { modifiers, key } => {
                out.extend_from_slice(&[OP_KEY_UP, modifiers, key])
            }
            MacroOp::MouseDown(mask) => {
                out.push(OP_MOUSE_DOWN);
                out.extend_from_slice(&mask.to_be_bytes());
            }
            MacroOp::MouseUp(mask) => {
                out.push(OP_MOUSE_UP);
                out.extend_from_slice(&mask.to_be_bytes());
            }
            MacroOp::WaitRelease => out.push(OP_WAIT_RELEASE),
            MacroOp::RepeatWhilePressed => out.push(OP_REPEAT_WHILE_PRESSED),
            MacroOp::RepeatUntilCancelled => out.push(OP_REPEAT_UNTIL_CANCELLED),
        }
    }
    out.push(OP_END);
    if out.len() > sector_size.saturating_sub(2) {
        return Err(HidppError::Error(0x02));
    }
    Ok(out)
}

/// Decode a macro up to its end opcode. An opcode this layer does not know
/// is an error rather than a guess, since its length is unknown.
pub fn decode_macro(bytes: &[u8]) -> Result<Vec<MacroOp>, HidppError> {
    let mut ops = Vec::new();
    let mut at = 0;
    loop {
        let opcode = *bytes.get(at).ok_or(HidppError::Short)?;
        match opcode {
            OP_END => return Ok(ops),
            OP_NOOP => at += 1,
            OP_WAIT_RELEASE | OP_REPEAT_WHILE_PRESSED | OP_REPEAT_UNTIL_CANCELLED => {
                ops.push(match opcode {
                    OP_WAIT_RELEASE => MacroOp::WaitRelease,
                    OP_REPEAT_WHILE_PRESSED => MacroOp::RepeatWhilePressed,
                    _ => MacroOp::RepeatUntilCancelled,
                });
                at += 1;
            }
            OP_DELAY | OP_KEY_DOWN | OP_KEY_UP | OP_MOUSE_DOWN | OP_MOUSE_UP => {
                let operands = bytes.get(at + 1..at + 3).ok_or(HidppError::Short)?;
                ops.push(match opcode {
                    OP_DELAY => MacroOp::Delay(u16::from_be_bytes([operands[0], operands[1]])),
                    OP_MOUSE_DOWN => {
                        MacroOp::MouseDown(u16::from_be_bytes([operands[0], operands[1]]))
                    }
                    OP_MOUSE_UP => MacroOp::MouseUp(u16::from_be_bytes([operands[0], operands[1]])),
                    OP_KEY_DOWN => MacroOp::KeyDown {
                        modifiers: operands[0],
                        key: operands[1],
                    },
                    _ => MacroOp::KeyUp {
                        modifiers: operands[0],
                        key: operands[1],
                    },
                });
                at += 3;
            }
            _ => return Err(HidppError::Short),
        }
    }
}

/// Build a sealed macro sector: the encoded macro, `0xff` fill, CRC.
pub fn macro_sector(ops: &[MacroOp], sector_size: usize) -> Result<Vec<u8>, HidppError> {
    let encoded = encode_macro(ops, sector_size)?;
    let mut sector = vec![0xffu8; sector_size];
    sector[..encoded.len()].copy_from_slice(&encoded);
    seal_sector(&mut sector);
    Ok(sector)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_the_standard_check_value() {
        // Standard check value for CRC-16/CCITT-FALSE.
        assert_eq!(crc16_ccitt(b"123456789"), 0x29b1);
    }

    #[test]
    fn seal_then_check_round_trips() {
        let mut sector = vec![0xffu8; 256];
        sector[0] = 1;
        assert!(!sector_crc_ok(&sector));
        seal_sector(&mut sector);
        assert!(sector_crc_ok(&sector));
    }

    #[test]
    fn description_is_validated() {
        let good = [1, 2, 1, 5, 5, 11, 16, 1, 0, 10, 1];
        let parsed = parse_description(&good).expect("good");
        assert_eq!(parsed.sector_size, 256);
        assert_eq!(parsed.first_macro_sector(), 6);
        // sector size not a multiple of the chunk
        assert!(parse_description(&[1, 2, 1, 5, 5, 11, 16, 1, 3, 10, 1]).is_err());
        // profiles overrun the sector table
        assert!(parse_description(&[1, 2, 1, 16, 5, 11, 16, 1, 0, 10, 1]).is_err());
        assert!(parse_description(&[1, 2]).is_err());
    }

    #[test]
    fn mouse_button_ops_round_trip() {
        let ops = [
            MacroOp::MouseDown(0x0001),
            MacroOp::Delay(20),
            MacroOp::MouseUp(0x0001),
            MacroOp::MouseDown(0x0010),
            MacroOp::MouseUp(0x0010),
        ];
        let bytes = encode_macro(&ops, 256).expect("fits");
        assert_eq!(
            bytes,
            [
                0x41, 0, 1, 0x40, 0, 20, 0x42, 0, 1, 0x41, 0, 0x10, 0x42, 0, 0x10, 0xff
            ]
        );
        assert_eq!(decode_macro(&bytes).expect("decodes"), ops);
    }

    #[test]
    fn bindings_round_trip() {
        for raw in [
            [0x80, 0x01, 0x00, 0x04],
            [0x80, 0x02, 0x01, 0x06],
            [0x80, 0x03, 0x00, 0xe9],
            [0x90, 0x07, 0xff, 0xff],
            [0x00, 0x06, 0x00, 0x00],
            [0xff, 0x00, 0x00, 0x00],
            [0x12, 0x34, 0x56, 0x78],
        ] {
            assert_eq!(Binding::parse(raw).encode(), raw);
        }
        assert_eq!(Binding::parse([0x80, 0x01, 0x00, 0x08]), Binding::Mouse(8));
    }

    #[test]
    fn set_binding_touches_only_that_slot() {
        let mut sector = vec![0xabu8; 256];
        set_binding(
            &mut sector,
            11,
            3,
            Binding::Macro {
                sector: 6,
                offset: 0,
            },
        )
        .unwrap();
        let start = BUTTONS_OFFSET + 3 * BINDING_SIZE;
        assert_eq!(&sector[start..start + 4], &[0x00, 0x06, 0x00, 0x00]);
        assert!(sector[..start].iter().all(|byte| *byte == 0xab));
        assert!(sector[start + 4..].iter().all(|byte| *byte == 0xab));
        assert!(set_binding(&mut sector, 11, 11, Binding::Disabled).is_err());
    }

    #[test]
    fn macro_encoding_round_trips_and_terminates() {
        let ops = [
            MacroOp::KeyDown {
                modifiers: 0,
                key: 0x04,
            },
            MacroOp::Delay(0x0102),
            MacroOp::KeyUp {
                modifiers: 0,
                key: 0x04,
            },
        ];
        let encoded = encode_macro(&ops, 256).unwrap();
        assert_eq!(
            encoded,
            [0x43, 0, 4, 0x40, 1, 2, 0x44, 0, 4, 0xff],
            "delay is big-endian, END terminates"
        );
        assert_eq!(decode_macro(&encoded).unwrap(), ops);
    }

    #[test]
    fn control_opcodes_are_single_bytes_before_the_end_opcode() {
        // Layouts that were run on a G502 HERO (see CLEANROOM.md).
        let hold = [
            MacroOp::KeyDown {
                modifiers: 0,
                key: 0x69,
            },
            MacroOp::WaitRelease,
            MacroOp::KeyUp {
                modifiers: 0,
                key: 0x69,
            },
        ];
        let encoded = encode_macro(&hold, 256).unwrap();
        assert_eq!(encoded, [0x43, 0, 0x69, 0x01, 0x44, 0, 0x69, 0xff]);
        assert_eq!(decode_macro(&encoded).unwrap(), hold);

        for (op, byte) in [
            (MacroOp::RepeatWhilePressed, 0x02),
            (MacroOp::RepeatUntilCancelled, 0x03),
        ] {
            let ops = [
                MacroOp::KeyDown {
                    modifiers: 0,
                    key: 0x68,
                },
                MacroOp::Delay(20),
                MacroOp::KeyUp {
                    modifiers: 0,
                    key: 0x68,
                },
                MacroOp::Delay(100),
                op,
            ];
            let encoded = encode_macro(&ops, 256).unwrap();
            assert_eq!(
                encoded,
                [
                    0x43, 0, 0x68, 0x40, 0, 20, 0x44, 0, 0x68, 0x40, 0, 100, byte, 0xff
                ]
            );
            assert_eq!(decode_macro(&encoded).unwrap(), ops);
        }
    }

    #[test]
    fn macro_too_long_for_one_sector_is_rejected() {
        let ops = vec![MacroOp::Delay(1); 100];
        assert!(encode_macro(&ops, 256).is_err());
        assert!(encode_macro(&ops[..80], 256).is_ok());
    }

    #[test]
    fn unknown_opcode_and_missing_end_are_errors() {
        assert!(decode_macro(&[0x61, 0, 0, 0xff]).is_err());
        assert!(decode_macro(&[0x40, 0, 5]).is_err());
    }

    #[test]
    fn macro_sector_is_sealed_and_padded() {
        let sector = macro_sector(&[MacroOp::Delay(5)], 256).unwrap();
        assert_eq!(sector.len(), 256);
        assert!(sector_crc_ok(&sector));
        assert_eq!(&sector[..5], &[0x40, 0, 5, 0xff, 0xff]);
    }

    #[test]
    fn profile_sector_reads_the_directory() {
        let mut directory = vec![0xffu8; 256];
        directory[..8].copy_from_slice(&[0, 1, 1, 0, 0, 2, 0, 0]);
        assert_eq!(profile_sector(&directory, 1), Ok(1));
        assert!(profile_sector(&directory, 2).is_err(), "disabled profile");
        assert!(profile_sector(&directory, 0).is_err());
        assert!(profile_sector(&directory, 9).is_err(), "empty entry");
    }
}
