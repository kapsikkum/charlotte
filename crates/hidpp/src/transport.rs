//! The one operation the device layer needs from a HID backend.
//!
//! Production code uses [`charlotte_hid::Handle`]. Tests script a fake so every
//! feature path can be exercised without a `/dev/hidraw*` node.

use std::time::{Duration, Instant};

use charlotte_hid::{Handle, HidError};

use crate::HidppError;

/// A request/response HID++ channel.
///
/// `request` writes one already-framed report and waits up to `timeout_ms` for
/// one reply. Implementations are expected to return the reply verbatim,
/// including its report ID. `timeout_ms` is a hint: `0` means "poll once".
pub trait HidppTransport {
    /// Send `report` and return one reply.
    fn request(&mut self, report: &[u8], timeout_ms: i32) -> Result<Vec<u8>, HidppError>;
}

impl HidppTransport for Handle {
    fn request(&mut self, report: &[u8], timeout_ms: i32) -> Result<Vec<u8>, HidppError> {
        if report.len() < 2 {
            return Err(HidppError::Short);
        }
        self.write(report).map_err(HidppError::from)?;

        let timeout_ms = if timeout_ms < 0 { 1000 } else { timeout_ms };
        let device_index = report[1];
        let mut buffer = [0u8; 64];
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);

        loop {
            let now = Instant::now();
            let remaining = if timeout_ms == 0 {
                0
            } else if now >= deadline {
                return Err(HidppError::NoReply);
            } else {
                (deadline - now).as_millis().min(i32::MAX as u128) as i32
            };

            let read = match self.read_timeout(&mut buffer, remaining) {
                Ok(read) => read,
                Err(HidError::PermissionDenied) => return Err(HidppError::PermissionDenied),
                Err(HidError::Io(error))
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    0
                }
                Err(error) => return Err(HidppError::from(error)),
            };

            if read >= 4 {
                let bytes = &buffer[..read];
                let report_id = bytes[0];
                if (report_id == 0x10 || report_id == 0x11)
                    && bytes[1] == device_index
                    && bytes.len() >= 7
                {
                    return Ok(bytes.to_vec());
                }
            }

            if timeout_ms == 0 {
                return Err(HidppError::NoReply);
            }
            if Instant::now() >= deadline {
                return Err(HidppError::NoReply);
            }
        }
    }
}
