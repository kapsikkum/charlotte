//! Blocking HID transport for Charlotte.
//!
//! This crate is the only place that touches an operating-system HID API. It
//! wraps [`hidapi`] and exposes plain device metadata, a path-based open, and
//! the four report operations modules need: feature read/write and interrupt
//! read/write. It contains no vendor knowledge, no device tables, no retries,
//! no sleeps, and no logging.
//!
//! Report framing belongs to `charlotte-codecs`. Byte 0 of every buffer handed
//! to this crate is the HID report ID and is passed through untouched, exactly
//! as the codecs emit it (`0x00` for Razer, `0x10`/`0x11` for HID++).
//!
//! See `docs/HID.md` for the crate choice, the Linux permission model, and the
//! deliberate gaps.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use std::ffi::CString;
use std::fmt;
use std::io;
use std::sync::Mutex;

/// Largest report this crate accepts, matching hidapi's descriptor limit.
pub const MAX_REPORT_LEN: usize = 4096;

/// Metadata for one HID interface.
///
/// One physical device can appear several times, once per HID interface (and on
/// Linux once per `/dev/hidraw*` node). Callers select an interface with
/// [`Filter`] or by opening an explicit [`DeviceInfo::path`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Platform path, for example `/dev/hidraw3` on Linux.
    pub path: String,
    /// USB vendor id.
    pub vid: u16,
    /// USB product id.
    pub pid: u16,
    /// Serial number, when the device reports one.
    pub serial: Option<String>,
    /// Manufacturer string, when the device reports one.
    pub manufacturer: Option<String>,
    /// Product string, when the device reports one.
    pub product: Option<String>,
    /// HID usage page, when the backend exposes it.
    pub usage_page: Option<u16>,
    /// HID usage, when the backend exposes it.
    pub usage: Option<u16>,
    /// USB interface number, when the backend exposes it.
    pub interface: Option<i32>,
}

impl DeviceInfo {
    /// Metadata that only knows the path, used when the backend cannot describe
    /// an otherwise successfully opened handle.
    fn path_only(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            vid: 0,
            pid: 0,
            serial: None,
            manufacturer: None,
            product: None,
            usage_page: None,
            usage: None,
            interface: None,
        }
    }

    fn from_hidapi(info: &hidapi::DeviceInfo) -> Self {
        // hidapi uses 0 for "not reported" on usage and -1 for an unknown
        // interface number, so those become `None` here.
        let usage_page = match info.usage_page() {
            0 => None,
            page => Some(page),
        };
        let usage = match info.usage() {
            0 => None,
            usage => Some(usage),
        };
        let interface = match info.interface_number() {
            number if number < 0 => None,
            number => Some(number),
        };
        Self {
            path: info.path().to_string_lossy().into_owned(),
            vid: info.vendor_id(),
            pid: info.product_id(),
            serial: info.serial_number().map(str::to_owned),
            manufacturer: info.manufacturer_string().map(str::to_owned),
            product: info.product_string().map(str::to_owned),
            usage_page,
            usage,
            interface,
        }
    }
}

/// Interface selector for [`enumerate`].
///
/// Every field is optional; an unset field matches anything. Set fields must
/// match exactly, and a usage filter only matches when the backend reports that
/// usage (the Linux hidraw backend does; the libusb backends do not).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Filter {
    /// Require this USB vendor id.
    pub vid: Option<u16>,
    /// Require this USB product id.
    pub pid: Option<u16>,
    /// Require this HID usage page.
    pub usage_page: Option<u16>,
    /// Require this HID usage.
    pub usage: Option<u16>,
}

impl Filter {
    /// Whether `info` satisfies every set field of this filter.
    #[must_use]
    pub fn matches(&self, info: &DeviceInfo) -> bool {
        self.vid.is_none_or(|vid| info.vid == vid)
            && self.pid.is_none_or(|pid| info.pid == pid)
            && self
                .usage_page
                .is_none_or(|page| info.usage_page == Some(page))
            && self.usage.is_none_or(|usage| info.usage == Some(usage))
    }
}

/// A transport failure.
#[derive(Debug)]
pub enum HidError {
    /// hidapi could not be initialized on this system.
    NoApi,
    /// The device or path does not exist.
    NotFound,
    /// The OS refused access; on Linux this is `EACCES` on `/dev/hidraw*`.
    PermissionDenied,
    /// The device is claimed by another driver or process (`EBUSY`).
    Busy,
    /// Any other operating-system error.
    Io(io::Error),
    /// The caller passed an unusable argument, such as an oversized buffer.
    Usage(String),
}

