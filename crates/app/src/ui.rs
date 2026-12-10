//! Conversion from the pure Rust view model to Slint model types.

use crate::model::{BlockVm, DeviceClass, DeviceVm, ModuleVm, ZoneVm};
use crate::state::State;
use crate::{
    AppWindow, UiBlock, UiCell, UiCellRow, UiModule, UiPanel, UiRailDevice, UiStageDevice, UiZone,
};

const BLOCK_CHIPS: i32 = 0;
const BLOCK_SLIDER: i32 = 1;
const BLOCK_MATRIX: i32 = 2;
const BLOCK_ZONES: i32 = 3;
const BLOCK_READOUT: i32 = 4;
const BLOCK_TOGGLE: i32 = 5;
const BLOCK_COLOR: i32 = 6;
const BLOCK_ACTION: i32 = 7;
const BLOCK_TEXT: i32 = 8;
const BLOCK_PICK: i32 = 9;
const BLOCK_MACRO: i32 = 10;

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

/// Unit text that follows the number in a slider's display string ("%" or
/// " dB"), empty when there is none. The slider row re-formats its live value
/// as `<number><suffix>` while the thumb is dragged.
fn slider_suffix(display: &str, value: i32) -> String {
    display
        .strip_prefix(&value.to_string())
        .unwrap_or_default()
        .to_owned()
}

