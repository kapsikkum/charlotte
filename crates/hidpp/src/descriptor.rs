//! Static descriptor table for the Logitech devices this module knows.
//!
//! The table supplies only what the device cannot: a display name, a wireframe,
//! a nominal DPI range, the report rates to offer, and the expected lighting
//! zones. Every setting is still gated on the feature actually answering during
//! enumeration. An unknown Logitech PID gets no table entry, so it is described
//! entirely by its probed features and a generic wireframe; no ranges are
//! invented for it.

use crate::features::dpi::DpiRange;

/// Broad device class, used to choose panels and the fallback wireframe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceClass {
    /// Mouse or trackball.
    Mouse,
    /// Keyboard or keypad.
    Keyboard,
    /// Headset or speaker.
    Headset,
}

impl DeviceClass {
    /// Stable lowercase name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mouse => "mouse",
            Self::Keyboard => "keyboard",
            Self::Headset => "headset",
        }
    }

    /// Generic stroke-only wireframe shipped inside the module.
    pub const fn generic_wireframe(self) -> &'static str {
        match self {
            Self::Mouse => "wireframes/generic/mouse.svg",
            Self::Keyboard => "wireframes/generic/keyboard.svg",
            Self::Headset => "wireframes/generic/headset.svg",
        }
    }
}

/// One expected lighting zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoneSpec {
    /// Stable zone id.
    pub id: &'static str,
    /// Display label.
    pub label: &'static str,
}

/// One device in the static table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceDescriptor {
    /// USB product id.
    pub pid: u16,
    /// Display name.
    pub name: &'static str,
    /// Device class.
    pub class: DeviceClass,
    /// Wireframe path relative to the module directory.
    pub wireframe: &'static str,
    /// Nominal DPI range, or `None` for devices without a pointer.
    pub dpi: Option<DpiRange>,
    /// Report rates to offer, in Hz, highest first.
    pub report_rates: &'static [u16],
    /// Expected lighting zones, used only when the device has no zone table.
    pub zones: &'static [ZoneSpec],
    /// Expected per-key layout `(rows, cols)` for matrix lighting.
    pub key_layout: Option<(u16, u16)>,
    /// Control count from the vendor manifest/teardown.
    pub buttons: Option<u16>,
    /// `0x1b04` `setCidReporting` write + read-back verified on real
    /// hardware for this PID. Only then may the module present the generic
    /// control map as writable; the probed table still decides which
    /// controls actually have a remap target.
    pub remap_verified: bool,
}

const G502X_ZONES: &[ZoneSpec] = &[
    ZoneSpec {
        id: "logo",
        label: "Logo",
    },
    ZoneSpec {
        id: "dpi",
        label: "DPI indicator",
    },
];

const G933_ZONES: &[ZoneSpec] = &[
    ZoneSpec {
        id: "left",
        label: "Left cup",
    },
    ZoneSpec {
        id: "right",
        label: "Right cup",
    },
];

const MOUSE_RATES: &[u16] = &[1000, 500, 250, 125];
const KEYBOARD_RATES: &[u16] = &[1000, 500, 250, 125];
const HEADSET_RATES: &[u16] = &[1000];

/// Every device this module ships a table entry for.
pub const DEVICES: &[DeviceDescriptor] = &[
    DeviceDescriptor {
        pid: 0xc099,
        name: "G502 X",
        class: DeviceClass::Mouse,
        wireframe: "wireframes/g502-x.svg",
        dpi: Some(DpiRange {
            min: 100,
            max: 25_600,
            step: 50,
        }),
        report_rates: MOUSE_RATES,
        zones: G502X_ZONES,
        key_layout: None,
        buttons: Some(11),
        remap_verified: false,
    },
    DeviceDescriptor {
        pid: 0xc33c,
        name: "G512",
        class: DeviceClass::Keyboard,
        wireframe: "wireframes/g512.svg",
        dpi: None,
        report_rates: KEYBOARD_RATES,
        zones: &[],
        // 6 rows × 21 cols: the probed G512 enumerates 104 physical keys in
        // six rows (function, number, QWERTY, ASDF, ZXCV, bottom), matching
        // the wireframe key grid. Supersedes the earlier inferred 5×15 hint.
        key_layout: Some((6, 21)),
        buttons: Some(15),
        // Verified on a G512 (2026-12-10): divert toggle and self-remap
        // written, read back, and restored byte-identical. Its probed
        // table offers no non-self targets (group masks are all zero),
        // so no writable setting results there today.
        remap_verified: true,
    },
    DeviceDescriptor {
        pid: 0x0a5b,
        name: "G933",
        class: DeviceClass::Headset,
        wireframe: "wireframes/g933.svg",
        dpi: None,
        report_rates: HEADSET_RATES,
        zones: G933_ZONES,
        key_layout: None,
        buttons: Some(3),
        remap_verified: false,
    },
];

/// Look up a device by USB product id.
pub fn descriptor(pid: u16) -> Option<&'static DeviceDescriptor> {
    DEVICES.iter().find(|entry| entry.pid == pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_pids_resolve() {
        assert_eq!(descriptor(0xc099).map(|d| d.name), Some("G502 X"));
        assert_eq!(
            descriptor(0xc33c).map(|d| d.class),
            Some(DeviceClass::Keyboard)
        );
        assert_eq!(
            descriptor(0x0a5b).map(|d| d.class),
            Some(DeviceClass::Headset)
        );
    }

    #[test]
    fn unknown_pid_has_no_entry() {
        assert!(descriptor(0x0afe).is_none());
    }

    #[test]
    fn generic_wireframes_exist_per_class() {
        for class in [
            DeviceClass::Mouse,
            DeviceClass::Keyboard,
            DeviceClass::Headset,
        ] {
            let path = class.generic_wireframe();
            assert!(path.starts_with("wireframes/generic/"));
            assert!(path.ends_with(".svg"));
        }
    }

    #[test]
    fn g512_layout_matches_the_probed_six_row_grid() {
        assert_eq!(descriptor(0xc33c).unwrap().key_layout, Some((6, 21)));
    }

    #[test]
    fn only_pointer_devices_carry_a_dpi_range() {
        assert!(descriptor(0xc099).unwrap().dpi.is_some());
        assert!(descriptor(0xc33c).unwrap().dpi.is_none());
        assert!(descriptor(0x0a5b).unwrap().dpi.is_none());
    }
}
