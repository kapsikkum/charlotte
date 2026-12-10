//! HID access inspection and udev rule generation.
//!
//! On Linux, hidraw nodes are readable by the logged-in seat user when a udev
//! rule tags the device with `uaccess`. The scanner reports which nodes exist
//! and whether the current process can open them, without changing any
//! permissions.

use std::io;
#[cfg(target_os = "linux")]
use std::path::Path;

/// USB vendor id reported by a HID device.
pub const LOGITECH_VENDOR: u16 = 0x046d;
/// USB vendor id reported by Razer devices.
pub const RAZER_VENDOR: u16 = 0x1532;

/// Access state for one hidraw node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidAccess {
    /// Device node path, for example `/dev/hidraw3`.
    pub node: String,
    /// USB vendor id.
    pub vendor: u16,
    /// USB product id.
    pub product: u16,
    /// `HID_NAME` from the kernel uevent.
    pub name: String,
    /// Whether the current process could open the node for reading and writing.
    pub accessible: bool,
    /// Why the open failed, if it did.
    pub error: Option<String>,
}

/// Identity fields parsed from a kernel hidraw uevent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidIdentity {
    /// USB vendor id.
    pub vendor: u16,
    /// USB product id.
    pub product: u16,
    /// Human readable device name.
    pub name: String,
}

/// Parse the interesting fields out of a hidraw `uevent` file.
///
/// Only USB devices on bus `0003` are accepted, because the udev rules and the
/// permission model target USB hidraw nodes. Bluetooth and virtual devices are
/// ignored.
///
/// Returns `None` when the identity lines are missing or malformed.
#[must_use]
pub fn parse_uevent(text: &str) -> Option<HidIdentity> {
    let mut vendor = None;
    let mut product = None;
    let mut name = None;

    for line in text.lines() {
        if let Some(value) = line.strip_prefix("HID_ID=") {
            let mut parts = value.trim().split(':');
            let bus = parts.next()?;
            let vendor_hex = parts.next()?;
            let product_hex = parts.next()?;
            if bus != "0003" {
                return None;
            }
            vendor = Some(u16::from_str_radix(vendor_hex, 16).ok()?);
            product = Some(u16::from_str_radix(product_hex, 16).ok()?);
        } else if let Some(value) = line.strip_prefix("HID_NAME=") {
            name = Some(value.trim().to_owned());
        }
    }

    Some(HidIdentity {
        vendor: vendor?,
        product: product?,
        name: name.unwrap_or_default(),
    })
}

/// List every hidraw node known to the running kernel.
///
/// Missing `/sys/class/hidraw` is treated as "no devices", not as an error.
/// On non-Linux systems this returns an empty vector.
#[cfg(target_os = "linux")]
pub fn scan() -> io::Result<Vec<HidAccess>> {
    scan_in(Path::new("/sys/class/hidraw"), Path::new("/dev"))
}

/// Non-Linux stub: there are no hidraw nodes to inspect.
#[cfg(not(target_os = "linux"))]
pub fn scan() -> io::Result<Vec<HidAccess>> {
    Ok(Vec::new())
}

/// Scan explicit sysfs and device roots. Used by tests.
#[cfg(target_os = "linux")]
pub fn scan_in(sys_dir: &Path, dev_dir: &Path) -> io::Result<Vec<HidAccess>> {
    let entries = match std::fs::read_dir(sys_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };

    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        let node_name = entry.file_name().to_string_lossy().into_owned();
        let uevent_path = entry.path().join("device/uevent");
        let Ok(text) = std::fs::read_to_string(&uevent_path) else {
            continue;
        };
        let Some(identity) = parse_uevent(&text) else {
            continue;
        };

        let node_path = dev_dir.join(&node_name);
        let (accessible, error) = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&node_path)
        {
            Ok(_) => (true, None),
            Err(error) => (false, Some(error.to_string())),
        };

        found.push(HidAccess {
            node: node_path.display().to_string(),
            vendor: identity.vendor,
            product: identity.product,
            name: identity.name,
            accessible,
            error,
        });
    }

    found.sort_by(|left, right| left.node.cmp(&right.node));
    Ok(found)
}

