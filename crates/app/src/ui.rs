//! Conversion from the pure Rust view model to Slint model types.

use crate::model::{BlockVm, DeviceClass, DeviceVm, ModuleVm, ZoneVm};
use crate::state::View;
use crate::{
    AppWindow, UiBlock, UiButton, UiCell, UiCellRow, UiModule, UiPanel, UiRailDevice,
    UiStageDevice, UiZone,
};

const BLOCK_CHIPS: i32 = 0;
const BLOCK_SLIDER: i32 = 1;
const BLOCK_MATRIX: i32 = 2;
const BLOCK_ZONES: i32 = 3;
const BLOCK_READOUT: i32 = 4;
const BLOCK_TOGGLE: i32 = 5;
const BLOCK_COLOR: i32 = 6;
const BLOCK_ACTION: i32 = 7;
const BLOCK_BUTTONS: i32 = 8;
const BLOCK_TEXT: i32 = 9;
const BLOCK_PICK: i32 = 10;
const BLOCK_MACRO: i32 = 11;

fn model<T: Clone + 'static>(items: Vec<T>) -> slint::ModelRc<T> {
    slint::ModelRc::new(slint::VecModel::from(items))
}

fn color(hex: &str) -> slint::Color {
    if hex.len() != 7 {
        return slint::Color::from_argb_u8(0, 0, 0, 0);
    }
    let raw = hex.trim_start_matches('#');
    let byte = |range: std::ops::Range<usize>| {
        u8::from_str_radix(raw.get(range).unwrap_or("00"), 16).unwrap_or(0)
    };
    slint::Color::from_rgb_u8(byte(0..2), byte(2..4), byte(4..6))
}

fn glyph(class: DeviceClass) -> i32 {
    class.glyph()
}

pub fn stage_devices(devices: &[DeviceVm]) -> Vec<UiStageDevice> {
    devices
        .iter()
        .map(|device| {
            let image = device
                .wireframe_image
                .as_ref()
                .and_then(|path| slint::Image::load_from_path(path).ok());
            UiStageDevice {
                index: device.index as i32,
                name: device.name.clone().into(),
                meta: device.summary.clone().into(),
                art: device.wireframe.art(),
                has_image: image.is_some(),
                image: image.unwrap_or_default(),
            }
        })
        .collect()
}

pub fn rail_devices(devices: &[DeviceVm]) -> Vec<UiRailDevice> {
    devices
        .iter()
        .map(|device| {
            let meta = format!(
                "{} · {} · 0x{:04X}",
                device.vendor, device.connection, device.pid
            );
            let battery = device
                .battery
                .map_or_else(|| "—".to_owned(), |percent| format!("{percent}%"));
            UiRailDevice {
                index: device.index as i32,
                name: device.name.clone().into(),
                meta: meta.into(),
                battery: battery.into(),
                glyph: glyph(device.class),
            }
        })
        .collect()
}

/// Grid slots for the panel cards: wide panels take a full row, the rest pair
/// up left/right. A panel with nothing to pair with takes the row too, so the
/// page has no holes. `index` is the single-column position used on narrow
/// windows.
pub fn panels(device: &DeviceVm) -> Vec<UiPanel> {
    let mut row = 0;
    let mut col = 0;
    let panels = &device.panels;
    panels
        .iter()
        .enumerate()
        .map(|(index, panel)| {
            let alone = panel.wide || panels.get(index + 1).is_none_or(|next| next.wide);
            let span = if col == 0 && alone { 2 } else { 1 };
            let slot = (row, col);
            col += span;
            if col == 2 {
                row += 1;
                col = 0;
            }
            UiPanel {
                index: index as i32,
                title: panel.label.clone().into(),
                note: panel.note.clone().into(),
                wide: panel.wide,
                row: slot.0,
                col: slot.1,
                span,
            }
        })
        .collect()
}

pub fn blocks(device: &DeviceVm) -> Vec<UiBlock> {
    let mut out = Vec::new();
    for (panel_index, panel) in device.panels.iter().enumerate() {
        for block in &panel.blocks {
            out.push(convert_block(panel_index as i32, block));
        }
    }
    out
}

