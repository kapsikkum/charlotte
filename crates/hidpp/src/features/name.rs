//! `0x0005` DEVICE_NAME.
//!
//! Function 0 returns the name length in bytes; function 1 returns a fragment
//! starting at the offset passed as its first parameter. There is no echo of
//! the offset in the reply.

use crate::device::Device;
use crate::{HidppError, HidppTransport};

/// Feature id.
pub const FEATURE_ID: u16 = 0x0005;

/// Longest name this wrapper accepts.
const MAX_NAME: usize = 128;

/// Read the device's own name.
pub fn read<T: HidppTransport>(device: &mut Device<T>) -> Result<String, HidppError> {
    let length_reply = device.call(FEATURE_ID, 0x00, &[])?;
    let length = length_reply.first().copied().ok_or(HidppError::Short)? as usize;
    if length == 0 {
        return Err(HidppError::Unsupported);
    }
    let length = length.min(MAX_NAME);

    let mut bytes = Vec::with_capacity(length);
    while bytes.len() < length {
        let offset = bytes.len() as u8;
        let fragment = device.call(FEATURE_ID, 0x01, &[offset])?;
        if fragment.is_empty() {
            break;
        }
        let remaining = length - bytes.len();
        bytes.extend_from_slice(&fragment[..fragment.len().min(remaining)]);
    }

    if bytes.is_empty() {
        return Err(HidppError::Short);
    }
    let name = String::from_utf8_lossy(&bytes)
        .trim_end_matches('\0')
        .trim()
        .to_owned();
    if name.is_empty() {
        return Err(HidppError::Short);
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragment_bytes_form_the_name() {
        // The join logic is exercised through a real Device in the integration
        // tests; this checks the trailing-NUL rule in isolation.
        let bytes = b"G502 X\0\0";
        let name = String::from_utf8_lossy(bytes)
            .trim_end_matches('\0')
            .trim()
            .to_owned();
        assert_eq!(name, "G502 X");
    }
}