/// Build udev rules granting the seat user access to the given vendors.
///
/// The caller installs the result as `60-charlotte.rules`. Vendor ids are
/// written as four lowercase hex digits.
#[must_use]
pub fn udev_rule_snippet(vendor_ids: &[u16]) -> String {
    let mut out = String::new();
    for vendor in vendor_ids {
        out.push_str(&format!(
            "SUBSYSTEM==\"hidraw\", ATTRS{{idVendor}}==\"{vendor:04x}\", TAG+=\"uaccess\"\n"
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::fs;

    const UEVENT: &str = "\
DRIVER=hid-generic
HID_ID=0003:0000046D:0000C548
HID_NAME=Logitech G Pro X Superlight
HID_PHYS=usb-0000:00:14.0-3/input2
HID_UNIQ=
";

    #[test]
    fn parses_usb_uevent() {
        let identity = parse_uevent(UEVENT).unwrap();
        assert_eq!(identity.vendor, LOGITECH_VENDOR);
        assert_eq!(identity.product, 0xc548);
        assert_eq!(identity.name, "Logitech G Pro X Superlight");
    }

    #[test]
    fn rejects_bluetooth_bus() {
        let text = "HID_ID=0005:0000046D:0000B034\nHID_NAME=MX Anywhere 3\n";
        assert!(parse_uevent(text).is_none());
    }

    #[test]
    fn rejects_missing_identity() {
        assert!(parse_uevent("HID_NAME=nameless\n").is_none());
        assert!(parse_uevent("HID_ID=nothex\n").is_none());
        assert!(parse_uevent("").is_none());
    }

    #[test]
    fn name_defaults_to_empty() {
        let identity = parse_uevent("HID_ID=0003:00001532:0000000A\n").unwrap();
        assert_eq!(identity.vendor, RAZER_VENDOR);
        assert_eq!(identity.product, 0x000a);
        assert!(identity.name.is_empty());
    }

    #[test]
    fn udev_snippet_has_expected_lines() {
        let snippet = udev_rule_snippet(&[LOGITECH_VENDOR, RAZER_VENDOR]);
        assert_eq!(
            snippet,
            "SUBSYSTEM==\"hidraw\", ATTRS{idVendor}==\"046d\", TAG+=\"uaccess\"\n\
             SUBSYSTEM==\"hidraw\", ATTRS{idVendor}==\"1532\", TAG+=\"uaccess\"\n"
        );
    }

    #[test]
    fn udev_snippet_can_be_empty() {
        assert!(udev_rule_snippet(&[]).is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn scan_reports_accessible_and_missing_nodes() {
        let temp = TempDir::new("permissions");
        let sys = temp.path().join("sys");
        let dev = temp.path().join("dev");
        fs::create_dir_all(&dev).unwrap();

        // Accessible node.
        fs::create_dir_all(sys.join("hidraw0/device")).unwrap();
        fs::write(
            sys.join("hidraw0/device/uevent"),
            "HID_ID=0003:0000046D:0000C548\nHID_NAME=Mouse\n",
        )
        .unwrap();
        fs::write(dev.join("hidraw0"), b"").unwrap();

        // Known to sysfs but not present in /dev.
        fs::create_dir_all(sys.join("hidraw1/device")).unwrap();
        fs::write(
            sys.join("hidraw1/device/uevent"),
            "HID_ID=0003:00001532:0000000A\nHID_NAME=Keyboard\n",
        )
        .unwrap();

        // Bluetooth, should be skipped.
        fs::create_dir_all(sys.join("hidraw2/device")).unwrap();
        fs::write(
            sys.join("hidraw2/device/uevent"),
            "HID_ID=0005:0000046D:0000B034\nHID_NAME=BT Mouse\n",
        )
        .unwrap();

        let found = scan_in(&sys, &dev).unwrap();
        assert_eq!(found.len(), 2);

        assert_eq!(found[0].node, dev.join("hidraw0").display().to_string());
        assert_eq!(found[0].vendor, LOGITECH_VENDOR);
        assert!(found[0].accessible);
        assert!(found[0].error.is_none());

        assert_eq!(found[1].node, dev.join("hidraw1").display().to_string());
        assert_eq!(found[1].vendor, RAZER_VENDOR);
        assert!(!found[1].accessible);
        assert!(found[1].error.is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn missing_sys_directory_is_empty() {
        let temp = TempDir::new("permissions-missing");
        let found = scan_in(&temp.path().join("absent"), temp.path()).unwrap();
        assert!(found.is_empty());
    }
}