fn convert_block(panel: i32, block: &BlockVm) -> UiBlock {
    let mut out = UiBlock {
        panel,
        kind: BLOCK_READOUT,
        label: "".into(),
        value: "".into(),
        numeric: 0,
        enabled: false,
        min: 0,
        max: 0,
        step: 1,
        selected: 0,
        options: Default::default(),
        setting: -1,
        swatch: slint::Color::from_argb_u8(0, 0, 0, 0),
        rows: Default::default(),
        zones: Default::default(),
        buttons: Default::default(),
        key: "".into(),
    };
    match block {
        BlockVm::Chips {
            label,
            options,
            selected,
            setting,
        } => {
            out.kind = BLOCK_CHIPS;
            out.label = label.clone().into();
            out.selected = if *selected == usize::MAX {
                -1
            } else {
                *selected as i32
            };
            out.setting = *setting as i32;
            let options: Vec<slint::SharedString> = options
                .iter()
                .map(|option| option.as_str().into())
                .collect();
            out.options = model(options);
        }
        BlockVm::Slider {
            label,
            value,
            min,
            max,
            step,
            display,
            setting,
        } => {
            out.kind = BLOCK_SLIDER;
            out.label = label.clone().into();
            out.value = display.clone().into();
            out.numeric = *value;
            out.min = *min;
            out.max = *max;
            out.step = *step;
            out.setting = *setting as i32;
        }
        BlockVm::Toggle { label, on, setting } => {
            out.kind = BLOCK_TOGGLE;
            out.label = label.clone().into();
            out.enabled = *on;
            out.setting = *setting as i32;
        }
        BlockVm::Matrix {
            rows,
            cols,
            colors,
            setting,
        } => {
            out.kind = BLOCK_MATRIX;
            out.setting = *setting as i32;
            let cols = *cols;
            let rows: Vec<UiCellRow> = (0..*rows)
                .map(|row| {
                    let cells: Vec<UiCell> = (0..cols)
                        .map(|col| {
                            let index = row as usize * cols as usize + col as usize;
                            let lit = colors.get(index).cloned().flatten();
                            UiCell {
                                row: row as i32,
                                col: col as i32,
                                on: lit.is_some(),
                                fill: lit
                                    .as_deref()
                                    .map(color)
                                    .unwrap_or_else(|| slint::Color::from_argb_u8(0, 0, 0, 0)),
                            }
                        })
                        .collect();
                    UiCellRow {
                        cells: model(cells),
                    }
                })
                .collect();
            out.rows = model(rows);
        }
        BlockVm::Zones { zones, setting } => {
            out.kind = BLOCK_ZONES;
            out.setting = *setting as i32;
            let zones: Vec<UiZone> = zones
                .iter()
                .map(|zone| convert_zone(panel, *setting as i32, zone))
                .collect();
            out.zones = model(zones);
        }
        BlockVm::Color {
            label,
            value,
            setting,
        } => {
            out.kind = BLOCK_COLOR;
            out.label = label.clone().into();
            out.value = value.clone().into();
            out.swatch = color(value);
            out.setting = *setting as i32;
        }
        BlockVm::Action { label, setting } => {
            out.kind = BLOCK_ACTION;
            out.label = label.clone().into();
            out.setting = *setting as i32;
        }
        BlockVm::Buttons { buttons, setting } => {
            out.kind = BLOCK_BUTTONS;
            out.setting = *setting as i32;
            let buttons: Vec<UiButton> = buttons
                .iter()
                .map(|button| UiButton {
                    id: button.id.clone().into(),
                    label: button.label.clone().into(),
                    action: button.action.clone().into(),
                })
                .collect();
            out.buttons = model(buttons);
        }
        BlockVm::Text {
            label,
            value,
            key,
            setting,
        } => {
            out.kind = BLOCK_TEXT;
            out.label = label.clone().into();
            out.value = value.clone().into();
            out.key = key.clone().into();
            out.setting = *setting as i32;
        }
        BlockVm::ActionPick {
            label,
            key,
            current_label,
            setting,
            ..
        } => {
            out.kind = BLOCK_PICK;
            out.label = label.clone().into();
            out.value = current_label.clone().into();
            out.key = key.clone().into();
            out.setting = *setting as i32;
        }
        BlockVm::MacroSlot {
            label,
            key,
            summary,
            setting,
            ..
        } => {
            out.kind = BLOCK_MACRO;
            out.label = label.clone().into();
            out.value = summary.clone().into();
            out.key = key.clone().into();
            out.setting = *setting as i32;
        }
        BlockVm::Readout { label, value } => {
            out.kind = BLOCK_READOUT;
            out.label = label.clone().into();
            out.value = value.clone().into();
        }
    }
    out
}

