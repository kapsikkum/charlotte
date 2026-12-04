//! Razer HID feature-report framing.
//!
//! A Razer command travels as a 91-byte HID feature report: report ID `0x00`
//! followed by one 90-byte packet. The transport is the one Synapse's native
//! `CProtocol25` uses for the Blade laptop EC, decoded in `docs/FINDINGS.md`
//! §1.1: fixed transaction ID `0x1f`, an XOR checksum over packet bytes
//! `2..=87` (86 bytes), and a response that is validated before use.
//!
//! Packet layout, byte for byte:
//!
//! | Offset | Size | Field              |
//! |--------|------|--------------------|
//! | 0      | 1    | status             |
//! | 1      | 1    | transaction ID     |
//! | 2      | 2    | remaining packets, big-endian |
//! | 4      | 1    | protocol type      |
//! | 5      | 1    | data size          |
//! | 6      | 1    | command class      |
//! | 7      | 1    | command id         |
//! | 8      | 80   | arguments          |
//! | 88     | 1    | CRC                |
//! | 89     | 1    | reserved           |
//!
//! This module performs no I/O. A caller writes [`Request::encode_report`] with
//! `HidD_SetFeature`, reads 91 bytes back with `HidD_GetFeature`, and passes
//! them to [`Response::parse`].
//!
//! The checksum range is exactly the one `docs/FINDINGS.md` §1.1 states and the
//! one OpenRazer's `razer_calculate_crc` and librazer compute; do not narrow it.

use core::fmt;
use core::ops::Range;

use crate::CodecError;

/// HID report ID of a Razer feature report.
pub const REPORT_ID: u8 = 0x00;

/// Size of the HID feature report, report ID included.
pub const HID_REPORT_LEN: usize = 91;

/// Size of the packet that follows the report ID.
pub const PACKET_LEN: usize = 90;

/// Capacity of the argument field.
pub const MAX_ARGS: usize = 80;

/// Transaction ID stamped on every outgoing packet.
///
/// Razer firmware routes replies by this field, and the reference drivers use
/// one fixed value per device family (`0x1f` here, `0xff` in OpenRazer).
pub const TRANSACTION_ID: u8 = 0x1f;

/// Protocol type field. Single-packet messages use `0x00`.
pub const PROTOCOL_TYPE: u8 = 0x00;

/// `remaining_packets` for a message that fits in one packet.
pub const REMAINING_PACKETS: u16 = 0x0000;

/// Packet offsets, kept private so the layout has one home.
const PACKET_STATUS: usize = 0;
const PACKET_TRANSACTION_ID: usize = 1;
const PACKET_REMAINING: usize = 2;
const PACKET_PROTOCOL_TYPE: usize = 4;
const PACKET_DATA_SIZE: usize = 5;
const PACKET_CLASS: usize = 6;
const PACKET_ID: usize = 7;
const PACKET_ARGS: usize = 8;
const PACKET_CRC: usize = 88;

/// Bytes the checksum covers, relative to the packet: `2..=87` inclusive.
const CRC_RANGE: Range<usize> = 2..88;

/// XOR checksum over packet bytes `2..=87` (86 bytes).
fn checksum(packet: &[u8]) -> u8 {
    packet[CRC_RANGE].iter().fold(0, |crc, byte| crc ^ byte)
}

/// Reply status byte.
///
/// The values are the status table the reference drivers use (`0x00` new,
/// `0x01` busy, `0x02` successful, `0x03` failure, `0x04` timeout, `0x05` not
/// supported). Anything else is preserved as [`Status::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    /// `0x00`: a request that has not been answered yet.
    New,
    /// `0x01`: the EC is busy; the command was not actioned. Retry later.
    Busy,
    /// `0x02`: the EC actioned the command.
    Successful,
    /// `0x03`: the EC actioned the command and rejected it.
    Failure,
    /// `0x04`: the EC timed out on the command.
    Timeout,
    /// `0x05`: the command is not supported on this device.
    NotSupported,
    /// A status byte outside the documented set.
    Unknown(u8),
}

impl Status {
    /// Classify a raw status byte.
    pub const fn from_byte(byte: u8) -> Self {
        match byte {
            0x00 => Self::New,
            0x01 => Self::Busy,
            0x02 => Self::Successful,
            0x03 => Self::Failure,
            0x04 => Self::Timeout,
            0x05 => Self::NotSupported,
            other => Self::Unknown(other),
        }
    }

