//! Errors raised by the HID++ device layer.

use std::fmt;

use charlotte_hid::HidError;

/// Anything that can go wrong while talking to a HID++ device.
///
/// This is deliberately coarser than [`charlotte_codecs::hidpp::HidppError`]:
/// callers care whether they should retry, give up, or ask for permission, not
/// which of the nine protocol error codes arrived. The raw byte is preserved in
/// [`HidppError::Error`] for logging and for callers that do need it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HidppError {
    /// The device did not answer before the timeout.
    NoReply,
    /// The operating system refused access to the hidraw node.
    PermissionDenied,
    /// A lower-level I/O or transport failure, with a human-readable reason.
    Io(String),
    /// A reply was shorter than the feature's layout requires, or could not be
    /// decoded.
    Short,
    /// The device answered with a HID++ error reply carrying this code byte.
    Error(u8),
    /// The feature or function is not supported by this device.
    Unsupported,
    /// A write was accepted but reading it back did not return what was written.
    Verify(String),
}

impl fmt::Display for HidppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoReply => f.write_str("device did not answer"),
            Self::PermissionDenied => f.write_str("permission denied opening HID++ device"),
            Self::Io(message) => write!(f, "HID++ I/O error: {message}"),
            Self::Short => f.write_str("HID++ reply was too short or malformed"),
            Self::Error(code) => write!(f, "HID++ error reply {code:#04x}"),
            Self::Unsupported => f.write_str("feature or function not supported"),
            Self::Verify(message) => write!(f, "write verification failed: {message}"),
        }
    }
}

impl std::error::Error for HidppError {}

impl From<HidError> for HidppError {
    fn from(error: HidError) -> Self {
        match error {
            HidError::PermissionDenied => Self::PermissionDenied,
            HidError::NotFound => Self::Io("device not found".to_owned()),
            HidError::Busy => Self::Io("device busy".to_owned()),
            HidError::NoApi => Self::Io("HID API unavailable".to_owned()),
            HidError::Usage(message) => Self::Io(message),
            HidError::Io(error) => Self::Io(error.to_string()),
        }
    }
}

impl HidppError {
    /// Map a protocol error byte to the coarse variants this crate exposes.
    ///
    /// `0x09` means the feature exists but refuses the request, so it is
    /// [`HidppError::Unsupported`]; every other code stays inspectable as
    /// [`HidppError::Error`].
    pub const fn from_protocol_byte(byte: u8) -> Self {
        if byte == 0x09 {
            Self::Unsupported
        } else {
            Self::Error(byte)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_error_bytes_are_preserved() {
        assert_eq!(
            HidppError::from_protocol_byte(0x03),
            HidppError::Error(0x03)
        );
        assert_eq!(
            HidppError::from_protocol_byte(0x09),
            HidppError::Unsupported
        );
        assert!(HidppError::Error(0x03).to_string().contains("0x03"));
    }

    #[test]
    fn hid_errors_map_to_coarse_variants() {
        assert_eq!(
            HidppError::from(HidError::PermissionDenied),
            HidppError::PermissionDenied
        );
        assert_eq!(
            HidppError::from(HidError::Busy),
            HidppError::Io("device busy".to_owned())
        );
    }
}
