//! Logitech HID++ report framing.
//!
//! Three report sizes exist: short report `0x10` is 7 bytes, long report
//! `0x11` is 20 bytes, and very-long report `0x12` is 64 bytes. All carry, in
//! order, the report ID, the device index, the feature index, one
//! "function/software ID" byte, and the parameters.
//!
//! The framing follows Logitech HID++ 2.0 (the public specification): in that
//! byte the function ID occupies the high nibble and the software ID the low
//! nibble, so parameters start at byte 4. This was cross-checked against public
//! implementations, primarily libratbag (`hidpp-generic.h`, `hidpp20.h`) and
//! Solaar; nothing here is copied from them.
//!
//! HID++ 1.0 uses the same report sizes and device index but puts a full-byte
//! sub-ID at byte 2 and an address at byte 3. Those are device semantics, not
//! framing, and are out of scope for this module: a 1.0 sub-ID that happens to
//! exceed `0x0f` cannot be expressed as a [`Report`] and must be sent through a
//! lower-level path.
//!
//! No I/O happens here, and no parse path panics: short or malformed buffers
//! return a [`CodecError`].

use core::fmt;

use crate::CodecError;

/// Report ID of a short (7-byte) HID++ report.
pub const SHORT_REPORT_ID: u8 = 0x10;

/// Report ID of a long (20-byte) HID++ report.
pub const LONG_REPORT_ID: u8 = 0x11;

/// Report ID of a very-long (64-byte) HID++ report.
pub const VERY_LONG_REPORT_ID: u8 = 0x12;

/// Length of a short report, report ID included.
pub const SHORT_REPORT_LEN: usize = 7;

/// Length of a long report, report ID included.
pub const LONG_REPORT_LEN: usize = 20;

/// Length of a very-long report, report ID included.
pub const VERY_LONG_REPORT_LEN: usize = 64;

/// Parameters a short report can carry (bytes 4..7).
pub const SHORT_MAX_PARAMS: usize = SHORT_REPORT_LEN - 4;

/// Parameters a long report can carry (bytes 4..20).
pub const LONG_MAX_PARAMS: usize = LONG_REPORT_LEN - 4;

/// Parameters a very-long report can carry (bytes 4..64).
pub const VERY_LONG_MAX_PARAMS: usize = VERY_LONG_REPORT_LEN - 4;

/// Largest parameter list this module can frame.
pub const MAX_PARAMS: usize = VERY_LONG_MAX_PARAMS;

/// Device index of a Unifying or Lightspeed receiver itself.
pub const DEVICE_INDEX_RECEIVER: u8 = 0xff;

/// Feature index stamped on a HID++ 2.0 error reply.
pub const FEATURE_INDEX_ERROR: u8 = 0xff;

/// Pack a function ID (high nibble) and a software ID (low nibble) into byte 3.
///
/// Values above `0x0f` are masked; [`Report::new`] rejects them instead.
pub const fn pack_id(function_id: u8, software_id: u8) -> u8 {
    ((function_id & 0x0f) << 4) | (software_id & 0x0f)
}

/// Split byte 3 into `(function_id, software_id)`.
pub const fn unpack_id(byte: u8) -> (u8, u8) {
    (byte >> 4, byte & 0x0f)
}

/// A HID++ reply error code.
///
/// Values `0x01..=0x09` are the documented HID++ 2.0 table (spec §"Error
/// codes", mirrored by libratbag's `HIDPP20_ERR_*` and Solaar's `ErrorCode`).
/// `0x0a` is HID++ 1.0's `REQUEST_UNAVAILABLE`; it is kept because this crate
/// frames both versions, and 1.0's `0x0b`/`0x0c` fall through to
/// [`HidppError::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HidppError {
    /// `0x01`: the request was not understood.
    Undefined,
    /// `0x02`: an argument was rejected.
    InvalidArgument,
    /// `0x03`: an argument was outside the accepted range.
    OutOfRange,
    /// `0x04`: the device reported a hardware fault.
    HardwareError,
    /// `0x05`: an internal Logitech firmware error.
    LogitechInternal,
    /// `0x06`: the feature index is stale or wrong.
    InvalidFeatureIndex,
    /// `0x07`: the feature does not implement that function id.
    InvalidFunction,
    /// `0x08`: the device cannot answer now; retry later.
    Busy,
    /// `0x09`: the feature exists but does not support the request.
    Unsupported,
    /// `0x0a`: HID++ 1.0 request unavailable.
    RequestUnavailable,
    /// A code outside the tables above.
    Unknown(u8),
}