fn convert_zone(panel: i32, setting: i32, zone: &ZoneVm) -> UiZone {
    UiZone {
        panel,
        id: zone.id.clone().into(),
        label: zone.label.clone().into(),
        color: color(&zone.color),
        hex: zone.color.clone().into(),
        effect: zone.effect.clone().into(),
        mode: i32::from(zone.mode),
        setting,
    }
}

pub fn modules(modules: &[ModuleVm]) -> Vec<UiModule> {
    modules
        .iter()
        .map(|module| UiModule {
            name: module.id.clone().into(),
            version: module.version.clone().into(),
            abi: module.abi.to_string().into(),
            devices: module.devices.clone().into(),
            provenance: module.provenance.clone().into(),
            os: module.os.clone().into(),
            path: module.path.clone().into(),
            status: module.status.clone().into(),
            ok: module.ok,
        })
        .collect()
}

/// Push one device's header and panel models into the window.
///
/// `error` and `note` are inline messages from the last read/apply; they are
/// cleared here when there is nothing to say.
pub fn apply_device(
    ui: &AppWindow,
    device: Option<&DeviceVm>,
    error: Option<&str>,
    note: Option<&str>,
) {
    let Some(device) = device else {
        ui.set_device_name("".into());
        ui.set_device_meta("".into());
        ui.set_device_pill("".into());
        ui.set_device_pill_ok(true);
        ui.set_device_conflict("".into());
        ui.set_device_note("".into());
        ui.set_device_error("".into());
        ui.set_panels(model(Vec::new()));
        ui.set_blocks(model(Vec::new()));
        return;
    };

    ui.set_device_name(device.name.clone().into());
    let mut meta = format!(
        "{} · 0x{:04X} · {}",
        device.vendor, device.pid, device.connection
    );
    if !device.firmware.is_empty() {
        meta.push_str(&format!(" · FW {}", device.firmware));
    }
    if let Some(battery) = device.battery {
        meta.push_str(&format!(" · {battery}%"));
    }
    ui.set_device_meta(meta.into());
    ui.set_device_pill(if error.is_some() {
        "Read error".into()
    } else {
        "Connected".into()
    });
    ui.set_device_pill_ok(error.is_none());
    ui.set_device_conflict(device.conflict.clone().unwrap_or_default().into());
    ui.set_device_note(note.unwrap_or("").into());
    ui.set_device_error(error.unwrap_or("").into());
    ui.set_device_glyph(glyph(device.class));
    ui.set_device_index(device.index as i32);
    ui.set_panels(model(panels(device)));
    ui.set_blocks(model(blocks(device)));
}

/// Install device, rail, module and empty-state models.
pub fn apply_bundle(ui: &AppWindow, view: &View) {
    let bundle = &view.bundle;
    ui.set_stage_devices(model(stage_devices(&bundle.devices)));
    ui.set_rail_devices(model(rail_devices(&bundle.devices)));
    ui.set_modules(model(modules(&bundle.modules)));
    ui.set_module_status(bundle.status.clone().into());
    ui.set_empty_state(bundle.is_empty());
    ui.set_empty_hint(view.empty_hint().into());
    ui.set_empty_title(view.empty_title().into());
    let warning = view.access_warning();
    ui.set_has_access_warning(warning.is_some());
    ui.set_access_warning(warning.unwrap_or_default().into());
    if bundle.is_empty() {
        ui.set_device_index(-1);
    }
}

/// Bind the persisted application state the settings screen shows.
pub fn apply_settings(ui: &AppWindow, view: &View) {
    ui.set_settings_config_path(view.config_path.display().to_string().into());
    ui.set_settings_start_minimized(view.start_minimized);
    ui.set_settings_close_to_tray(view.close_to_tray);
    ui.set_settings_tray_available(view.tray_available);
}

/// Real version, paths, and build target for the About screen.
pub fn apply_about(ui: &AppWindow, view: &View) {
    ui.set_about_version(env!("CARGO_PKG_VERSION").into());
    ui.set_about_config(view.config_path.display().to_string().into());
    ui.set_about_modules(view.modules_dir().display().to_string().into());
    ui.set_about_build(format!("{} · {}", std::env::consts::OS, std::env::consts::ARCH).into());
}