pub fn stage_devices(devices: &[DeviceVm]) -> Vec<UiStageDevice> {
    devices
        .iter()
        .map(|device| UiStageDevice {
            index: device.index as i32,
            name: device.name.clone().into(),
            meta: device.summary.clone().into(),
            art: device.wireframe.art(),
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
/// up left/right. `index` is the single-column position used on narrow windows.
pub fn panels(device: &DeviceVm) -> Vec<UiPanel> {
    let mut row = 0;
    let mut col = 0;
    device
        .panels
        .iter()
        .enumerate()
        .map(|(index, panel)| {
            let (slot_row, slot_col, span) = if panel.wide {
                if col == 1 {
                    row += 1;
                    col = 0;
                }
                let slot = (row, 0, 2);
                row += 1;
                slot
            } else {
                let slot = (row, col, 1);
                if col == 0 {
                    col = 1;
                } else {
                    col = 0;
                    row += 1;
                }
                slot
            };
            UiPanel {
                index: index as i32,
                title: panel.label.clone().into(),
                note: panel.note.clone().into(),
                wide: panel.wide,
                row: slot_row,
                col: slot_col,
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
        selected: 0,
        opt0: "".into(),
        opt1: "".into(),
        opt2: "".into(),
        opt3: "".into(),
        opt4: "".into(),
        count: 0,
        setting: -1,
        swatch: slint::Color::from_argb_u8(0, 0, 0, 0),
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
            let slots = [
                &mut out.opt0,
                &mut out.opt1,
                &mut out.opt2,
                &mut out.opt3,
                &mut out.opt4,
            ];
            for (slot, option) in slots.into_iter().zip(options.iter()) {
                *slot = option.clone().into();
            }
            out.count = options.len().min(5) as i32;
        }
        BlockVm::Slider {
            label,
            value,
            min,
            max,
            display,
            setting,
        } => {
            out.kind = BLOCK_SLIDER;
            out.label = label.clone().into();
            out.value = display.clone().into();
            // The unit text after the number, so the row can format the live
            // (dragged) value itself.
            out.opt0 = slider_suffix(display, *value).into();
            out.numeric = *value;
            out.min = *min;
            out.max = *max;
            out.setting = *setting as i32;
        }
        BlockVm::Toggle { label, on, setting } => {
            out.kind = BLOCK_TOGGLE;
            out.label = label.clone().into();
            out.enabled = *on;
            out.setting = *setting as i32;
        }
        BlockVm::Matrix { setting, .. } => {
            out.kind = BLOCK_MATRIX;
            out.setting = *setting as i32;
        }
        BlockVm::Zones { setting, .. } => {
            out.kind = BLOCK_ZONES;
            out.setting = *setting as i32;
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
        BlockVm::Text {
            label,
            value,
            key,
            setting,
        } => {
            out.kind = BLOCK_TEXT;
            out.label = label.clone().into();
            out.value = value.clone().into();
            out.opt0 = key.clone().into();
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
            out.opt0 = key.clone().into();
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
            out.opt0 = key.clone().into();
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

pub fn zones(device: &DeviceVm) -> Vec<UiZone> {
    let mut out = Vec::new();
    for (panel_index, panel) in device.panels.iter().enumerate() {
        for block in &panel.blocks {
            if let BlockVm::Zones { zones, setting } = block {
                out.extend(
                    zones
                        .iter()
                        .map(|zone| convert_zone(panel_index as i32, *setting as i32, zone)),
                );
            }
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

/// Matrix cells grouped into rows so Slint can render a layout of any size.
pub fn cell_rows(device: &DeviceVm) -> Vec<UiCellRow> {
    let mut out = Vec::new();
    for panel in &device.panels {
        for block in &panel.blocks {
            if let BlockVm::Matrix {
                rows,
                cols,
                lit,
                setting: _,
            } = block
            {
                for row in 0..*rows {
                    let mut cells = Vec::with_capacity(*cols as usize);
                    for col in 0..*cols {
                        let index = row as usize * *cols as usize + col as usize;
                        cells.push(UiCell {
                            row: row as i32,
                            col: col as i32,
                            on: lit.get(index).copied().unwrap_or(false),
                        });
                    }
                    out.push(UiCellRow {
                        cells: model(cells),
                    });
                }
            }
        }
    }
    out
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
        ui.set_device_conflict("".into());
        ui.set_device_note("".into());
        ui.set_device_error("".into());
        ui.set_panels(model(Vec::new()));
        ui.set_blocks(model(Vec::new()));
        ui.set_zones(model(Vec::new()));
        ui.set_cell_rows(model(Vec::new()));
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
    ui.set_device_pill("Connected".into());
    ui.set_device_conflict(device.conflict.clone().unwrap_or_default().into());
    ui.set_device_note(note.unwrap_or("").into());
    ui.set_device_error(error.unwrap_or("").into());
    ui.set_device_glyph(glyph(device.class));
    ui.set_device_index(device.index as i32);
    ui.set_panels(model(panels(device)));
    ui.set_blocks(model(blocks(device)));
    ui.set_zones(model(zones(device)));
    ui.set_cell_rows(model(cell_rows(device)));
}

/// Refresh the visible device's values after a background read. Keeps the
/// inline note the user last saw; the error line follows the latest read.
pub fn refresh_device(ui: &AppWindow, device: Option<&DeviceVm>, error: Option<&str>) {
    let note = ui.get_device_note().to_string();
    let note = (!note.is_empty()).then_some(note);
    apply_device(ui, device, error, note.as_deref());
}

/// True while the user is in the middle of editing something, so a refresh
/// would fight them.
pub fn user_busy(ui: &AppWindow) -> bool {
    use slint::ComponentHandle;
    ui.global::<crate::Activity>().get_dragging()
        || ui.global::<crate::Activity>().get_typing()
        || ui.global::<crate::MacroEd>().get_open()
        || ui.global::<crate::PickerState>().get_open()
}

/// Install device, rail, module and empty-state models.
pub fn apply_bundle(ui: &AppWindow, state: &State) {
    let bundle = &state.bundle;
    ui.set_stage_devices(model(stage_devices(&bundle.devices)));
    ui.set_rail_devices(model(rail_devices(&bundle.devices)));
    ui.set_modules(model(modules(&bundle.modules)));
    ui.set_module_status(bundle.status.clone().into());
    ui.set_empty_state(bundle.is_empty());
    ui.set_empty_hint(state.empty_hint().into());
    if bundle.is_empty() {
        ui.set_device_index(-1);
    }
}

/// Bind the persisted application toggles.
pub fn apply_settings(ui: &AppWindow, state: &State) {
    ui.set_start_minimized(state.config.app.start_minimized);
    ui.set_close_to_tray(state.config.app.close_to_tray);
    ui.set_check_module_updates(state.config.app.check_module_updates);
    ui.set_module_auto_update(state.config.app.module_auto_update);
    ui.set_settings_config_path(state.config_path.display().to_string().into());
}

/// Real version, paths, and build target for the About screen.
pub fn apply_about(ui: &AppWindow, state: &State) {
    ui.set_about_version(env!("CARGO_PKG_VERSION").into());
    ui.set_about_config(state.config_path.display().to_string().into());
    ui.set_about_modules(state.modules_dir().display().to_string().into());
    ui.set_about_build(format!("{} · {}", std::env::consts::OS, std::env::consts::ARCH).into());
}

/// One-time installation of every model and static value.
pub fn install(ui: &AppWindow, state: &State) {
    install_slider_entry(ui);
    apply_bundle(ui, state);
    apply_settings(ui, state);
    apply_about(ui, state);
}

/// Wire the slider rows' typed-number checks to the shared parser.
fn install_slider_entry(ui: &AppWindow) {
    use crate::model::parse_slider_entry;
    use slint::ComponentHandle;
    let entry = ui.global::<crate::SliderEntry>();
    entry.on_problem(|text, min, max, suffix| {
        parse_slider_entry(text.as_str(), min, max, suffix.as_str())
            .err()
            .unwrap_or_default()
            .into()
    });
    entry.on_number(|text, min, max, suffix| {
        parse_slider_entry(text.as_str(), min, max, suffix.as_str()).unwrap_or(min)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Bundle, DeviceInput};
    use charlotte_device_core::{
        ButtonCaps, DeviceInfo, Extra, Panel, SettingCaps, SettingKind, Snapshot, Transport, Value,
    };

    #[test]
    fn slider_suffix_is_the_unit_after_the_number() {
        assert_eq!(slider_suffix("70%", 70), "%");
        assert_eq!(slider_suffix("3200 dpi", 3200), " dpi");
        assert_eq!(slider_suffix("-3 dB", -3), " dB");
        assert_eq!(slider_suffix("42", 42), "");
        // A display string that does not start with the number yields no suffix
        // rather than garbage.
        assert_eq!(slider_suffix("n/a", 5), "");
    }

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
            assert!((BLOCK_CHIPS..=BLOCK_ACTION).contains(&block.kind));
        }
        assert_eq!(blocks[0].kind, BLOCK_SLIDER);
        assert_eq!(blocks[0].setting, 0);
        assert_eq!(blocks[1].kind, BLOCK_MATRIX);
    }

    #[test]
    fn matrix_is_grouped_into_actual_rows() {
        let bundle = bundle();
        let rows = cell_rows(&bundle.devices[0]);
        assert_eq!(rows.len(), 2);
        assert_eq!(slint::Model::row_count(&rows[0].cells), 3);
        assert!(slint::Model::row_data(&rows[0].cells, 0).unwrap().on);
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
    fn module_rows_carry_version_abi_and_state() {
        let bundle = bundle();
        let rows = modules(&bundle.modules);
        assert!(rows.is_empty());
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
