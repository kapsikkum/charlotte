//! Wire codecs for vendor HID protocols.
//!
//! Two independent framings live here, both pure byte manipulation:
//!
//! - [`razer`]: the 90-byte Razer packet carried in a 91-byte HID feature
//!   report, as used by the Blade laptop EC. See `docs/FINDINGS.md` §1.1.
//! - [`hidpp`]: the short (`0x10`) and long (`0x11`) Logitech HID++ report
//!   frame.
//!
//! The crate does no I/O, has no dependencies, and forbids unsafe code. Callers
//! own the transport: they build a request, write the bytes to a device, and
//! parse whatever comes back. Nothing here panics on short or malformed input;
//! every parse path returns a typed [`CodecError`].

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use core::fmt;

pub mod hidpp;
pub mod razer;

use razer::Status;

/// Anything that can go wrong while encoding or decoding a HID frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecError {
    /// The buffer is shorter than the framing requires.
    BufferTooShort {
        /// Smallest buffer this frame type accepts.
        needed: usize,
        /// Length that was actually supplied.
        got: usize,
    },
    /// The HID report ID byte was not the expected value.
    ReportIdMismatch {
        /// Report ID the codec expects.
        expected: u8,
        /// Report ID found in the buffer.
        got: u8,
    },
    /// The Razer transaction ID was not the fixed `0x1f`.
    TransactionIdMismatch {
        /// Transaction ID the codec expects.
        expected: u8,
        /// Transaction ID found in the packet.
        got: u8,
    },
    /// The Razer `data_size` field claimed more arguments than the packet holds.
    DataSizeOutOfRange {
        /// Value of the `data_size` byte.
        size: u8,
        /// Capacity of the argument field.
        max: usize,
    },
    /// An argument list did not fit the message being built.
    ArgsTooLong {
        /// Supplied argument length.
        len: usize,
        /// Maximum the frame can carry.
        max: usize,
    },
    /// The Razer XOR checksum did not match the packet.
    CrcMismatch {
        /// Checksum computed over the received bytes.
        expected: u8,
        /// Checksum carried in the packet.
        got: u8,
    },
    /// A packet carried a status byte that this operation cannot accept.
    UnexpectedStatus {
        /// Status the operation expects.
        expected: Status,
        /// Status found in the packet.
        got: Status,
    },
    /// A HID++ buffer started with a report ID other than `0x10` or `0x11`.
    UnsupportedReportId {
        /// The report ID found in the buffer.
        id: u8,
    },
    /// A HID++ function or software ID did not fit in four bits.
    NibbleOutOfRange {
        /// The offending value.
        value: u8,
    },
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BufferTooShort { needed, got } => {
                write!(f, "buffer too short: need {needed} bytes, got {got}")
            }
            Self::ReportIdMismatch { expected, got } => {
                write!(
                    f,
                    "unexpected report ID {got:#04x}, expected {expected:#04x}"
                )
            }
            Self::TransactionIdMismatch { expected, got } => write!(
                f,
                "unexpected transaction ID {got:#04x}, expected {expected:#04x}"
            ),
            Self::DataSizeOutOfRange { size, max } => {
                write!(f, "data size {size} exceeds the {max}-byte argument field")
            }
            Self::ArgsTooLong { len, max } => {
                write!(f, "argument list is {len} bytes, the maximum is {max}")
            }
            Self::CrcMismatch { expected, got } => {
                write!(
                    f,
                    "CRC mismatch: computed {expected:#04x}, packet has {got:#04x}"
                )
            }
            Self::UnexpectedStatus { expected, got } => {
                write!(f, "unexpected status {got}, expected {expected}")
            }
            Self::UnsupportedReportId { id } => {
                write!(f, "unsupported HID++ report ID {id:#04x}")
            }
            Self::NibbleOutOfRange { value } => {
                write!(f, "{value:#04x} does not fit in a four-bit field")
            }
        }
    }
}

impl std::error::Error for CodecError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_render_a_message() {
        let cases = [
            CodecError::BufferTooShort { needed: 7, got: 3 },
            CodecError::ReportIdMismatch {
                expected: 0x00,
                got: 0x01,
            },
            CodecError::TransactionIdMismatch {
                expected: 0x1f,
                got: 0x00,
            },
            CodecError::DataSizeOutOfRange { size: 81, max: 80 },
            CodecError::ArgsTooLong { len: 81, max: 80 },
            CodecError::CrcMismatch {
                expected: 0xab,
                got: 0x00,
            },
            CodecError::UnexpectedStatus {
                expected: Status::New,
                got: Status::Successful,
            },
            CodecError::UnsupportedReportId { id: 0x12 },
            CodecError::NibbleOutOfRange { value: 0x20 },
        ];
        for error in cases {
            let rendered = error.to_string();
            assert!(!rendered.is_empty(), "no message for {error:?}");
        }
    }
}