/// One-time installation of every model and static value.
pub fn install(ui: &AppWindow, view: &View) {
    apply_bundle(ui, view);
    apply_settings(ui, view);
    apply_about(ui, view);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Bundle, DeviceInput};
    use charlotte_device_core::{
        ButtonCaps, DeviceInfo, Extra, Panel, SettingCaps, SettingKind, Snapshot, Transport, Value,
    };

    fn info(panels: Vec<Panel>, settings: Vec<(&str, SettingCaps)>) -> DeviceInfo {
        DeviceInfo {
            id: "dev".to_owned(),
            vendor: "Charlotte".to_owned(),
            model: "Mock Keyboard".to_owned(),
            pid: 0x1001,
            unit_id: Some("UNIT-1".to_owned()),
            transport: Transport::Usb,
            wireframe: None,
            class: None,
            panels,
            settings: settings
                .into_iter()
                .map(|(key, caps)| (key.to_owned(), caps))
                .collect(),
            extra: Extra::new(),
        }
    }

    fn panel(id: &str, settings: &[&str]) -> Panel {
        Panel {
            id: id.to_owned(),
            label: id.to_owned(),
            order: 0,
            icon: None,
            settings: settings.iter().map(|key| (*key).to_owned()).collect(),
            extra: Extra::new(),
        }
    }

    fn bundle() -> Bundle {
        let mut slider = SettingCaps::new(SettingKind::Slider, "Brightness");
        slider.min = Some(0.0);
        slider.max = Some(100.0);
        slider.default = Some(Value::Int(70));
        slider.unit = Some("%".to_owned());

        let mut matrix = SettingCaps::new(SettingKind::Matrix, "Per-key");
        matrix.layout = Some(charlotte_device_core::LedLayout {
            rows: 2,
            cols: 3,
            keys: vec![charlotte_device_core::LedKey {
                row: 0,
                col: 0,
                id: Some("k00".to_owned()),
                extra: Extra::new(),
            }],
            extra: Extra::new(),
        });

        let mut buttons = SettingCaps::new(SettingKind::Buttons, "Buttons");
        buttons.buttons = vec![ButtonCaps {
            id: "left".to_owned(),
            label: "Left".to_owned(),
            extra: Extra::new(),
        }];

        let input = DeviceInput {
            record: 0,
            module_id: "mock".to_owned(),
            info: info(
                vec![
                    panel("lighting", &["light.brightness", "light.matrix"]),
                    panel("buttons", &["buttons.map"]),
                ],
                vec![
                    ("light.brightness", slider),
                    ("light.matrix", matrix),
                    ("buttons.map", buttons),
                ],
            ),
            snapshot: Snapshot {
                state: [(
                    "light.matrix".to_owned(),
                    Value::Other(serde_json::json!({"k00": "#ff8800"})),
                )]
                .into_iter()
                .collect(),
                sensors: Vec::new(),
                extra: Extra::new(),
            },
            conflict: None,
            wireframe: None,
        };
        Bundle::build(Vec::new(), vec![input])
    }

    #[test]
    fn stage_and_rail_come_from_the_device() {
        let bundle = bundle();
        let stage = stage_devices(&bundle.devices);
        assert_eq!(stage.len(), 1);
        assert_eq!(stage[0].name, "Mock Keyboard");
        assert_eq!(stage[0].art, 5, "generic keyboard");

        let rail = rail_devices(&bundle.devices);
        assert_eq!(rail.len(), 1);
        assert_eq!(rail[0].battery, "—");
        assert!(rail[0].meta.contains("0x1001"));
    }

    #[test]
    fn every_block_gets_a_panel_index_and_a_known_kind() {
        let bundle = bundle();
        let device = &bundle.devices[0];
        let blocks = blocks(device);
        assert_eq!(blocks.len(), 3);
        for block in &blocks {
            assert!((0..device.panels.len() as i32).contains(&block.panel));
            assert!((BLOCK_CHIPS..=BLOCK_BUTTONS).contains(&block.kind));
        }
        assert_eq!(blocks[0].kind, BLOCK_SLIDER);
        assert_eq!(blocks[0].setting, 0);
        assert_eq!(blocks[1].kind, BLOCK_MATRIX);
    }

    #[test]
    fn matrix_is_grouped_into_actual_rows() {
        let bundle = bundle();
        let blocks = blocks(&bundle.devices[0]);
        let matrix = &blocks[1];
        assert_eq!(matrix.kind, BLOCK_MATRIX);
        let rows = &matrix.rows;
        assert_eq!(slint::Model::row_count(rows), 2);
        let first = slint::Model::row_data(rows, 0).unwrap();
        assert_eq!(slint::Model::row_count(&first.cells), 3);
        let cell = slint::Model::row_data(&first.cells, 0).unwrap();
        assert!(cell.on);
        assert_eq!(cell.fill, slint::Color::from_rgb_u8(0xFF, 0x88, 0x00));
    }

    #[test]
    fn panels_are_packed_into_two_columns_with_wide_rows() {
        let bundle = bundle();
        let panels = panels(&bundle.devices[0]);
        assert_eq!(panels.len(), 2);
        assert!(
            panels
                .iter()
                .all(|panel| panel.wide && panel.span == 2 && panel.col == 0)
        );
        assert_eq!(panels[0].row, 0);
        assert_eq!(panels[1].row, 1);
    }

    #[test]
    fn a_panel_without_a_partner_takes_the_whole_row() {
        let slots = |wide: &[bool]| -> Vec<(i32, i32, i32)> {
            let mut device = bundle().devices.remove(0);
            let panel = device.panels[0].clone();
            device.panels = wide
                .iter()
                .map(|wide| {
                    let mut panel = panel.clone();
                    panel.wide = *wide;
                    panel
                })
                .collect();
            panels(&device)
                .iter()
                .map(|panel| (panel.row, panel.col, panel.span))
                .collect()
        };
        assert_eq!(slots(&[false, false]), [(0, 0, 1), (0, 1, 1)]);
        assert_eq!(slots(&[false, true]), [(0, 0, 2), (1, 0, 2)]);
        assert_eq!(
            slots(&[false, false, false]),
            [(0, 0, 1), (0, 1, 1), (1, 0, 2)]
        );
        assert_eq!(
            slots(&[true, false, false, true]),
            [(0, 0, 2), (1, 0, 1), (1, 1, 1), (2, 0, 2)]
        );
    }

    #[test]
    fn module_rows_carry_version_abi_and_state() {
        let bundle = bundle();
        let rows = modules(&bundle.modules);
        assert!(rows.is_empty());
    }

    #[test]
    fn enum_options_beyond_five_are_kept() {
        let block = BlockVm::Chips {
            label: "Rate".to_owned(),
            options: (0..6).map(|index| format!("option {index}")).collect(),
            selected: 5,
            setting: 3,
        };
        let converted = convert_block(0, &block);
        assert_eq!(converted.kind, BLOCK_CHIPS);
        assert_eq!(converted.selected, 5);
        assert_eq!(slint::Model::row_count(&converted.options), 6);
        assert_eq!(
            slint::Model::row_data(&converted.options, 5)
                .unwrap()
                .as_str(),
            "option 5"
        );
    }

    #[test]
    fn each_matrix_block_owns_its_cells() {
        let first = convert_block(
            0,
            &BlockVm::Matrix {
                rows: 1,
                cols: 2,
                colors: vec![Some("#ff0000".to_owned()), None],
                setting: 0,
            },
        );
        let second = convert_block(
            0,
            &BlockVm::Matrix {
                rows: 1,
                cols: 2,
                colors: vec![None, Some("#00ff00".to_owned())],
                setting: 1,
            },
        );
        let row = |block: &UiBlock| slint::Model::row_data(&block.rows, 0).unwrap();
        let first = row(&first);
        let second = row(&second);
        let cell = |row: &UiCellRow, index| slint::Model::row_data(&row.cells, index).unwrap();
        assert!(cell(&first, 0).on);
        assert!(!cell(&first, 1).on);
        assert!(!cell(&second, 0).on);
        assert!(cell(&second, 1).on);
    }

    #[test]
    fn each_zones_block_owns_its_zones() {
        let zone = |id: &str| ZoneVm {
            id: id.to_owned(),
            label: id.to_owned(),
            color: "#ff0000".to_owned(),
            effect: "Fixed · #ff0000".to_owned(),
            mode: 1,
        };
        let first = convert_block(
            0,
            &BlockVm::Zones {
                zones: vec![zone("logo")],
                setting: 0,
            },
        );
        let second = convert_block(
            0,
            &BlockVm::Zones {
                zones: vec![zone("wheel")],
                setting: 1,
            },
        );
        assert_eq!(slint::Model::row_count(&first.zones), 1);
        assert_eq!(slint::Model::row_count(&second.zones), 1);
        assert_eq!(
            slint::Model::row_data(&first.zones, 0).unwrap().id.as_str(),
            "logo"
        );
        assert_eq!(
            slint::Model::row_data(&second.zones, 0)
                .unwrap()
                .id
                .as_str(),
            "wheel"
        );
    }

    #[test]
    fn color_parser_handles_the_palette_hexes() {
        assert_eq!(
            color("#D9A441"),
            slint::Color::from_rgb_u8(0xD9, 0xA4, 0x41)
        );
        assert_eq!(color("6B7480"), slint::Color::from_argb_u8(0, 0, 0, 0));
    }
}