impl HidppError {
    /// Classify an error code byte.
    pub const fn from_byte(byte: u8) -> Self {
        match byte {
            0x01 => Self::Undefined,
            0x02 => Self::InvalidArgument,
            0x03 => Self::OutOfRange,
            0x04 => Self::HardwareError,
            0x05 => Self::LogitechInternal,
            0x06 => Self::InvalidFeatureIndex,
            0x07 => Self::InvalidFunction,
            0x08 => Self::Busy,
            0x09 => Self::Unsupported,
            0x0a => Self::RequestUnavailable,
            other => Self::Unknown(other),
        }
    }

    /// The byte this error is carried as.
    pub const fn as_byte(self) -> u8 {
        match self {
            Self::Undefined => 0x01,
            Self::InvalidArgument => 0x02,
            Self::OutOfRange => 0x03,
            Self::HardwareError => 0x04,
            Self::LogitechInternal => 0x05,
            Self::InvalidFeatureIndex => 0x06,
            Self::InvalidFunction => 0x07,
            Self::Busy => 0x08,
            Self::Unsupported => 0x09,
            Self::RequestUnavailable => 0x0a,
            Self::Unknown(byte) => byte,
        }
    }
}

impl fmt::Display for HidppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undefined => f.write_str("HID++ error 0x01: request not understood"),
            Self::InvalidArgument => f.write_str("HID++ error 0x02: invalid argument"),
            Self::OutOfRange => f.write_str("HID++ error 0x03: out of range"),
            Self::HardwareError => f.write_str("HID++ error 0x04: hardware error"),
            Self::LogitechInternal => f.write_str("HID++ error 0x05: internal firmware error"),
            Self::InvalidFeatureIndex => f.write_str("HID++ error 0x06: invalid feature index"),
            Self::InvalidFunction => f.write_str("HID++ error 0x07: invalid function id"),
            Self::Busy => f.write_str("HID++ error 0x08: device busy"),
            Self::Unsupported => f.write_str("HID++ error 0x09: unsupported"),
            Self::RequestUnavailable => f.write_str("HID++ error 0x0a: request unavailable"),
            Self::Unknown(byte) => write!(f, "HID++ error {byte:#04x}: unknown"),
        }
    }
}

impl std::error::Error for HidppError {}

/// One HID++ request or reply frame.
///
/// The report size is chosen by the parameter count: up to
/// [`SHORT_MAX_PARAMS`] parameters travel in a short report, more in a long
/// one, and more than [`LONG_MAX_PARAMS`] in a very-long report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    device_index: u8,
    feature_index: u8,
    function_id: u8,
    software_id: u8,
    params: Vec<u8>,
}

impl Report {
    /// Build a frame, rejecting parameters that do not fit, or nibble fields
    /// that are wider than four bits.
    ///
    /// The parameter field is part of the fixed report size, and the protocol
    /// carries no separate length, so the list is zero-padded to the field: 3
    /// bytes for a short report, 16 for a long one, 60 for a very-long one.
    /// [`Report::parse`] returns that full field for the same reason, which
    /// keeps encode/decode round-trips exact.
    pub fn new(
        device_index: u8,
        feature_index: u8,
        function_id: u8,
        software_id: u8,
        params: impl AsRef<[u8]>,
    ) -> Result<Self, CodecError> {
        if function_id > 0x0f {
            return Err(CodecError::NibbleOutOfRange { value: function_id });
        }
        if software_id > 0x0f {
            return Err(CodecError::NibbleOutOfRange { value: software_id });
        }
        let params = params.as_ref();
        if params.len() > MAX_PARAMS {
            return Err(CodecError::ArgsTooLong {
                len: params.len(),
                max: MAX_PARAMS,
            });
        }
        let field = if params.len() <= SHORT_MAX_PARAMS {
            SHORT_MAX_PARAMS
        } else if params.len() <= LONG_MAX_PARAMS {
            LONG_MAX_PARAMS
        } else {
            VERY_LONG_MAX_PARAMS
        };
        let mut padded = vec![0u8; field];
        padded[..params.len()].copy_from_slice(params);
        Ok(Self {
            device_index,
            feature_index,
            function_id,
            software_id,
            params: padded,
        })
    }