    /// The byte this status is carried as.
    pub const fn as_byte(self) -> u8 {
        match self {
            Self::New => 0x00,
            Self::Busy => 0x01,
            Self::Successful => 0x02,
            Self::Failure => 0x03,
            Self::Timeout => 0x04,
            Self::NotSupported => 0x05,
            Self::Unknown(byte) => byte,
        }
    }

    /// Whether the command was actioned successfully.
    pub const fn is_success(self) -> bool {
        matches!(self, Self::Successful)
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::New => f.write_str("new"),
            Self::Busy => f.write_str("busy"),
            Self::Successful => f.write_str("successful"),
            Self::Failure => f.write_str("failure"),
            Self::Timeout => f.write_str("timeout"),
            Self::NotSupported => f.write_str("not supported"),
            Self::Unknown(byte) => write!(f, "unknown ({byte:#04x})"),
        }
    }
}

/// A Razer command address: class plus id, as in `0xCCII` notation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Command {
    /// Command class, for example `0x0d`.
    pub class: u8,
    /// Command id, for example `0x02`. Reads usually use `id | 0x80`.
    pub id: u8,
}

impl Command {
    /// Build a command address.
    pub const fn new(class: u8, id: u8) -> Self {
        Self { class, id }
    }
}

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#04x}{:02x}", self.class, self.id)
    }
}

/// Header fields shared by every packet, borrowed from a validated report.
struct Fields<'a> {
    status: u8,
    remaining_packets: u16,
    command: Command,
    args: &'a [u8],
}

impl<'a> Fields<'a> {
    /// Validate a 91-byte report and split it into its header and arguments.
    ///
    /// Checks, in order: buffer length, report ID, transaction ID, `data_size`
    /// bounds, and the XOR checksum. Trailing bytes past [`HID_REPORT_LEN`] are
    /// ignored, since some transports return a fixed-size buffer.
    fn parse(report: &'a [u8]) -> Result<Self, CodecError> {
        if report.len() < HID_REPORT_LEN {
            return Err(CodecError::BufferTooShort {
                needed: HID_REPORT_LEN,
                got: report.len(),
            });
        }
        let report = &report[..HID_REPORT_LEN];
        if report[0] != REPORT_ID {
            return Err(CodecError::ReportIdMismatch {
                expected: REPORT_ID,
                got: report[0],
            });
        }
        let packet = &report[1..];
        let transaction_id = packet[PACKET_TRANSACTION_ID];
        if transaction_id != TRANSACTION_ID {
            return Err(CodecError::TransactionIdMismatch {
                expected: TRANSACTION_ID,
                got: transaction_id,
            });
        }
        let data_size = packet[PACKET_DATA_SIZE];
        if usize::from(data_size) > MAX_ARGS {
            return Err(CodecError::DataSizeOutOfRange {
                size: data_size,
                max: MAX_ARGS,
            });
        }
        let expected_crc = checksum(packet);
        let got_crc = packet[PACKET_CRC];
        if expected_crc != got_crc {
            return Err(CodecError::CrcMismatch {
                expected: expected_crc,
                got: got_crc,
            });
        }
        Ok(Self {
            status: packet[PACKET_STATUS],
            remaining_packets: u16::from_be_bytes([
                packet[PACKET_REMAINING],
                packet[PACKET_REMAINING + 1],
            ]),
            command: Command::new(packet[PACKET_CLASS], packet[PACKET_ID]),
            args: &packet[PACKET_ARGS..PACKET_ARGS + usize::from(data_size)],
        })
    }
}

/// A command to send to a Razer device.
///
/// The transaction ID and protocol type are fixed by the transport, so a
/// `Request` only carries the command address and its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    command: Command,
    args: Vec<u8>,
}

impl Request {
    /// Build a request, rejecting an argument list longer than [`MAX_ARGS`].
    pub fn new(class: u8, id: u8, args: impl AsRef<[u8]>) -> Result<Self, CodecError> {
        let args = args.as_ref();
        if args.len() > MAX_ARGS {
            return Err(CodecError::ArgsTooLong {
                len: args.len(),
                max: MAX_ARGS,
            });
        }
        Ok(Self {
            command: Command::new(class, id),
            args: args.to_vec(),
        })
    }

    /// The command address.
    pub const fn command(&self) -> Command {
        self.command
    }