impl fmt::Display for HidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoApi => f.write_str("HID API unavailable"),
            Self::NotFound => f.write_str("HID device not found"),
            Self::PermissionDenied => f.write_str("permission denied opening HID device"),
            Self::Busy => f.write_str("HID device busy"),
            Self::Io(error) => write!(f, "HID I/O error: {error}"),
            Self::Usage(message) => write!(f, "invalid HID usage: {message}"),
        }
    }
}

impl std::error::Error for HidError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for HidError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// The process-wide hidapi context.
///
/// `hidapi::HidApi` keeps a cached device list, so enumeration needs `&mut`
/// access and the context sits behind a `Mutex`. There is exactly one context
/// per process, created on first use and never deinitialized. hidapi's own
/// documentation allows this, and its Linux backend builds the context from
/// plain owned data.
///
/// Locking is per call: `enumerate` and `open` briefly serialize on the mutex,
/// print/feature I/O on a [`Handle`] does not. A poisoned mutex is recovered
/// rather than panicking, since its contents are still a valid context.
fn api() -> Result<&'static Mutex<hidapi::HidApi>, HidError> {
    static API: Mutex<Option<&'static Mutex<hidapi::HidApi>>> = Mutex::new(None);
    let mut cached = API.lock().unwrap_or_else(|poison| poison.into_inner());
    if cached.is_none() {
        match hidapi::HidApi::new() {
            Ok(context) => {
                *cached = Some(Box::leak(Box::new(Mutex::new(context))));
            }
            Err(_) => return Err(HidError::NoApi),
        }
    }
    Ok(cached.expect("api context was just initialised"))
}

fn lock_api<'a>(api: &'a Mutex<hidapi::HidApi>) -> std::sync::MutexGuard<'a, hidapi::HidApi> {
    api.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// List every HID interface, optionally narrowed by `filter`.
///
/// The device list is refreshed from the OS on every call. A node that cannot
/// be described or opened during enumeration is skipped by hidapi; it does not
/// fail the whole call. Only a backend-level failure is returned as `Err`.
pub fn enumerate(filter: &Filter) -> Result<Vec<DeviceInfo>, HidError> {
    let api = api()?;
    let mut api = lock_api(api);
    api.refresh_devices().map_err(map_hidapi)?;
    Ok(api
        .device_list()
        .map(DeviceInfo::from_hidapi)
        .filter(|info| filter.matches(info))
        .collect())
}

/// Open one HID interface by its platform path, for example `/dev/hidraw3`.
///
/// The path comes from [`enumerate`] or from the caller's own discovery. The
/// returned handle is independent of the shared context and can be moved to
/// another thread.
pub fn open(path: &str) -> Result<Handle, HidError> {
    let c_path = CString::new(path)
        .map_err(|_| HidError::Usage("device path contains a NUL byte".to_owned()))?;
    let device = {
        let api = api()?;
        let api = lock_api(api);
        api.open_path(&c_path).map_err(map_hidapi)?
    };

    let info = match device.get_device_info() {
        Ok(info) => DeviceInfo::from_hidapi(&info),
        Err(_) => DeviceInfo::path_only(path),
    };
    Ok(Handle { device, info })
}

/// An open HID interface.
///
/// `Handle` is `Send` because hidapi's backend is, so a handle can be moved to a
/// worker thread. It is deliberately not `Sync`; use one handle per thread at a
/// time.
#[derive(Debug)]
pub struct Handle {
    device: hidapi::HidDevice,
    info: DeviceInfo,
}

impl Handle {
    /// Read a feature report.
    ///
    /// `buf[0]` must carry the report ID on entry and carries it again on
    /// return. The returned count includes the report ID.
    pub fn feature_read(&mut self, buf: &mut [u8]) -> Result<usize, HidError> {
        check_buffer(buf)?;
        self.device.get_feature_report(buf).map_err(map_hidapi)
    }