    /// The device index (byte 1), `0xff` on a receiver.
    pub const fn device_index(&self) -> u8 {
        self.device_index
    }

    /// The feature index (byte 2). On an error reply this is
    /// [`FEATURE_INDEX_ERROR`].
    pub const fn feature_index(&self) -> u8 {
        self.feature_index
    }

    /// The function ID (high nibble of byte 3).
    pub const fn function_id(&self) -> u8 {
        self.function_id
    }

    /// The software ID (low nibble of byte 3).
    pub const fn software_id(&self) -> u8 {
        self.software_id
    }

    /// Byte 3 as it goes on the wire.
    pub const fn id_byte(&self) -> u8 {
        pack_id(self.function_id, self.software_id)
    }

    /// The parameter field, starting at byte 4.
    ///
    /// Always 3 bytes for a short report or 16 for a long one; bytes the caller
    /// did not supply are zero padding.
    pub fn params(&self) -> &[u8] {
        &self.params
    }

    /// One parameter byte, or `None` if the index is past the field.
    pub fn param(&self, index: usize) -> Option<u8> {
        self.params.get(index).copied()
    }

    /// Whether this frame uses a short report.
    pub fn is_short(&self) -> bool {
        self.params.len() == SHORT_MAX_PARAMS
    }

    /// Whether this frame uses a very-long report.
    pub fn is_very_long(&self) -> bool {
        self.params.len() == VERY_LONG_MAX_PARAMS
    }

    /// Whether this frame is a HID++ 2.0 error reply (feature index `0xff`).
    pub fn is_error_reply(&self) -> bool {
        self.feature_index == FEATURE_INDEX_ERROR
    }

    /// Encode the frame, choosing the report ID from the parameter field
    /// size. The output is always 7, 20 or 64 bytes.
    pub fn encode(&self) -> Vec<u8> {
        let report_id = if self.is_short() {
            SHORT_REPORT_ID
        } else if self.is_very_long() {
            VERY_LONG_REPORT_ID
        } else {
            LONG_REPORT_ID
        };
        let mut bytes = Vec::with_capacity(4 + self.params.len());
        bytes.push(report_id);
        bytes.push(self.device_index);
        bytes.push(self.feature_index);
        bytes.push(self.id_byte());
        bytes.extend_from_slice(&self.params);
        bytes
    }