    /// The command class.
    pub const fn class(&self) -> u8 {
        self.command.class
    }

    /// The command id.
    pub const fn id(&self) -> u8 {
        self.command.id
    }

    /// The arguments, exactly as they will be written.
    pub fn args(&self) -> &[u8] {
        &self.args
    }

    /// Number of meaningful argument bytes, which becomes the `data_size` field.
    pub fn data_size(&self) -> u8 {
        self.args.len() as u8
    }

    /// Encode the 91-byte HID feature report.
    ///
    /// Byte 0 is the report ID, bytes 1..91 are the packet, and the checksum is
    /// stamped over packet bytes `2..=87`.
    pub fn encode_report(&self) -> [u8; HID_REPORT_LEN] {
        let mut report = [0u8; HID_REPORT_LEN];
        let packet = &mut report[1..];
        packet[PACKET_STATUS] = Status::New.as_byte();
        packet[PACKET_TRANSACTION_ID] = TRANSACTION_ID;
        packet[PACKET_REMAINING..PACKET_REMAINING + 2]
            .copy_from_slice(&REMAINING_PACKETS.to_be_bytes());
        packet[PACKET_PROTOCOL_TYPE] = PROTOCOL_TYPE;
        packet[PACKET_DATA_SIZE] = self.data_size();
        packet[PACKET_CLASS] = self.command.class;
        packet[PACKET_ID] = self.command.id;
        packet[PACKET_ARGS..PACKET_ARGS + self.args.len()].copy_from_slice(&self.args);
        packet[PACKET_CRC] = checksum(packet);
        report
    }

    /// Decode a report that was encoded as a request.
    ///
    /// This is the inverse of [`Request::encode_report`] for the header fields,
    /// and is mainly useful for tests, logging, and replaying captures. It
    /// rejects any packet whose status is not [`Status::New`].
    pub fn decode_report(report: &[u8]) -> Result<Self, CodecError> {
        let fields = Fields::parse(report)?;
        let status = Status::from_byte(fields.status);
        if status != Status::New {
            return Err(CodecError::UnexpectedStatus {
                expected: Status::New,
                got: status,
            });
        }
        Ok(Self {
            command: fields.command,
            args: fields.args.to_vec(),
        })
    }
}

/// A validated reply from a Razer device.
///
/// Construction goes through [`Response::parse`], which rejects a wrong report
/// ID, a wrong transaction ID, an out-of-range `data_size`, or a bad checksum, so
/// a `Response` always carries a well-formed header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    status: Status,
    command: Command,
    remaining_packets: u16,
    args: Vec<u8>,
}

impl Response {
    /// Validate and decode a 91-byte HID feature report.
    pub fn parse(report: &[u8]) -> Result<Self, CodecError> {
        let fields = Fields::parse(report)?;
        Ok(Self {
            status: Status::from_byte(fields.status),
            command: fields.command,
            remaining_packets: fields.remaining_packets,
            args: fields.args.to_vec(),
        })
    }

    /// The reply status.
    pub const fn status(&self) -> Status {
        self.status
    }

    /// Whether the device reported success.
    pub const fn is_success(&self) -> bool {
        self.status.is_success()
    }

    /// The command address the device answered.
    pub const fn command(&self) -> Command {
        self.command
    }

    /// The command class the device answered.
    pub const fn class(&self) -> u8 {
        self.command.class
    }

    /// The command id the device answered.
    pub const fn id(&self) -> u8 {
        self.command.id
    }

    /// The `remaining_packets` field from the reply header.
    ///
    /// Some getters legitimately answer with a different value than the request
    /// carried, so callers should not compare it unless they know the command.
    pub const fn remaining_packets(&self) -> u16 {
        self.remaining_packets
    }

    /// The reply arguments, truncated to `data_size`.
    pub fn args(&self) -> &[u8] {
        &self.args
    }

    /// Number of meaningful reply arguments (the `data_size` field).
    pub fn data_size(&self) -> u8 {
        self.args.len() as u8
    }

    /// One argument byte, or `None` if the reply is shorter.
    pub fn arg(&self, index: usize) -> Option<u8> {
        self.args.get(index).copied()
    }