    /// Write a feature report.
    ///
    /// `buf[0]` must be the report ID and is sent exactly as given. hidapi does
    /// not report a separate count for feature writes, so the returned count is
    /// `buf.len()` on success.
    pub fn feature_write(&mut self, buf: &[u8]) -> Result<usize, HidError> {
        check_buffer(buf)?;
        self.device.send_feature_report(buf).map_err(map_hidapi)?;
        Ok(buf.len())
    }

    /// Read an interrupt input report, waiting at most `ms` milliseconds.
    ///
    /// `-1` waits indefinitely and `0` polls. The returned count includes the
    /// report ID when the device uses numbered reports.
    pub fn read_timeout(&mut self, buf: &mut [u8], ms: i32) -> Result<usize, HidError> {
        if ms < -1 {
            return Err(HidError::Usage(format!(
                "read timeout must be -1 or greater, got {ms}"
            )));
        }
        check_buffer(buf)?;
        self.device.read_timeout(buf, ms).map_err(map_hidapi)
    }

    /// Write an interrupt output report.
    ///
    /// `buf[0]` must be the report ID. The returned count is the number of
    /// bytes hidapi reports as written.
    pub fn write(&mut self, buf: &[u8]) -> Result<usize, HidError> {
        check_buffer(buf)?;
        self.device.write(buf).map_err(map_hidapi)
    }

    /// Metadata captured when the handle was opened.
    #[must_use]
    pub fn info(&self) -> &DeviceInfo {
        &self.info
    }
}

fn check_buffer(buf: &[u8]) -> Result<(), HidError> {
    if buf.is_empty() {
        return Err(HidError::Usage(
            "report buffer must contain a report ID".to_owned(),
        ));
    }
    if buf.len() > MAX_REPORT_LEN {
        return Err(HidError::Usage(format!(
            "report buffer is {} bytes, maximum is {MAX_REPORT_LEN}",
            buf.len()
        )));
    }
    Ok(())
}

fn map_hidapi(error: hidapi::HidError) -> HidError {
    use hidapi::HidError as H;

    match error {
        H::InitializationError => HidError::NoApi,
        H::InvalidZeroSizeData => {
            HidError::Usage("report buffer must contain a report ID".to_owned())
        }
        H::IoError { error } => map_io(error),
        H::HidApiError { message } => classify_message(&message),
        H::HidApiErrorEmpty => HidError::Io(io::Error::other("hidapi reported no error text")),
        H::FromWideCharError { wide_char } => HidError::Io(io::Error::other(format!(
            "hidapi could not convert {wide_char:#x} to a character"
        ))),
        H::IncompleteSendError { sent, all } => HidError::Io(io::Error::other(format!(
            "hidapi sent {sent} of {all} bytes"
        ))),
        H::SetBlockingModeError { mode } => HidError::Io(io::Error::other(format!(
            "hidapi could not set blocking mode to {mode}"
        ))),
        H::OpenHidDeviceWithDeviceInfoError { device_info } => HidError::Io(io::Error::other(
            format!("hidapi could not open {device_info:?}"),
        )),
    }
}

/// hidapi reports OS failures as free-form strings built from `strerror`, with
/// no errno attached, so permission/missing/busy are recognised by their
/// standard `strerror` and Win32 message text. Anything unrecognised stays a
/// real `Io` error rather than being flattened into `NotFound`.
fn classify_message(message: &str) -> HidError {
    let lowered = message.to_lowercase();
    if lowered.contains("interrupted") {
        HidError::Io(io::Error::new(
            io::ErrorKind::Interrupted,
            message.to_owned(),
        ))
    } else if lowered.contains("permission denied")
        || lowered.contains("access is denied")
        || lowered.contains("access denied")
    {
        HidError::PermissionDenied
    } else if lowered.contains("device or resource busy")
        || lowered.contains("resource busy")
        || lowered.contains("sharing violation")
        || lowered.contains("being used by another")
    {
        HidError::Busy
    } else if lowered.contains("no such file or directory")
        || lowered.contains("system cannot find")
        || lowered.contains("cannot find the file")
        || lowered.contains("not found")
        || lowered.contains("does not exist")
    {
        HidError::NotFound
    } else {
        HidError::Io(io::Error::other(message.to_owned()))
    }
}

fn map_io(error: io::Error) -> HidError {
    match error.kind() {
        io::ErrorKind::PermissionDenied => HidError::PermissionDenied,
        io::ErrorKind::NotFound => HidError::NotFound,
        _ if is_busy(&error) => HidError::Busy,
        _ => HidError::Io(error),
    }
}