    /// Decode a frame.
    ///
    /// The report ID selects the expected length; a shorter buffer is rejected.
    /// Bytes past the report length are ignored, so a fixed-size buffer that
    /// also carries padding still parses.
    pub fn parse(bytes: &[u8]) -> Result<Self, CodecError> {
        let report_id = *bytes.first().ok_or(CodecError::BufferTooShort {
            needed: SHORT_REPORT_LEN,
            got: 0,
        })?;
        let expected = match report_id {
            SHORT_REPORT_ID => SHORT_REPORT_LEN,
            LONG_REPORT_ID => LONG_REPORT_LEN,
            VERY_LONG_REPORT_ID => VERY_LONG_REPORT_LEN,
            id => return Err(CodecError::UnsupportedReportId { id }),
        };
        if bytes.len() < expected {
            return Err(CodecError::BufferTooShort {
                needed: expected,
                got: bytes.len(),
            });
        }
        let (function_id, software_id) = unpack_id(bytes[3]);
        Ok(Self {
            device_index: bytes[1],
            feature_index: bytes[2],
            function_id,
            software_id,
            params: bytes[4..expected].to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_report_round_trips() {
        let report = Report::new(0x01, 0x05, 0x1, 0x4, [0xaa, 0xbb, 0xcc]).unwrap();
        assert!(report.is_short());
        let bytes = report.encode();
        assert_eq!(bytes, [0x10, 0x01, 0x05, 0x14, 0xaa, 0xbb, 0xcc]);
        assert_eq!(bytes.len(), SHORT_REPORT_LEN);
        assert_eq!(report.id_byte(), 0x14);
        assert_eq!(Report::parse(&bytes).unwrap(), report);
    }

    #[test]
    fn long_report_round_trips() {
        let mut params = [0u8; LONG_MAX_PARAMS];
        for (index, byte) in params.iter_mut().enumerate() {
            *byte = index as u8;
        }
        let report = Report::new(0x02, 0x0b, 0x0, 0x5, params).unwrap();
        assert!(!report.is_short());
        let bytes = report.encode();
        assert_eq!(bytes.len(), LONG_REPORT_LEN);
        assert_eq!(&bytes[..4], &[0x11, 0x02, 0x0b, 0x05]);
        assert_eq!(&bytes[4..], &params);
        assert_eq!(Report::parse(&bytes).unwrap(), report);
        assert_eq!(Report::parse(&bytes).unwrap().param(15), Some(15));
        assert_eq!(Report::parse(&bytes).unwrap().param(16), None);
    }

    #[test]
    fn params_begin_after_the_id_byte() {
        let report = Report::new(0x03, 0x07, 0x9, 0x2, [0x11, 0x22, 0x33, 0x44]).unwrap();
        let bytes = report.encode();
        assert_eq!(bytes.len(), LONG_REPORT_LEN);
        assert_eq!(bytes[3], 0x92, "function 9 high, software 2 low");
        assert_eq!(&bytes[4..8], &[0x11, 0x22, 0x33, 0x44]);
        let parsed = Report::parse(&bytes).unwrap();
        assert_eq!(parsed.feature_index(), 0x07);
        assert_eq!(parsed.function_id(), 0x9);
        assert_eq!(parsed.software_id(), 0x2);
        assert_eq!(&parsed.params()[..4], &[0x11, 0x22, 0x33, 0x44]);
    }

    #[test]
    fn max_params_are_accepted_and_one_more_is_not() {
        assert!(Report::new(0, 0, 0, 0, [0u8; VERY_LONG_MAX_PARAMS]).is_ok());
        assert_eq!(
            Report::new(0, 0, 0, 0, [0u8; VERY_LONG_MAX_PARAMS + 1]).unwrap_err(),
            CodecError::ArgsTooLong {
                len: VERY_LONG_MAX_PARAMS + 1,
                max: VERY_LONG_MAX_PARAMS,
            }
        );
    }

    #[test]
    fn very_long_report_round_trips() {
        let mut params = [0u8; VERY_LONG_MAX_PARAMS];
        for (index, byte) in params.iter_mut().enumerate() {
            *byte = (index * 7) as u8;
        }
        // 17 parameters are the smallest list that needs a very-long report.
        let report = Report::new(0xff, 0x0c, 0x3, 0x5, &params[..17]).unwrap();
        assert!(report.is_very_long());
        let bytes = report.encode();
        assert_eq!(bytes.len(), VERY_LONG_REPORT_LEN);
        assert_eq!(&bytes[..4], &[0x12, 0xff, 0x0c, 0x35]);
        assert_eq!(&bytes[4..4 + 17], &params[..17]);
        assert!(bytes[4 + 17..].iter().all(|byte| *byte == 0));
        assert_eq!(Report::parse(&bytes).unwrap(), report);
        assert_eq!(Report::parse(&bytes).unwrap().params().len(), 60);
        assert_eq!(Report::parse(&bytes).unwrap().param(59), Some(0));
        assert_eq!(Report::parse(&bytes).unwrap().param(60), None);
    }

    #[test]
    fn short_very_long_buffer_is_rejected() {
        let bytes = [0x12u8, 0xff, 0x0c, 0x35, 0x00];
        assert_eq!(
            Report::parse(&bytes).unwrap_err(),
            CodecError::BufferTooShort {
                needed: VERY_LONG_REPORT_LEN,
                got: bytes.len(),
            }
        );
    }

    #[test]
    fn short_buffer_is_rejected() {
        assert_eq!(
            Report::parse(&[]).unwrap_err(),
            CodecError::BufferTooShort {
                needed: SHORT_REPORT_LEN,
                got: 0,
            }
        );
        assert_eq!(
            Report::parse(&[0x10, 0x01, 0x05, 0x14, 0xaa, 0xbb]).unwrap_err(),
            CodecError::BufferTooShort {
                needed: SHORT_REPORT_LEN,
                got: SHORT_REPORT_LEN - 1,
            }
        );
        let long = [0x11u8; LONG_REPORT_LEN - 1];
        assert_eq!(
            Report::parse(&long).unwrap_err(),
            CodecError::BufferTooShort {
                needed: LONG_REPORT_LEN,
                got: LONG_REPORT_LEN - 1,
            }
        );
    }

    #[test]
    fn wrong_report_id_is_rejected() {
        assert_eq!(
            Report::parse(&[0x13, 0x01, 0x05, 0x14, 0, 0, 0]).unwrap_err(),
            CodecError::UnsupportedReportId { id: 0x13 }
        );
        assert_eq!(
            Report::parse(&[0x00]).unwrap_err(),
            CodecError::UnsupportedReportId { id: 0x00 }
        );
    }

    #[test]
    fn receiver_device_index_is_allowed() {
        let report = Report::new(DEVICE_INDEX_RECEIVER, 0x00, 0x0, 0x1, [0x00, 0x01]).unwrap();
        assert_eq!(report.device_index(), 0xff);
        let bytes = report.encode();
        assert_eq!(bytes.len(), SHORT_REPORT_LEN);
        assert_eq!(bytes[1], 0xff);
        assert_eq!(&bytes[4..], &[0x00, 0x01, 0x00]);
        assert_eq!(Report::parse(&bytes).unwrap(), report);
    }

    #[test]
    fn nibble_pack_and_unpack() {
        assert_eq!(pack_id(0x00, 0x00), 0x00);
        assert_eq!(pack_id(0x0f, 0x0f), 0xff);
        assert_eq!(pack_id(0x2, 0x5), 0x25);
        assert_eq!(unpack_id(0x25), (0x2, 0x5));
        assert_eq!(unpack_id(0xff), (0x0f, 0x0f));
        for byte in 0..=0xffu8 {
            let (function_id, software_id) = unpack_id(byte);
            assert_eq!(pack_id(function_id, software_id), byte);
        }
    }

    #[test]
    fn nibble_fields_wider_than_four_bits_are_rejected() {
        assert_eq!(
            Report::new(0, 0, 0x10, 0x0, []).unwrap_err(),
            CodecError::NibbleOutOfRange { value: 0x10 }
        );
        assert_eq!(
            Report::new(0, 0, 0x0, 0xf0, []).unwrap_err(),
            CodecError::NibbleOutOfRange { value: 0xf0 }
        );
    }

    #[test]
    fn error_code_mapping_covers_the_documented_table() {
        let documented = [
            (0x01, HidppError::Undefined),
            (0x02, HidppError::InvalidArgument),
            (0x03, HidppError::OutOfRange),
            (0x04, HidppError::HardwareError),
            (0x05, HidppError::LogitechInternal),
            (0x06, HidppError::InvalidFeatureIndex),
            (0x07, HidppError::InvalidFunction),
            (0x08, HidppError::Busy),
            (0x09, HidppError::Unsupported),
            (0x0a, HidppError::RequestUnavailable),
        ];
        for (byte, error) in documented {
            assert_eq!(HidppError::from_byte(byte), error);
            assert_eq!(error.as_byte(), byte);
            let rendered = error.to_string();
            assert!(rendered.contains(&format!("{byte:#04x}")), "{rendered}");
        }
        assert_eq!(HidppError::from_byte(0x00), HidppError::Unknown(0x00));
        assert_eq!(HidppError::from_byte(0x0c), HidppError::Unknown(0x0c));
        assert_eq!(HidppError::from_byte(0xff).as_byte(), 0xff);
    }

    #[test]
    fn error_replies_are_flagged() {
        let reply = Report::new(0x01, FEATURE_INDEX_ERROR, 0x0, 0x0, [0x05, 0x24, 0x06]).unwrap();
        assert!(reply.is_error_reply());
        assert_eq!(
            HidppError::from_byte(reply.param(2).unwrap()),
            HidppError::InvalidFeatureIndex
        );

        let request = Report::new(0x01, 0x05, 0x1, 0x0, []).unwrap();
        assert!(!request.is_error_reply());
    }

    #[test]
    fn trailing_padding_is_ignored() {
        let report = Report::new(0x01, 0x05, 0x1, 0x4, [0xaa, 0xbb, 0xcc]).unwrap();
        let mut bytes = report.encode();
        bytes.extend_from_slice(&[0u8; 13]);
        assert_eq!(Report::parse(&bytes).unwrap(), report);
    }

    #[test]
    fn arbitrary_input_never_panics() {
        for len in 0..=LONG_REPORT_LEN + 4 {
            let mut buffer = vec![0u8; len];
            for seed in 0..8u8 {
                for (index, byte) in buffer.iter_mut().enumerate() {
                    *byte = seed.wrapping_mul(53).wrapping_add(index as u8);
                }
                let _ = Report::parse(&buffer);
            }
        }
    }
}