    /// The whole argument list as a fixed-size array, if it is exactly `N` long.
    pub fn args_array<const N: usize>(&self) -> Option<[u8; N]> {
        self.args.as_slice().try_into().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hand-computed report for `0x0d02` (performance mode set) with
    /// `[0, 1, 0, 0]` arguments.
    const KNOWN: [u8; HID_REPORT_LEN] = [
        // report ID, status new, transaction ID, remaining packets, protocol type
        0x00, 0x00, 0x1f, 0x00, 0x00, 0x00,
        // data size 4, command 0x0d02, arguments [0, 1, 0, 0]
        0x04, 0x0d, 0x02, 0x00, 0x01, 0x00, 0x00, 0x00, // argument padding
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        // CRC: 0x04 ^ 0x0d ^ 0x02 ^ 0x01
        0x0a, // reserved
        0x00,
    ];

    /// Recompute the checksum after editing a report in a test.
    fn restamp(report: &mut [u8; HID_REPORT_LEN]) {
        report[PACKET_CRC + 1] = checksum(&report[1..]);
    }

    #[test]
    fn known_byte_vector() {
        let request = Request::new(0x0d, 0x02, [0x00, 0x01, 0x00, 0x00]).unwrap();
        assert_eq!(request.encode_report(), KNOWN);
        assert_eq!(KNOWN.len(), 91);
    }

    #[test]
    fn request_round_trips_through_the_header() {
        let args = [0x07, 0x02, 0x01, 0x00, 0xff, 0x10];
        let request = Request::new(0x03, 0x0a, args).unwrap();
        let report = request.encode_report();

        assert_eq!(report[0], REPORT_ID);
        assert_eq!(report[1], Status::New.as_byte());
        assert_eq!(report[2], TRANSACTION_ID);
        assert_eq!(&report[3..5], &REMAINING_PACKETS.to_be_bytes());
        assert_eq!(report[5], PROTOCOL_TYPE);
        assert_eq!(report[6], args.len() as u8);
        assert_eq!(report[7], 0x03);
        assert_eq!(report[8], 0x0a);
        assert_eq!(&report[9..9 + args.len()], &args);

        let decoded = Request::decode_report(&report).unwrap();
        assert_eq!(decoded, request);
        assert_eq!(decoded.command(), Command::new(0x03, 0x0a));
        assert_eq!(decoded.args(), &args);
    }

    #[test]
    fn response_parses_successful_reply() {
        let mut report = KNOWN;
        report[1] = Status::Successful.as_byte();
        report[6] = 3;
        report[9] = 0x01; // zone
        report[10] = 0x02; // mode
        report[11] = 0x00; // fan
        restamp(&mut report);

        let response = Response::parse(&report).unwrap();
        assert_eq!(response.status(), Status::Successful);
        assert!(response.is_success());
        assert_eq!(response.command(), Command::new(0x0d, 0x02));
        assert_eq!(response.command().to_string(), "0x0d02");
        assert_eq!(response.data_size(), 3);
        assert_eq!(response.args(), &[0x01, 0x02, 0x00]);
        assert_eq!(response.arg(1), Some(0x02));
        assert_eq!(response.arg(3), None);
        assert_eq!(response.args_array::<3>(), Some([0x01, 0x02, 0x00]));
        assert_eq!(response.args_array::<4>(), None);
        assert_eq!(response.remaining_packets(), REMAINING_PACKETS);
    }

    #[test]
    fn crc_mismatch_is_rejected() {
        let mut report = KNOWN;
        report[PACKET_CRC + 1] ^= 0x01;
        assert_eq!(
            Response::parse(&report).unwrap_err(),
            CodecError::CrcMismatch {
                expected: 0x0a,
                got: 0x0b,
            }
        );

        // A corrupted payload invalidates the checksum too.
        let mut report = KNOWN;
        report[10] = 0xff;
        assert_eq!(
            Response::parse(&report).unwrap_err(),
            CodecError::CrcMismatch {
                expected: 0x0a ^ 0x01 ^ 0xff,
                got: 0x0a,
            }
        );
    }

    #[test]
    fn short_buffer_is_rejected() {
        assert_eq!(
            Response::parse(&KNOWN[..HID_REPORT_LEN - 1]).unwrap_err(),
            CodecError::BufferTooShort {
                needed: HID_REPORT_LEN,
                got: HID_REPORT_LEN - 1,
            }
        );
        assert_eq!(
            Response::parse(&[]).unwrap_err(),
            CodecError::BufferTooShort {
                needed: HID_REPORT_LEN,
                got: 0,
            }
        );
    }

    #[test]
    fn wrong_report_id_is_rejected() {
        let mut report = KNOWN;
        report[0] = 0x01;
        assert_eq!(
            Response::parse(&report).unwrap_err(),
            CodecError::ReportIdMismatch {
                expected: REPORT_ID,
                got: 0x01,
            }
        );
    }

    #[test]
    fn wrong_transaction_id_is_rejected() {
        let mut report = KNOWN;
        report[2] = 0xff;
        restamp(&mut report);
        assert_eq!(
            Response::parse(&report).unwrap_err(),
            CodecError::TransactionIdMismatch {
                expected: TRANSACTION_ID,
                got: 0xff,
            }
        );
    }

    #[test]
    fn data_size_beyond_the_argument_field_is_rejected() {
        let mut report = KNOWN;
        report[6] = 81;
        restamp(&mut report);
        assert_eq!(
            Response::parse(&report).unwrap_err(),
            CodecError::DataSizeOutOfRange { size: 81, max: 80 }
        );
    }

    #[test]
    fn max_arguments_are_accepted_and_one_more_is_not() {
        let args = [0xa5u8; MAX_ARGS];
        let request = Request::new(0x0f, 0x02, args).unwrap();
        assert_eq!(request.data_size(), MAX_ARGS as u8);
        let report = request.encode_report();
        assert_eq!(&report[9..9 + MAX_ARGS], &args);
        assert_eq!(Request::decode_report(&report).unwrap().args(), &args);

        let too_many = [0u8; MAX_ARGS + 1];
        assert_eq!(
            Request::new(0x0f, 0x02, too_many).unwrap_err(),
            CodecError::ArgsTooLong {
                len: MAX_ARGS + 1,
                max: MAX_ARGS,
            }
        );
    }

    #[test]
    fn full_length_argument_field_has_a_stable_checksum() {
        // 80 bytes of 0xff XOR to 0x00; the header contributes 0x0f ^ 0x02 ^ 80.
        let request = Request::new(0x0f, 0x02, [0xffu8; MAX_ARGS]).unwrap();
        let report = request.encode_report();
        assert_eq!(report[PACKET_CRC + 1], 0x0f ^ 0x02 ^ 80);
    }

    #[test]
    fn status_mapping_covers_every_documented_byte() {
        let documented = [
            (0x00, Status::New),
            (0x01, Status::Busy),
            (0x02, Status::Successful),
            (0x03, Status::Failure),
            (0x04, Status::Timeout),
            (0x05, Status::NotSupported),
        ];
        for (byte, status) in documented {
            assert_eq!(Status::from_byte(byte), status);
            assert_eq!(status.as_byte(), byte);
            assert!(!status.to_string().is_empty());
        }
        assert_eq!(Status::from_byte(0x06), Status::Unknown(0x06));
        assert_eq!(Status::from_byte(0x06).as_byte(), 0x06);
        assert_eq!(Status::from_byte(0xff).as_byte(), 0xff);
        assert!(Status::Successful.is_success());
        assert!(!Status::Busy.is_success());
        assert!(!Status::Unknown(0x02).is_success());
    }

    #[test]
    fn request_decoding_rejects_a_non_request_status() {
        let mut report = KNOWN;
        report[1] = Status::Successful.as_byte();
        restamp(&mut report);
        assert_eq!(
            Request::decode_report(&report).unwrap_err(),
            CodecError::UnexpectedStatus {
                expected: Status::New,
                got: Status::Successful,
            }
        );
    }

    #[test]
    fn arbitrary_input_never_panics() {
        for len in 0..=HID_REPORT_LEN + 4 {
            let mut buffer = vec![0u8; len];
            for seed in 0..8u8 {
                for (index, byte) in buffer.iter_mut().enumerate() {
                    *byte = seed.wrapping_mul(37).wrapping_add(index as u8);
                }
                let _ = Response::parse(&buffer);
                let _ = Request::decode_report(&buffer);
            }
        }
    }

    #[test]
    fn trailing_bytes_are_ignored() {
        let mut buffer = [0u8; HID_REPORT_LEN + 8];
        buffer[..HID_REPORT_LEN].copy_from_slice(&KNOWN);
        assert_eq!(
            Response::parse(&buffer).unwrap().command(),
            Command::new(0x0d, 0x02)
        );
    }
}