#[cfg(target_os = "linux")]
fn is_busy(error: &io::Error) -> bool {
    // EBUSY
    error.raw_os_error() == Some(16)
}

#[cfg(target_os = "windows")]
fn is_busy(error: &io::Error) -> bool {
    // ERROR_SHARING_VIOLATION, ERROR_BUSY
    matches!(error.raw_os_error(), Some(32) | Some(170))
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn is_busy(_error: &io::Error) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(vid: u16, pid: u16, usage_page: Option<u16>, usage: Option<u16>) -> DeviceInfo {
        DeviceInfo {
            path: "/dev/hidraw-test".to_owned(),
            vid,
            pid,
            serial: None,
            manufacturer: None,
            product: None,
            usage_page,
            usage,
            interface: Some(0),
        }
    }

    #[test]
    fn default_filter_matches_every_interface() {
        let filter = Filter::default();
        assert!(filter.matches(&info(0x046d, 0xc099, None, None)));
        assert!(filter.matches(&info(0x1532, 0x028a, Some(0x0001), Some(0x0006))));
    }

    #[test]
    fn filter_matches_vid_and_pid_exactly() {
        let filter = Filter {
            vid: Some(0x046d),
            pid: Some(0xc099),
            ..Filter::default()
        };
        assert!(filter.matches(&info(0x046d, 0xc099, None, None)));
        assert!(!filter.matches(&info(0x046d, 0xc09a, None, None)));
        assert!(!filter.matches(&info(0x1532, 0xc099, None, None)));
    }

    #[test]
    fn usage_filters_require_reported_usage() {
        let filter = Filter {
            usage_page: Some(0xff00),
            usage: Some(0x0002),
            ..Filter::default()
        };
        assert!(filter.matches(&info(0x046d, 0xc099, Some(0xff00), Some(0x0002))));
        assert!(!filter.matches(&info(0x046d, 0xc099, Some(0xff00), Some(0x0001))));
        assert!(!filter.matches(&info(0x046d, 0xc099, None, None)));
    }

    #[test]
    fn enumerate_without_hardware_is_ok() {
        // No device is assumed. In a sandbox without `/dev/hidraw*` hidapi
        // still initializes and returns an empty list.
        let devices = enumerate(&Filter::default()).expect("enumeration must not fail");
        for device in &devices {
            assert!(!device.path.is_empty());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn missing_path_is_not_found() {
        let path = format!("/dev/charlotte-missing-{}", std::process::id());
        assert!(matches!(open(&path), Err(HidError::NotFound)));
    }

    #[test]
    fn empty_report_buffer_is_rejected() {
        // `feature_write` validates before touching a device, so the check is
        // exercised directly: with a real handle the first call would fail here,
        // without one no handle is needed.
        assert!(matches!(check_buffer(&[]), Err(HidError::Usage(_))));
        assert!(matches!(
            map_hidapi(hidapi::HidError::InvalidZeroSizeData),
            HidError::Usage(_)
        ));
    }

    #[test]
    fn oversized_report_buffer_is_rejected() {
        let buffer = [0u8; MAX_REPORT_LEN + 1];
        assert!(matches!(check_buffer(&buffer), Err(HidError::Usage(_))));
        let ok = [0u8; MAX_REPORT_LEN];
        assert!(check_buffer(&ok).is_ok());
        assert!(check_buffer(&[0x00]).is_ok());
    }

    #[test]
    fn handle_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<Handle>();
    }

    #[test]
    fn os_error_messages_are_classified() {
        assert!(matches!(
            classify_message("Failed to open a device with path '/dev/hidraw0': Permission denied"),
            HidError::PermissionDenied
        ));
        assert!(matches!(
            classify_message(
                "Failed to open a device with path '/dev/hidraw0': No such file or directory"
            ),
            HidError::NotFound
        ));
        assert!(matches!(
            classify_message(
                "Failed to open a device with path '/dev/hidraw0': Device or resource busy"
            ),
            HidError::Busy
        ));
        assert!(matches!(
            classify_message("something unexpected"),
            HidError::Io(_)
        ));
        match classify_message("read Interrupted by signal") {
            HidError::Io(error) => assert_eq!(error.kind(), io::ErrorKind::Interrupted),
            other => panic!("expected Interrupted Io error, got {other:?}"),
        }
    }
}
