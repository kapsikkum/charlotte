//! View model for the Slint shell.
//!
//! Everything here is derived from live module data: `DeviceInfo`, the device's
//! current `Snapshot`, and the `ModuleManifest` values reported by the host.
//! There is no static sample set. The types are plain Rust with no Slint or HID
//! dependency so the model can be unit-tested headlessly.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use charlotte_device_core::{
    Change, DeviceInfo, ModuleManifest, Panel, SettingCaps, SettingKind, Snapshot, Transport, Value,
};
use serde_json::{Map as JsonMap, Value as JsonValue};

use crate::macros::{MacroDraft, MacroSpec};

/// Navigation indices used by the `nav` callback.
pub const VIEW_DEVICES: i32 = 0;
#[allow(dead_code)]
pub const VIEW_SETTINGS: i32 = 1;
#[allow(dead_code)]
pub const VIEW_MODULES: i32 = 2;
#[allow(dead_code)]
pub const VIEW_ABOUT: i32 = 3;
/// Internal view reached by opening a device; not shown in the nav rail.
pub const VIEW_DEVICE: i32 = 4;

/// Fallback swatch used when a colour setting has no declared default.
pub const ACCENT_HEX: &str = "#D9A441";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceClass {
    Laptop,
    Keyboard,
    Mouse,
    Headset,
    Microphone,
}

impl DeviceClass {
    /// Glyph index understood by the Slint `Glyph` component.
    pub fn glyph(self) -> i32 {
        match self {
            DeviceClass::Laptop => 0,
            DeviceClass::Keyboard => 1,
            DeviceClass::Mouse => 2,
            DeviceClass::Headset => 3,
            DeviceClass::Microphone => 5,
        }
    }

    /// Stage order: laptop, keyboard, mouse, headset, microphone.
    pub fn rank(self) -> u8 {
        match self {
            DeviceClass::Laptop => 0,
            DeviceClass::Keyboard => 1,
            DeviceClass::Mouse => 2,
            DeviceClass::Headset => 3,
            DeviceClass::Microphone => 4,
        }
    }

    /// Fallback wireframe for a class with no specific art.
    pub fn generic_wireframe(self) -> Wireframe {
        match self {
            DeviceClass::Laptop => Wireframe::GenericLaptop,
            DeviceClass::Keyboard => Wireframe::GenericKeyboard,
            DeviceClass::Mouse => Wireframe::GenericMouse,
            DeviceClass::Headset => Wireframe::GenericHeadset,
            DeviceClass::Microphone => Wireframe::GenericMicrophone,
        }
    }
}

/// Art selector for the stage. The Slint file maps each variant to one of the
/// SVGs shipped next to the UI or in `modules/*/wireframes/generic`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wireframe {
    Blade,
    G512,
    G502,
    G933,
    GenericLaptop,
    GenericKeyboard,
    GenericMouse,
    GenericHeadset,
    GenericMicrophone,
}

impl Wireframe {
    pub fn art(self) -> i32 {
        match self {
            Wireframe::Blade => 0,
            Wireframe::G512 => 1,
            Wireframe::G502 => 2,
            Wireframe::G933 => 3,
            Wireframe::GenericLaptop => 4,
            Wireframe::GenericKeyboard => 5,
            Wireframe::GenericMouse => 6,
            Wireframe::GenericHeadset => 7,
            Wireframe::GenericMicrophone => 8,
        }
    }
}

/// One setting as declared by a module, in render order.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingVm {
    /// Module-scoped setting key (`dpi.x`, `light.brightness`).
    pub key: String,
    /// Position of the owning panel in [`DeviceVm::panels`].
    pub panel: usize,
    /// Human label used in inline messages.
    pub label: String,
    /// Index into the host-side record list of the device unit that owns this
    /// setting. Differs between settings once cards from several modules are
    /// merged.
    pub record: usize,
}

/// Fixed widget vocabulary from PLAN 3.4. Every interactive block carries the
/// index of the setting it edits.
#[derive(Clone, Debug, PartialEq)]
pub enum BlockVm {
    Chips {
        label: String,
        options: Vec<String>,
        selected: usize,
        setting: usize,
    },
    Slider {
        label: String,
        value: i32,
        min: i32,
        max: i32,
        display: String,
        setting: usize,
    },
    Toggle {
        label: String,
        on: bool,
        setting: usize,
    },
    Matrix {
        rows: u16,
        cols: u16,
        lit: Vec<bool>,
        setting: usize,
    },
    Zones {
        zones: Vec<ZoneVm>,
        setting: usize,
    },
    Color {
        label: String,
        value: String,
        setting: usize,
    },
    Action {
        label: String,
        setting: usize,
    },
    Readout {
        label: String,
        value: String,
    },
    /// One editable text entry (`key` is the entry id inside the setting's
    /// map). Committed as `key=text`.
    Text {
        label: String,
        value: String,
        key: String,
        setting: usize,
    },
    /// One button whose action is chosen from the module's declared choices.
    ActionPick {
        label: String,
        /// Button id inside the setting's map; committed `key=value`.
        key: String,
        /// Name of the action now assigned.
        current_label: String,
        /// Raw value now assigned, for highlighting it in the picker.
        current: String,
        choices: Arc<Vec<ChoiceVm>>,
        /// Key names the module accepts; empty when it did not declare any.
        keys: Arc<Vec<String>>,
        /// Example of a custom value, shown as the placeholder.
        hint: String,
        setting: usize,
    },
    /// One macro slot, opened in the macro editor.
    MacroSlot {
        label: String,
        key: String,
        summary: String,
        spec: Arc<MacroSpec>,
        draft: MacroDraft,
        setting: usize,
    },
}

/// One selectable action: the value sent to the module and its display name.
#[derive(Clone, Debug, PartialEq)]
pub struct ChoiceVm {
    pub value: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ZoneVm {
    /// Stable module id used when writing an effect back.
    pub id: String,
    pub label: String,
    /// `#RRGGBB` or empty when the module reports no colour.
    pub color: String,
    /// Shown in the right-hand slot: effect name and colour, or "—".
    pub effect: String,
    /// Effect mode byte, 0 when the module reports no effect.
    pub mode: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PanelVm {
    pub id: String,
    pub label: String,
    /// Small right-aligned note ("per-key", "2 zones", …).
    pub note: String,
    /// Wide panels span both columns of the panel grid.
    pub wide: bool,
    pub blocks: Vec<BlockVm>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceVm {
    /// Index into the host-side record list of the primary unit. Not shown in
    /// the UI.
    pub record: usize,
    /// Every record merged into this card, primary first.
    pub records: Vec<usize>,
    /// Every module contributing to this card, primary first.
    pub modules: Vec<String>,
    pub index: usize,
    pub module: String,
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub pid: u16,
    pub firmware: String,
    /// "wired" or "receiver slot N".
    pub connection: String,
    pub battery: Option<u8>,
    pub class: DeviceClass,
    pub wireframe: Wireframe,
    /// Short capability summary under the wireframe on the stage.
    pub summary: String,
    /// Running vendor app that can overwrite this device's settings.
    pub conflict: Option<String>,
    pub panels: Vec<PanelVm>,
    pub settings: Vec<SettingVm>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModuleVm {
    pub id: String,
    pub version: String,
    pub abi: u32,
    /// Device count text, or "—" when not enumerated.
    pub devices: String,
    pub provenance: String,
    pub os: String,
    pub path: String,
    pub status: String,
    pub ok: bool,
}

/// Live device input: identity, capabilities, current state, conflict owner.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInput {
    pub record: usize,
    pub module_id: String,
    pub info: DeviceInfo,
    pub snapshot: Snapshot,
    pub conflict: Option<String>,
}

/// Everything the shell renders in one snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct Bundle {
    pub devices: Vec<DeviceVm>,
    pub modules: Vec<ModuleVm>,
    /// Modules screen status line.
    pub status: String,
}

impl Bundle {
    /// Build a bundle from live host data. An empty module list is a valid,
    /// honest empty state and produces an empty device list.
    pub fn build(modules: Vec<ModuleVm>, devices: Vec<DeviceInput>) -> Self {
        let mut vms: Vec<DeviceVm> = devices.iter().map(device_vm).collect();
        vms = merge_across_modules(vms);
        vms.sort_by(|a, b| {
            a.class
                .rank()
                .cmp(&b.class.rank())
                .then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                })
                .then_with(|| a.id.cmp(&b.id))
        });
        for (index, vm) in vms.iter_mut().enumerate() {
            vm.index = index;
        }
        let status = module_status(&modules, vms.len());
        Self {
            devices: vms,
            modules,
            status,
        }
    }

    pub fn device(&self, index: usize) -> Option<&DeviceVm> {
        self.devices.get(index)
    }

    #[allow(dead_code)]
    pub fn supported_count(&self) -> usize {
        self.devices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }
}

/// One-line summary for the Modules screen.
pub fn module_status(modules: &[ModuleVm], devices: usize) -> String {
    if modules.is_empty() {
        return "no modules found".to_owned();
    }
    let loaded = modules.iter().filter(|module| module.ok).count();
    let failed = modules
        .iter()
        .filter(|module| module.status.starts_with("failed"))
        .count();
    let mut status = if loaded == modules.len() {
        format!(
            "{} {}",
            modules.len(),
            if modules.len() == 1 {
                "module"
            } else {
                "modules"
            }
        )
    } else {
        format!("{loaded} of {} modules loaded", modules.len())
    };
    if failed > 0 {
        status.push_str(&format!(" · {failed} failed"));
    }
    status.push_str(&format!(
        " · {devices} {}",
        if devices == 1 { "device" } else { "devices" }
    ));
    status
}

// ---------------------------------------------------------------------------
// Live conversion
// ---------------------------------------------------------------------------

/// Class a module declared through `DeviceInfo.class`; unknown strings are ignored.
pub fn declared_class(class: Option<&str>) -> Option<DeviceClass> {
    match class?.to_ascii_lowercase().as_str() {
        "laptop" => Some(DeviceClass::Laptop),
        "keyboard" => Some(DeviceClass::Keyboard),
        "mouse" => Some(DeviceClass::Mouse),
        "headset" => Some(DeviceClass::Headset),
        "microphone" => Some(DeviceClass::Microphone),
        _ => None,
    }
}

/// Best-effort device class. Known PIDs win; otherwise the model string, then a
/// keyboard fallback so unknown devices still get a sensible glyph.
pub fn class_for(pid: u16, model: &str) -> DeviceClass {
    match pid {
        0x028a => return DeviceClass::Laptop,
        0xc33c => return DeviceClass::Keyboard,
        0xc099 => return DeviceClass::Mouse,
        0x0a5b => return DeviceClass::Headset,
        _ => {}
    }
    let name = model.to_ascii_lowercase();
    if name.contains("laptop") || name.contains("notebook") || name.contains("blade") {
        DeviceClass::Laptop
    } else if name.contains("keyboard") {
        DeviceClass::Keyboard
    } else if name.contains("mouse") {
        DeviceClass::Mouse
    } else if name.contains("headset") || name.contains("headphone") {
        DeviceClass::Headset
    } else if name.contains("microphone") {
        DeviceClass::Microphone
    } else {
        DeviceClass::Keyboard
    }
}

/// Known PIDs map to the copies under `ui/wireframes`; everything else gets the
/// generic art for its class.
pub fn wireframe_for(pid: u16, class: DeviceClass) -> Wireframe {
    match pid {
        0x028a => Wireframe::Blade,
        0xc33c => Wireframe::G512,
        0xc099 => Wireframe::G502,
        0x0a5b => Wireframe::G933,
        _ => class.generic_wireframe(),
    }
}

/// One module row. `status` is the host's `LoadState::label()`; `devices` is
/// the count returned by `enumerate`.
pub fn module_vm(
    manifest: &ModuleManifest,
    dir: &Path,
    status: &str,
    devices: Option<usize>,
) -> ModuleVm {
    let devices = match devices {
        None => "—".to_owned(),
        Some(0) => "0 devices".to_owned(),
        Some(1) => "1 device".to_owned(),
        Some(n) => format!("{n} devices"),
    };
    let os = if manifest.os.is_empty() {
        "any OS".to_owned()
    } else {
        manifest.os.join(", ")
    };
    let provenance = manifest
        .extra
        .get("provenance")
        .and_then(|value| value.as_str())
        .unwrap_or("—")
        .to_owned();
    ModuleVm {
        id: manifest.id.clone(),
        version: manifest.version.clone(),
        abi: manifest.abi,
        devices,
        provenance,
        os,
        path: dir.display().to_string(),
        status: status.to_owned(),
        ok: status == "loaded",
    }
}

fn device_vm(input: &DeviceInput) -> DeviceVm {
    let info = &input.info;
    let snapshot = &input.snapshot;
    let class =
        declared_class(info.class.as_deref()).unwrap_or_else(|| class_for(info.pid, &info.model));

    let panels_in_order = ordered_panels(&info.panels);
    let mut settings: Vec<SettingVm> = Vec::new();
    let mut setting_index: BTreeMap<String, usize> = BTreeMap::new();
    let mut panels: Vec<PanelVm> = Vec::new();

    for (panel_pos, panel) in panels_in_order.iter().enumerate() {
        for key in &panel.settings {
            if setting_index.contains_key(key) {
                continue;
            }
            setting_index.insert(key.clone(), settings.len());
            settings.push(SettingVm {
                key: key.clone(),
                panel: panel_pos,
                label: label_for(info.settings.get(key), key),
                record: input.record,
            });
        }
        panels.push(panel_vm(panel, &info.settings, snapshot, &setting_index));
    }

    // Settings that no panel names are still reachable: put them in an "Other"
    // panel instead of hiding them.
    let unlisted: Vec<String> = info
        .settings
        .keys()
        .filter(|key| !setting_index.contains_key(*key))
        .cloned()
        .collect();
    if !unlisted.is_empty() {
        let panel_pos = panels.len();
        let mut blocks = Vec::new();
        for key in &unlisted {
            let setting = settings.len();
            setting_index.insert(key.clone(), setting);
            settings.push(SettingVm {
                key: key.clone(),
                panel: panel_pos,
                label: label_for(info.settings.get(key), key),
                record: input.record,
            });
            let caps = info.settings.get(key).expect("key came from settings");
            blocks.extend(block_vms(
                caps,
                setting,
                snapshot.state.get(key),
                &snapshot.state,
            ));
        }
        panels.push(PanelVm {
            id: "other".to_owned(),
            label: "Other".to_owned(),
            note: String::new(),
            wide: blocks.len() >= 4,
            blocks,
        });
    }

    let summary = if panels.is_empty() {
        "no panels".to_owned()
    } else {
        panels
            .iter()
            .map(|panel| panel.label.to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join(" · ")
    };

    DeviceVm {
        record: input.record,
        records: vec![input.record],
        modules: vec![input.module_id.clone()],
        index: 0,
        module: input.module_id.clone(),
        id: info.id.clone(),
        name: display_name(&info.vendor, &info.model, &info.id),
        vendor: info.vendor.clone(),
        pid: info.pid,
        firmware: firmware(info, snapshot),
        connection: match info.transport {
            Transport::Usb => "wired".to_owned(),
            Transport::Receiver { slot } => format!("receiver slot {slot}"),
        },
        battery: battery(snapshot),
        class,
        wireframe: wireframe_for(info.pid, class),
        summary,
        conflict: input.conflict.clone(),
        panels,
        settings,
    }
}

/// The model name without a repeated vendor prefix: a module that reports
/// vendor "Acme" and model "Acme Foo" is shown as "Foo" under "Acme".
fn display_name(vendor: &str, model: &str, id: &str) -> String {
    let model = model.trim();
    if model.is_empty() {
        return id.to_owned();
    }
    let vendor = vendor.trim();
    if !vendor.is_empty()
        && let Some(head) = model.get(..vendor.len())
    {
        let rest = &model[vendor.len()..];
        if head.eq_ignore_ascii_case(vendor)
            && rest.starts_with(char::is_whitespace)
            && !rest.trim().is_empty()
        {
            return rest.trim().to_owned();
        }
    }
    model.to_owned()
}

impl BlockVm {
    /// Move the setting index this block edits, used when several cards are
    /// merged and the settings of the later ones follow the earlier ones.
    fn shift_setting(&mut self, by: usize) {
        match self {
            Self::Chips { setting, .. }
            | Self::Slider { setting, .. }
            | Self::Toggle { setting, .. }
            | Self::Matrix { setting, .. }
            | Self::Zones { setting, .. }
            | Self::Color { setting, .. }
            | Self::Action { setting, .. }
            | Self::Text { setting, .. }
            | Self::ActionPick { setting, .. }
            | Self::MacroSlot { setting, .. } => *setting += by,
            Self::Readout { .. } => {}
        }
    }
}

/// Fold `other` into `base`: panels with the same id (or label) are
/// concatenated, new panels are appended, and each setting keeps the record
/// of the unit that owns it so reads and writes stay with their own module.
fn merge_cards(base: &mut DeviceVm, other: DeviceVm) {
    let setting_offset = base.settings.len();
    let mut panel_slot: Vec<usize> = Vec::new();
    for panel in other.panels {
        let mut panel = panel;
        for block in &mut panel.blocks {
            block.shift_setting(setting_offset);
        }
        let existing = base.panels.iter().position(|candidate| {
            candidate.id == panel.id || candidate.label.eq_ignore_ascii_case(&panel.label)
        });
        match existing {
            Some(at) => {
                panel_slot.push(at);
                let target = &mut base.panels[at];
                target.blocks.extend(panel.blocks);
                target.wide |= panel.wide;
                if target.note.is_empty() {
                    target.note = panel.note;
                }
            }
            None => {
                panel_slot.push(base.panels.len());
                base.panels.push(panel);
            }
        }
    }
    for mut setting in other.settings {
        setting.panel = panel_slot.get(setting.panel).copied().unwrap_or(0);
        base.settings.push(setting);
    }
    base.records.extend(other.records);
    for module in other.modules {
        if !base.modules.contains(&module) {
            base.modules.push(module);
        }
    }
    if base.firmware.is_empty() {
        base.firmware = other.firmware;
    }
    if base.battery.is_none() {
        base.battery = other.battery;
    }
    if base.conflict.is_none() {
        base.conflict = other.conflict;
    }
    base.summary = base
        .panels
        .iter()
        .map(|panel| panel.label.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" · ");
}

/// Merge cards that are the same physical device seen through different
/// modules: same vendor and USB product id, one unit per module. Two units
/// from the *same* module are never merged, and neither is any product id that
/// is ambiguous (a module reporting it twice, or three cards where two modules
/// each report two), since there is then no telling which unit pairs with which.
fn merge_across_modules(cards: Vec<DeviceVm>) -> Vec<DeviceVm> {
    let key = |card: &DeviceVm| (card.vendor.trim().to_ascii_lowercase(), card.pid);
    let mut per_key: BTreeMap<(String, u16), BTreeMap<String, usize>> = BTreeMap::new();
    for card in &cards {
        *per_key
            .entry(key(card))
            .or_default()
            .entry(card.module.clone())
            .or_default() += 1;
    }
    let mergeable = |card: &DeviceVm| {
        card.pid != 0
            && per_key
                .get(&key(card))
                .is_some_and(|modules| modules.len() > 1 && modules.values().all(|n| *n == 1))
    };
    let mut out: Vec<DeviceVm> = Vec::new();
    for card in cards {
        if mergeable(&card)
            && let Some(base) = out
                .iter_mut()
                .find(|base| key(base) == key(&card) && mergeable(base))
        {
            merge_cards(base, card);
            continue;
        }
        out.push(card);
    }
    out
}

fn ordered_panels(panels: &[Panel]) -> Vec<&Panel> {
    let mut ordered: Vec<&Panel> = panels.iter().collect();
    ordered.sort_by_key(|panel| panel.order);
    ordered
}

fn label_for(caps: Option<&SettingCaps>, key: &str) -> String {
    match caps {
        Some(caps) if !caps.label.is_empty() => caps.label.clone(),
        Some(caps) => caps.kind.as_str().to_owned(),
        None => key.to_owned(),
    }
}

fn firmware(info: &DeviceInfo, snapshot: &Snapshot) -> String {
    snapshot
        .state
        .get("firmware")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            info.extra
                .get("firmware")
                .and_then(JsonValue::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

fn battery(snapshot: &Snapshot) -> Option<u8> {
    let from_sensor = snapshot
        .sensors
        .iter()
        .find(|sensor| sensor.id == "battery")
        .and_then(|sensor| sensor.value.as_f64());
    let from_state = snapshot.state.get("battery").and_then(Value::as_f64);
    from_sensor
        .or(from_state)
        .map(|percent| percent.clamp(0.0, 100.0).round() as u8)
}

fn panel_vm(
    panel: &Panel,
    settings: &BTreeMap<String, SettingCaps>,
    snapshot: &Snapshot,
    setting_index: &BTreeMap<String, usize>,
) -> PanelVm {
    let mut blocks = Vec::new();
    let mut matrix = false;
    let mut buttons = false;
    for key in &panel.settings {
        let setting = setting_index.get(key).copied().unwrap_or(0);
        match settings.get(key) {
            Some(caps) => {
                matrix |= caps.kind == SettingKind::Matrix;
                buttons |= caps.kind == SettingKind::Buttons;
                blocks.extend(block_vms(
                    caps,
                    setting,
                    snapshot.state.get(key),
                    &snapshot.state,
                ));
            }
            None => blocks.push(BlockVm::Readout {
                label: key.clone(),
                value: "not declared by module".to_owned(),
            }),
        }
    }
    let zones: usize = blocks
        .iter()
        .filter_map(|block| match block {
            BlockVm::Zones { zones, .. } => Some(zones.len()),
            _ => None,
        })
        .sum();
    let note = if matrix {
        "per-key"
    } else if zones > 1 {
        "zones"
    } else {
        ""
    };
    let wide = matrix || buttons || blocks.len() >= 4;
    PanelVm {
        id: panel.id.clone(),
        label: if panel.label.is_empty() {
            panel.id.clone()
        } else {
            panel.label.clone()
        },
        note: note.to_owned(),
        wide,
        blocks,
    }
}

/// Map one capability descriptor to one or more controls. Interactive kinds
/// carry the setting index the Slint callback sends back.
fn block_vms(
    caps: &SettingCaps,
    setting: usize,
    current: Option<&Value>,
    state: &BTreeMap<String, Value>,
) -> Vec<BlockVm> {
    let label = || {
        if caps.label.is_empty() {
            caps.kind.as_str().to_owned()
        } else {
            caps.label.clone()
        }
    };
    let value = current.or(caps.default.as_ref());
    match &caps.kind {
        SettingKind::Slider => {
            let min = caps.min.unwrap_or(0.0).round() as i32;
            let max = caps.max.unwrap_or(100.0).round() as i32;
            let number = value.and_then(Value::as_f64).unwrap_or(min as f64);
            let shown = number.round() as i32;
            vec![BlockVm::Slider {
                label: label(),
                value: shown,
                min,
                max,
                display: display_value(shown, caps.unit.as_deref()),
                setting,
            }]
        }
        SettingKind::Enum => {
            let options: Vec<String> = caps
                .options
                .iter()
                .map(|option| {
                    if option.label.is_empty() {
                        value_text(&option.value)
                    } else {
                        option.label.clone()
                    }
                })
                .collect();
            let selected = value
                .and_then(|value| {
                    caps.options
                        .iter()
                        .position(|option| &option.value == value)
                })
                .unwrap_or(usize::MAX);
            vec![BlockVm::Chips {
                label: label(),
                options,
                selected,
                setting,
            }]
        }
        SettingKind::Toggle => vec![BlockVm::Toggle {
            label: label(),
            on: value.and_then(Value::as_bool).unwrap_or(false),
            setting,
        }],
        SettingKind::Color => vec![BlockVm::Color {
            label: label(),
            value: value
                .and_then(Value::as_str)
                .filter(|value| is_hex_color(value))
                .unwrap_or("")
                .to_owned(),
            setting,
        }],
        SettingKind::Matrix => {
            let (rows, cols) = caps
                .layout
                .as_ref()
                .map(|layout| (layout.rows, layout.cols))
                .unwrap_or((0, 0));
            let lit_map = value.and_then(object_map);
            let mut lit = Vec::with_capacity(rows as usize * cols as usize);
            for row in 0..rows {
                for col in 0..cols {
                    let on = caps
                        .layout
                        .as_ref()
                        .and_then(|layout| {
                            layout
                                .keys
                                .iter()
                                .find(|key| key.row == row && key.col == col)
                        })
                        .and_then(|key| key.id.as_ref())
                        .map(|id| lit_map.is_some_and(|map| map.contains_key(id)))
                        .unwrap_or(false);
                    lit.push(on);
                }
            }
            vec![BlockVm::Matrix {
                rows,
                cols,
                lit,
                setting,
            }]
        }
        SettingKind::Zones => {
            let states = value.and_then(object_map);
            let zones = caps
                .zones
                .iter()
                .map(|zone| {
                    let state = states.and_then(|map| map.get(&zone.id));
                    // A module may report a plain colour string or a full effect
                    // object; support both so old descriptors keep rendering.
                    let color = state
                        .and_then(JsonValue::as_str)
                        .filter(|color| is_hex_color(color))
                        .or_else(|| {
                            state
                                .and_then(JsonValue::as_object)
                                .and_then(|object| object.get("color"))
                                .and_then(JsonValue::as_str)
                                .filter(|color| is_hex_color(color))
                        })
                        .unwrap_or("")
                        .to_owned();
                    let name = state
                        .and_then(JsonValue::as_object)
                        .and_then(|object| object.get("effect"))
                        .and_then(JsonValue::as_str)
                        .unwrap_or("");
                    let mode = state
                        .and_then(JsonValue::as_object)
                        .and_then(|object| object.get("mode"))
                        .and_then(JsonValue::as_u64)
                        .unwrap_or(0) as u8;
                    let shown = match (name, color.as_str()) {
                        ("", "") => "—".to_owned(),
                        ("", color) => color.to_owned(),
                        (name, "") => effect_label(name).to_owned(),
                        (name, color) => format!("{} · {color}", effect_label(name)),
                    };
                    ZoneVm {
                        id: zone.id.clone(),
                        label: if zone.label.is_empty() {
                            zone.id.clone()
                        } else {
                            zone.label.clone()
                        },
                        effect: shown,
                        color,
                        mode,
                    }
                })
                .collect();
            vec![BlockVm::Zones { zones, setting }]
        }
        SettingKind::Buttons => {
            // Modules report the current map as an array of control objects
            // (`id`, `control`, `task`); older ones used an id -> action map.
            let mut tasks: BTreeMap<&str, String> = BTreeMap::new();
            match value {
                Some(Value::Other(JsonValue::Array(items))) => {
                    for item in items {
                        let Some(object) = item.as_object() else {
                            continue;
                        };
                        let (Some(id), Some(task)) = (
                            object.get("id").and_then(JsonValue::as_str),
                            object.get("task").and_then(JsonValue::as_u64),
                        ) else {
                            continue;
                        };
                        tasks.insert(id, format!("0x{task:04x}"));
                    }
                }
                Some(Value::Other(JsonValue::Object(map))) => {
                    for (id, action) in map {
                        if let Some(action) = action.as_str() {
                            tasks.insert(id.as_str(), action.to_owned());
                        }
                    }
                }
                _ => {}
            }
            let editable = matches!(value, Some(Value::Other(JsonValue::Object(_))));
            if editable && !caps.options.is_empty() {
                return action_pick_blocks(caps, setting, &tasks, state);
            }
            caps.buttons
                .iter()
                .map(|button| {
                    let label = if button.label.is_empty() {
                        button.id.clone()
                    } else {
                        button.label.clone()
                    };
                    let value = tasks.get(button.id.as_str()).cloned().unwrap_or_default();
                    if editable {
                        BlockVm::Text {
                            label,
                            value,
                            key: button.id.clone(),
                            setting,
                        }
                    } else {
                        BlockVm::Readout { label, value }
                    }
                })
                .collect()
        }
        SettingKind::Other(kind) if kind == "macro_editor" => {
            macro_slot_blocks(caps, setting, value, &label())
        }
        SettingKind::Other(kind) if kind == "text_map" => caps
            .buttons
            .iter()
            .map(|entry| BlockVm::Text {
                label: if entry.label.is_empty() {
                    entry.id.clone()
                } else {
                    entry.label.clone()
                },
                value: value
                    .and_then(object_map)
                    .and_then(|map| map.get(&entry.id))
                    .and_then(JsonValue::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                key: entry.id.clone(),
                setting,
            })
            .collect(),
        SettingKind::Readout => vec![BlockVm::Readout {
            label: label(),
            value: value.map(value_text).unwrap_or_else(|| "—".to_owned()),
        }],
        SettingKind::Chart => match value.and_then(last_sample) {
            Some(text) => vec![BlockVm::Readout {
                label: label(),
                value: text,
            }],
            None => Vec::new(),
        },
        SettingKind::Action => vec![BlockVm::Action {
            label: label(),
            setting,
        }],
        SettingKind::Other(kind) => vec![BlockVm::Readout {
            label: label(),
            value: format!("unsupported kind `{kind}`"),
        }],
    }
}

/// Raw action text for display when no declared choice matches it:
/// `key:ctrl+a` reads "Key: ctrl+a", anything else is shown as it is.
fn prettify_action(raw: &str) -> String {
    match raw.split_once(':') {
        Some(("key", rest)) => format!("Key: {rest}"),
        _ if raw.is_empty() => "—".to_owned(),
        _ => raw.to_owned(),
    }
}

/// A name a module keeps for an entry of another setting, for option labels
/// that follow user edits (`label_from`).
fn linked_name(
    option: &charlotte_device_core::EnumOption,
    state: &BTreeMap<String, Value>,
) -> Option<String> {
    let link = option.extra.get("label_from")?;
    let setting = link.get("setting")?.as_str()?;
    let id = link.get("id")?.as_str()?;
    let field = link.get("field")?.as_str()?;
    let name = object_map(state.get(setting)?)?
        .get(id)?
        .get(field)?
        .as_str()?
        .trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// One picker row per button, for a `buttons` setting that declares choices.
fn action_pick_blocks(
    caps: &SettingCaps,
    setting: usize,
    assigned: &BTreeMap<&str, String>,
    state: &BTreeMap<String, Value>,
) -> Vec<BlockVm> {
    let choices: Arc<Vec<ChoiceVm>> = Arc::new(
        caps.options
            .iter()
            .map(|option| {
                let value = value_text(&option.value);
                let base = if option.label.is_empty() {
                    value.clone()
                } else {
                    option.label.clone()
                };
                let label = match linked_name(option, state) {
                    Some(name) => format!("{base} · {name}"),
                    None => base,
                };
                ChoiceVm { value, label }
            })
            .collect(),
    );
    let keys: Arc<Vec<String>> = Arc::new(
        caps.extra
            .get("keys")
            .and_then(JsonValue::as_array)
            .map(|keys| {
                keys.iter()
                    .filter_map(|key| key.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
    );
    let hint = caps
        .extra
        .get("custom_hint")
        .and_then(JsonValue::as_str)
        .unwrap_or_default()
        .to_owned();
    caps.buttons
        .iter()
        .map(|button| {
            let current = assigned
                .get(button.id.as_str())
                .cloned()
                .unwrap_or_default();
            let current_label = choices
                .iter()
                .find(|choice| choice.value == current)
                .map(|choice| choice.label.clone())
                .unwrap_or_else(|| prettify_action(&current));
            BlockVm::ActionPick {
                label: if button.label.is_empty() {
                    button.id.clone()
                } else {
                    button.label.clone()
                },
                key: button.id.clone(),
                current_label,
                current,
                choices: Arc::clone(&choices),
                keys: Arc::clone(&keys),
                hint: hint.clone(),
                setting,
            }
        })
        .collect()
}

/// One row per macro slot for a `macro_editor` setting.
fn macro_slot_blocks(
    caps: &SettingCaps,
    setting: usize,
    value: Option<&Value>,
    title: &str,
) -> Vec<BlockVm> {
    let Some(spec) = MacroSpec::from_caps(caps) else {
        return vec![BlockVm::Readout {
            label: title.to_owned(),
            value: "module declared no macro modes or step kinds".to_owned(),
        }];
    };
    let spec = Arc::new(spec);
    let map = value.and_then(object_map);
    caps.buttons
        .iter()
        .map(|slot| {
            let draft = MacroDraft::from_value(map.and_then(|map| map.get(&slot.id)), &spec);
            let mut summary = draft.summary(&spec);
            if !draft.name.is_empty() {
                summary = format!("{} · {summary}", draft.name);
            }
            BlockVm::MacroSlot {
                label: if slot.label.is_empty() {
                    slot.id.clone()
                } else {
                    slot.label.clone()
                },
                key: slot.id.clone(),
                summary,
                spec: Arc::clone(&spec),
                draft,
                setting,
            }
        })
        .collect()
}

/// For object values (a map of entries where the module answers with the whole
/// map): `Some(true)` when every entry that was sent reads back the same,
/// `Some(false)` when one does not, `None` when either side is not an object.
/// An entry that is an object only has to match the fields that were sent, so
/// read-only extras such as a rendered `script` do not count as a difference.
pub fn map_entries_confirmed(requested: &Value, actual: &Value) -> Option<bool> {
    let (sent, back) = (object_map(requested)?, object_map(actual)?);
    fn matches(sent: &JsonValue, back: &JsonValue) -> bool {
        match (sent, back) {
            (JsonValue::Object(sent), JsonValue::Object(back)) => sent
                .iter()
                .all(|(key, value)| back.get(key).is_some_and(|other| matches(value, other))),
            _ => sent == back,
        }
    }
    Some(
        sent.iter()
            .all(|(id, value)| back.get(id).is_some_and(|other| matches(value, other))),
    )
}

fn object_map(value: &Value) -> Option<&JsonMap<String, JsonValue>> {
    match value {
        Value::Other(JsonValue::Object(map)) => Some(map),
        _ => None,
    }
}

/// Latest sample of a chart value: the last array element, or the value itself.
fn last_sample(value: &Value) -> Option<String> {
    match value {
        Value::Other(JsonValue::Array(items)) => items.last().map(|item| match item {
            JsonValue::String(text) => text.clone(),
            other => other.to_string(),
        }),
        other => Some(value_text(other)),
    }
}

pub fn value_text(value: &Value) -> String {
    match value {
        Value::Bool(true) => "on".to_owned(),
        Value::Bool(false) => "off".to_owned(),
        Value::Int(v) => v.to_string(),
        Value::Float(v) if v.fract() == 0.0 => format!("{v:.0}"),
        Value::Float(v) => v.to_string(),
        Value::String(v) => v.clone(),
        Value::Other(json) => serde_json::to_string(json).unwrap_or_else(|_| "?".to_owned()),
    }
}

fn display_value(value: i32, unit: Option<&str>) -> String {
    match unit {
        Some("%") => format!("{value}%"),
        Some(unit) if !unit.is_empty() => format!("{value} {unit}"),
        _ => value.to_string(),
    }
}

/// Parse a number typed into a slider's value field.
///
/// Accepts a whole number with or without the slider's unit (`3200`,
/// `3200 dpi`, `45%`), surrounding spaces and a leading `+`/`-`. The value must
/// lie in `min..=max`; it is never clamped. The error text is short enough to
/// replace the row's label.
pub fn parse_slider_entry(text: &str, min: i32, max: i32, suffix: &str) -> Result<i32, String> {
    let mut body = text.trim();
    let unit = suffix.trim();
    if !unit.is_empty()
        && body.len() >= unit.len()
        && body.is_char_boundary(body.len() - unit.len())
        && body[body.len() - unit.len()..].eq_ignore_ascii_case(unit)
    {
        body = body[..body.len() - unit.len()].trim_end();
    }
    if body.is_empty() {
        return Err("Type a number".to_owned());
    }
    let digits = body.strip_prefix('+').unwrap_or(body);
    let value: i32 = match digits.parse::<i32>() {
        Ok(value) => value,
        Err(_) => {
            let whole = digits.strip_prefix('-').unwrap_or(digits);
            return Err(
                if !whole.is_empty() && whole.bytes().all(|b| b.is_ascii_digit()) {
                    // A whole number too large for i32 is simply out of range.
                    format!("Use {min}\u{2013}{max}{suffix}")
                } else if digits.parse::<f64>().is_ok_and(f64::is_finite) {
                    "Whole numbers only".to_owned()
                } else {
                    "Not a number".to_owned()
                },
            );
        }
    };
    if value < min || value > max {
        return Err(format!("Use {min}\u{2013}{max}{suffix}"));
    }
    Ok(value)
}

pub fn is_hex_color(text: &str) -> bool {
    text.len() == 7 && text.starts_with('#') && text[1..].chars().all(|ch| ch.is_ascii_hexdigit())
}

// ---------------------------------------------------------------------------
// Setting parsing
// ---------------------------------------------------------------------------

/// Parse the string the UI sends for one setting into a module value.
///
/// The Slint controls encode their intent in a small, fixed vocabulary:
///
/// * slider → the number as text,
/// * enum → the option index,
/// * toggle → `true` / `false`,
/// * color → `#RRGGBB`,
/// * matrix → `row,col` to toggle one cell, or a JSON object of key → colour,
/// * zones → `zone-id,#RRGGBB` (or the zone index), or a JSON object,
/// * buttons → a JSON object of button id → action,
/// * action → `run` (or `true` / `1`).
///
/// Invalid input is an error string that the caller shows inline; nothing is
/// guessed or silently clamped.
pub fn parse_setting_value(
    caps: &SettingCaps,
    raw: &str,
    current: Option<&Value>,
) -> Result<Value, String> {
    let raw = raw.trim();
    match &caps.kind {
        SettingKind::Slider => {
            if let Ok(int) = raw.parse::<i64>() {
                Ok(Value::Int(int))
            } else if let Ok(float) = raw.parse::<f64>() {
                Ok(Value::Float(float))
            } else {
                Err(format!("`{raw}` is not a number"))
            }
        }
        SettingKind::Enum => {
            if let Ok(index) = raw.parse::<usize>()
                && let Some(option) = caps.options.get(index)
            {
                return Ok(option.value.clone());
            }
            caps.options
                .iter()
                .find(|option| {
                    (!option.label.is_empty() && option.label == raw)
                        || value_text(&option.value) == raw
                })
                .map(|option| option.value.clone())
                .ok_or_else(|| format!("`{raw}` is not one of the declared options"))
        }
        SettingKind::Toggle => match raw {
            "true" | "on" | "1" => Ok(Value::Bool(true)),
            "false" | "off" | "0" => Ok(Value::Bool(false)),
            _ => Err(format!("`{raw}` is not a boolean")),
        },
        SettingKind::Color => {
            if is_hex_color(raw) {
                Ok(Value::String(raw.to_owned()))
            } else {
                Err(format!("`{raw}` is not a #RRGGBB colour"))
            }
        }
        SettingKind::Matrix => parse_matrix(caps, raw, current),
        SettingKind::Zones => parse_zones(caps, raw, current),
        SettingKind::Buttons => parse_buttons(caps, raw),
        SettingKind::Other(kind) if kind == "text_map" => parse_text_map(caps, raw),
        SettingKind::Other(kind) if kind == "macro_editor" => parse_macro_map(caps, raw),
        SettingKind::Action => match raw {
            "run" | "true" | "1" | "on" => Ok(Value::Bool(true)),
            "false" | "0" => Ok(Value::Bool(false)),
            _ => Err(format!("`{raw}` is not an action trigger")),
        },
        SettingKind::Readout | SettingKind::Chart => Err("this setting is read-only".to_owned()),
        SettingKind::Other(kind) => Err(format!("setting kind `{kind}` is not editable")),
    }
}

fn parse_matrix(caps: &SettingCaps, raw: &str, current: Option<&Value>) -> Result<Value, String> {
    if raw.starts_with('{') {
        let map = parse_color_object(raw, caps, |id| {
            caps.layout
                .as_ref()
                .is_some_and(|layout| layout.keys.iter().any(|key| key.id.as_deref() == Some(id)))
        })?;
        return Ok(Value::Other(JsonValue::Object(map)));
    }

    let (row, col) = raw
        .split_once(',')
        .ok_or_else(|| "matrix input must be `row,col` or a JSON object".to_owned())?;
    let row: u16 = row
        .trim()
        .parse()
        .map_err(|_| format!("`{row}` is not a row number"))?;
    let col: u16 = col
        .trim()
        .parse()
        .map_err(|_| format!("`{col}` is not a column number"))?;

    let layout = caps
        .layout
        .as_ref()
        .ok_or_else(|| "matrix has no layout".to_owned())?;
    let key = layout
        .keys
        .iter()
        .find(|key| key.row == row && key.col == col)
        .ok_or_else(|| format!("no key at row {row}, column {col}"))?;
    let id = key
        .id
        .clone()
        .ok_or_else(|| format!("key at row {row}, column {col} has no id"))?;

    let mut map = current.and_then(object_map).cloned().unwrap_or_default();
    if map.remove(&id).is_none() {
        map.insert(id, JsonValue::String(ACCENT_HEX.to_owned()));
    }
    Ok(Value::Other(JsonValue::Object(map)))
}

fn parse_zones(caps: &SettingCaps, raw: &str, current: Option<&Value>) -> Result<Value, String> {
    let mut map = current.and_then(object_map).cloned().unwrap_or_default();

    if raw.starts_with('{') {
        let parsed =
            parse_color_object(raw, caps, |id| caps.zones.iter().any(|zone| zone.id == id))?;
        return Ok(Value::Other(JsonValue::Object(parsed)));
    }

    let (zone, color) = raw
        .split_once(',')
        .ok_or_else(|| "zone input must be `zone-id,#RRGGBB`".to_owned())?;
    let color = color.trim();
    if !is_hex_color(color) {
        return Err(format!("`{color}` is not a #RRGGBB colour"));
    }
    let zone = zone.trim();
    let id = if let Ok(index) = zone.parse::<usize>() {
        caps.zones
            .get(index)
            .map(|zone| zone.id.clone())
            .ok_or_else(|| format!("no zone {index}"))?
    } else {
        caps.zones
            .iter()
            .find(|candidate| candidate.id == zone)
            .map(|candidate| candidate.id.clone())
            .ok_or_else(|| format!("`{zone}` is not a declared zone"))?
    };
    // A bare colour means a solid effect; modules expect the full effect object.
    map.insert(id, serde_json::json!({"effect": "fixed", "color": color}));
    Ok(Value::Other(JsonValue::Object(map)))
}

/// `key=text` (one entry, as the text editor sends it) as a one-entry object.
fn single_entry(raw: &str) -> Option<JsonValue> {
    if raw.starts_with('{') {
        return None;
    }
    let (key, text) = raw.split_once('=')?;
    Some(serde_json::json!({ key.trim(): text.trim() }))
}

/// `text_map` input: a JSON object of entry id → string, or `id=text`.
/// Entry ids must be declared in `buttons`; the module validates the text.
fn parse_text_map(caps: &SettingCaps, raw: &str) -> Result<Value, String> {
    let value = match single_entry(raw) {
        Some(value) => value,
        None => serde_json::from_str(raw)
            .map_err(|error| format!("value must be `id=text` or JSON: {error}"))?,
    };
    let JsonValue::Object(map) = value else {
        return Err("value must be a JSON object".to_owned());
    };
    for (id, text) in &map {
        if !caps.buttons.iter().any(|entry| &entry.id == id) {
            return Err(format!("`{id}` is not a declared entry"));
        }
        if !text.is_string() {
            return Err(format!("entry `{id}` must be text"));
        }
    }
    Ok(Value::Other(JsonValue::Object(map)))
}

/// `macro_editor` input: a JSON object of slot → macro object or script text,
/// or `slot=script text`. Slots must be declared in `buttons`; the module
/// validates the rest.
fn parse_macro_map(caps: &SettingCaps, raw: &str) -> Result<Value, String> {
    let value = match single_entry(raw) {
        Some(value) => value,
        None => serde_json::from_str(raw)
            .map_err(|error| format!("value must be `slot=script` or JSON: {error}"))?,
    };
    let JsonValue::Object(map) = value else {
        return Err("value must be a JSON object".to_owned());
    };
    for (id, entry) in &map {
        if !caps.buttons.iter().any(|slot| &slot.id == id) {
            return Err(format!("`{id}` is not a declared macro slot"));
        }
        if !(entry.is_string() || entry.is_object()) {
            return Err(format!("macro `{id}` must be script text or an object"));
        }
    }
    Ok(Value::Other(JsonValue::Object(map)))
}

fn parse_buttons(caps: &SettingCaps, raw: &str) -> Result<Value, String> {
    let value: JsonValue = match single_entry(raw) {
        Some(value) => value,
        None => serde_json::from_str(raw)
            .map_err(|error| format!("buttons value must be JSON: {error}"))?,
    };
    let JsonValue::Object(map) = value else {
        return Err("buttons value must be a JSON object".to_owned());
    };
    for (id, action) in &map {
        if !caps.buttons.iter().any(|button| &button.id == id) {
            return Err(format!("`{id}` is not a declared button"));
        }
        if !action.as_str().is_some_and(|action| !action.is_empty()) {
            return Err(format!("button `{id}` needs a non-empty action"));
        }
    }
    Ok(Value::Other(JsonValue::Object(map)))
}

fn parse_color_object(
    raw: &str,
    _caps: &SettingCaps,
    known: impl Fn(&str) -> bool,
) -> Result<JsonMap<String, JsonValue>, String> {
    let value: JsonValue =
        serde_json::from_str(raw).map_err(|error| format!("value must be JSON: {error}"))?;
    let JsonValue::Object(map) = value else {
        return Err("value must be a JSON object".to_owned());
    };
    for (id, state) in &map {
        if !known(id) {
            return Err(format!("`{id}` is not declared by the module"));
        }
        let plain = state.as_str().is_some_and(is_hex_color);
        let effect = state.as_object().is_some_and(|object| {
            object
                .get("effect")
                .and_then(JsonValue::as_str)
                .is_some_and(|name| matches!(name, "off" | "fixed" | "breathing" | "cycle"))
        });
        if !plain && !effect {
            return Err(format!("`{id}` needs a #RRGGBB colour or an effect object"));
        }
    }
    Ok(map)
}

/// Title-cased effect name used in the zone summary row.
fn effect_label(name: &str) -> &str {
    match name {
        "off" => "Off",
        "fixed" => "Fixed",
        "breathing" => "Breathing",
        "cycle" => "Cycle",
        other => other,
    }
}

/// Pair a setting key with the parsed value from one UI control.
#[allow(dead_code)]
pub fn change_for(
    caps: &SettingCaps,
    key: &str,
    raw: &str,
    current: Option<&Value>,
) -> Result<Change, String> {
    Ok(Change {
        key: key.to_owned(),
        value: parse_setting_value(caps, raw, current)?,
    })
}

/// True when the device list is empty; the home stage then shows its hint.
#[allow(dead_code)]
pub fn empty_state(devices: &[DeviceVm]) -> bool {
    devices.is_empty()
}

#[allow(dead_code)]
pub fn panel_count(device: &DeviceVm) -> usize {
    device.panels.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use charlotte_device_core::{ButtonCaps, EnumOption, Extra, LedKey, LedLayout, Zone};

    fn info(
        id: &str,
        model: &str,
        pid: u16,
        panels: Vec<Panel>,
        settings: Vec<(&str, SettingCaps)>,
    ) -> DeviceInfo {
        DeviceInfo {
            id: id.to_owned(),
            vendor: "Charlotte".to_owned(),
            model: model.to_owned(),
            pid,
            unit_id: Some(format!("UNIT-{id}")),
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

    fn panel_of(id: &str, settings: &[&str]) -> Panel {
        Panel {
            id: id.to_owned(),
            label: id.to_owned(),
            order: 0,
            icon: None,
            settings: settings.iter().map(|key| (*key).to_owned()).collect(),
            extra: Extra::new(),
        }
    }

    fn manifest(id: &str) -> ModuleManifest {
        ModuleManifest {
            id: id.to_owned(),
            name: "Mock".to_owned(),
            version: "0.2.0".to_owned(),
            abi: 1,
            os: vec!["linux".to_owned()],
            arch: Vec::new(),
            entry: Some("module.py".to_owned()),
            data_only: false,
            dev_only: false,
            extra: Extra::new(),
        }
    }

    fn caps_slider() -> SettingCaps {
        let mut slider = SettingCaps::new(SettingKind::Slider, "Brightness");
        slider.min = Some(0.0);
        slider.max = Some(100.0);
        slider.default = Some(Value::Int(70));
        slider.unit = Some("%".to_owned());
        slider
    }

    fn caps_enum() -> SettingCaps {
        let mut rate = SettingCaps::new(SettingKind::Enum, "Report rate");
        rate.options = vec![
            EnumOption {
                value: Value::Int(125),
                label: "125 Hz".to_owned(),
                extra: Extra::new(),
            },
            EnumOption {
                value: Value::Int(1000),
                label: "1000 Hz".to_owned(),
                extra: Extra::new(),
            },
        ];
        rate.default = Some(Value::Int(1000));
        rate
    }

    fn caps_matrix() -> SettingCaps {
        let mut matrix = SettingCaps::new(SettingKind::Matrix, "Per-key");
        matrix.layout = Some(LedLayout {
            rows: 2,
            cols: 2,
            keys: vec![
                LedKey {
                    row: 0,
                    col: 0,
                    id: Some("k00".to_owned()),
                    extra: Extra::new(),
                },
                LedKey {
                    row: 1,
                    col: 1,
                    id: Some("k11".to_owned()),
                    extra: Extra::new(),
                },
            ],
            extra: Extra::new(),
        });
        matrix
    }

    fn caps_zones() -> SettingCaps {
        let mut zones = SettingCaps::new(SettingKind::Zones, "Lighting zones");
        zones.zones = vec![Zone {
            id: "logo".to_owned(),
            label: "Logo".to_owned(),
            extra: Extra::new(),
        }];
        zones
    }

    fn caps_buttons() -> SettingCaps {
        let mut buttons = SettingCaps::new(SettingKind::Buttons, "Buttons");
        buttons.buttons = vec![ButtonCaps {
            id: "left".to_owned(),
            label: "Left click".to_owned(),
            extra: Extra::new(),
        }];
        buttons
    }

    fn synthetic() -> Vec<DeviceInput> {
        let mut state = BTreeMap::new();
        state.insert("light.brightness".to_owned(), Value::Int(55));
        state.insert("firmware".to_owned(), Value::String("9.9.9".to_owned()));
        state.insert("report.rate".to_owned(), Value::Int(125));
        state.insert(
            "light.matrix".to_owned(),
            Value::Other(serde_json::json!({"k00": "#ff8800"})),
        );
        state.insert(
            "light.zones".to_owned(),
            Value::Other(serde_json::json!({"logo": "#00ff00"})),
        );
        state.insert(
            "buttons.map".to_owned(),
            Value::Other(serde_json::json!({"left": "left-click"})),
        );
        let snapshot = Snapshot {
            state,
            sensors: vec![charlotte_device_core::Sensor {
                id: "battery".to_owned(),
                label: "Battery".to_owned(),
                unit: Some("%".to_owned()),
                value: Value::Int(87),
                extra: Extra::new(),
            }],
            extra: Extra::new(),
        };

        let mut toggle = SettingCaps::new(SettingKind::Toggle, "Sync");
        toggle.default = Some(Value::Bool(true));

        vec![
            DeviceInput {
                record: 0,
                module_id: "mock".to_owned(),
                info: info(
                    "keyboard",
                    "Mock Keyboard",
                    0x1001,
                    vec![
                        panel_of("lighting", &["light.brightness", "light.matrix"]),
                        panel_of("performance", &["report.rate", "firmware"]),
                    ],
                    vec![
                        ("light.brightness", caps_slider()),
                        ("light.matrix", caps_matrix()),
                        ("report.rate", caps_enum()),
                        (
                            "firmware",
                            SettingCaps::new(SettingKind::Readout, "Firmware"),
                        ),
                        ("sync", toggle),
                    ],
                ),
                snapshot: snapshot.clone(),
                conflict: Some("Synapse".to_owned()),
            },
            DeviceInput {
                record: 1,
                module_id: "mock".to_owned(),
                info: info(
                    "mouse",
                    "Mock Mouse",
                    0x1002,
                    vec![panel_of("buttons", &["buttons.map", "light.zones"])],
                    vec![
                        ("buttons.map", caps_buttons()),
                        ("light.zones", caps_zones()),
                    ],
                ),
                snapshot: Snapshot {
                    state: [
                        (
                            "buttons.map".to_owned(),
                            Value::Other(serde_json::json!({"left": "left-click"})),
                        ),
                        (
                            "light.zones".to_owned(),
                            Value::Other(serde_json::json!({"logo": "#00ff00"})),
                        ),
                    ]
                    .into_iter()
                    .collect(),
                    sensors: Vec::new(),
                    extra: Extra::new(),
                },
                conflict: None,
            },
        ]
    }

    #[test]
    fn view_model_comes_from_device_info_and_snapshot() {
        let bundle = Bundle::build(
            vec![module_vm(
                &manifest("mock"),
                Path::new("/m"),
                "loaded",
                Some(2),
            )],
            synthetic(),
        );
        assert_eq!(bundle.devices.len(), 2);
        assert_eq!(bundle.supported_count(), 2);
        assert!(!bundle.is_empty());
        assert_eq!(bundle.status, "1 module · 2 devices");

        let keyboard = &bundle.devices[0];
        assert_eq!(keyboard.name, "Mock Keyboard");
        assert_eq!(keyboard.firmware, "9.9.9");
        assert_eq!(keyboard.battery, Some(87));
        assert_eq!(keyboard.connection, "wired");
        assert_eq!(keyboard.conflict.as_deref(), Some("Synapse"));
        assert_eq!(keyboard.panels.len(), 3, "two declared plus Other");
        assert_eq!(keyboard.panels[0].label, "lighting");
        assert_eq!(keyboard.settings.len(), 5);

        match &keyboard.panels[0].blocks[0] {
            BlockVm::Slider { value, setting, .. } => {
                assert_eq!(*value, 55, "current state wins over the default");
                assert_eq!(*setting, 0);
            }
            other => panic!("expected slider, got {other:?}"),
        }
        match &keyboard.panels[0].blocks[1] {
            BlockVm::Matrix {
                rows, cols, lit, ..
            } => {
                assert_eq!((*rows, *cols), (2, 2));
                assert!(lit[0], "k00 is lit");
                assert!(!lit[3], "k11 is off");
            }
            other => panic!("expected matrix, got {other:?}"),
        }
        match &keyboard.panels[1].blocks[0] {
            BlockVm::Chips { selected, .. } => assert_eq!(*selected, 0, "125 Hz selected"),
            other => panic!("expected chips, got {other:?}"),
        }
        assert_eq!(keyboard.panels[2].label, "Other", "sync has no panel");
        assert!(matches!(
            keyboard.panels[2].blocks[0],
            BlockVm::Toggle { on: true, .. }
        ));

        let mouse = &bundle.devices[1];
        assert_eq!(mouse.class, DeviceClass::Mouse);
        assert_eq!(mouse.panels.len(), 1);
        assert_eq!(mouse.battery, None);
        match &mouse.panels[0].blocks[0] {
            BlockVm::Text {
                label, value, key, ..
            } => {
                assert_eq!(label, "Left click");
                assert_eq!(value, "left-click");
                assert_eq!(key, "left");
            }
            other => panic!("expected editable button entry, got {other:?}"),
        }
        match &mouse.panels[0].blocks[1] {
            BlockVm::Zones { zones, .. } => {
                assert_eq!(zones[0].color, "#00ff00");
                assert_eq!(zones[0].effect, "#00ff00");
            }
            other => panic!("expected zones, got {other:?}"),
        }
    }

    #[test]
    fn empty_input_is_an_honest_empty_bundle() {
        let bundle = Bundle::build(Vec::new(), Vec::new());
        assert!(bundle.is_empty());
        assert_eq!(bundle.status, "no modules found");
        assert!(empty_state(&bundle.devices));

        let no_devices = Bundle::build(
            vec![module_vm(
                &manifest("mock"),
                Path::new("/m"),
                "loaded",
                Some(0),
            )],
            Vec::new(),
        );
        assert!(no_devices.is_empty());
        assert_eq!(no_devices.status, "1 module · 0 devices");
    }

    #[test]
    fn module_row_carries_id_version_abi_devices_path_and_state() {
        let row = module_vm(
            &manifest("mock-module"),
            Path::new("/opt/modules/mock"),
            "loaded",
            Some(2),
        );
        assert_eq!(row.id, "mock-module");
        assert_eq!(row.version, "0.2.0");
        assert_eq!(row.abi, 1);
        assert_eq!(row.devices, "2 devices");
        assert_eq!(row.path, "/opt/modules/mock");
        assert_eq!(row.status, "loaded");
        assert!(row.ok);
        assert_eq!(row.os, "linux");

        let failed = module_vm(&manifest("bad"), Path::new("/m"), "failed: spawn", None);
        assert_eq!(failed.devices, "—");
        assert!(!failed.ok);
        assert!(failed.status.starts_with("failed"));
    }

    #[test]
    fn status_line_reports_failures() {
        let rows = vec![
            module_vm(&manifest("a"), Path::new("/a"), "loaded", Some(1)),
            module_vm(&manifest("b"), Path::new("/b"), "failed: crash", None),
        ];
        assert_eq!(
            module_status(&rows, 1),
            "1 of 2 modules loaded · 1 failed · 1 device"
        );
    }

    #[test]
    fn known_pids_map_to_copied_wireframes_and_unknown_models_fall_back() {
        assert_eq!(wireframe_for(0xc099, DeviceClass::Mouse), Wireframe::G502);
        assert_eq!(
            wireframe_for(0xc33c, DeviceClass::Keyboard),
            Wireframe::G512
        );
        assert_eq!(wireframe_for(0x0a5b, DeviceClass::Headset), Wireframe::G933);
        assert_eq!(wireframe_for(0x028a, DeviceClass::Laptop), Wireframe::Blade);
        assert_eq!(
            wireframe_for(0x1001, DeviceClass::Keyboard),
            Wireframe::GenericKeyboard
        );
        assert_eq!(class_for(0x028a, "anything"), DeviceClass::Laptop);
    }

    #[test]
    fn text_map_entries_edit_and_parse() {
        let mut caps = SettingCaps::new(SettingKind::Other("text_map".to_owned()), "Macros");
        caps.buttons = vec![ButtonCaps {
            id: "1".to_owned(),
            label: "Macro 1".to_owned(),
            extra: Extra::new(),
        }];
        let value = Value::Other(serde_json::json!({"1": "ctrl+c"}));
        match block_vms(&caps, 3, Some(&value), &BTreeMap::new()).as_slice() {
            [
                BlockVm::Text {
                    label,
                    value,
                    key,
                    setting,
                },
            ] => {
                assert_eq!((label.as_str(), value.as_str()), ("Macro 1", "ctrl+c"));
                assert_eq!((key.as_str(), *setting), ("1", 3));
            }
            other => panic!("expected one text entry, got {other:?}"),
        }
        assert_eq!(
            parse_setting_value(&caps, "1=a; 30ms", None),
            Ok(Value::Other(serde_json::json!({"1": "a; 30ms"})))
        );
        assert!(parse_setting_value(&caps, "9=a", None).is_err());
        let buttons = caps_buttons();
        assert_eq!(
            parse_setting_value(&buttons, "left=macro:1", None),
            Ok(Value::Other(serde_json::json!({"left": "macro:1"})))
        );
    }

    fn picker_caps() -> SettingCaps {
        let mut caps = SettingCaps::new(SettingKind::Buttons, "Button assignments");
        caps.buttons = vec![
            ButtonCaps {
                id: "b1".to_owned(),
                label: "Left click".to_owned(),
                extra: Extra::new(),
            },
            ButtonCaps {
                id: "b2".to_owned(),
                label: String::new(),
                extra: Extra::new(),
            },
        ];
        let option = |value: &str, label: &str| EnumOption {
            value: Value::String(value.to_owned()),
            label: label.to_owned(),
            extra: Extra::new(),
        };
        let mut macro_one = option("macro:1", "Macro 1");
        macro_one.extra.insert(
            "label_from".to_owned(),
            serde_json::json!({"setting": "onboard.macros", "id": "1", "field": "name"}),
        );
        caps.options = vec![
            option("mouse:left", "Left click"),
            option("disabled", "Disabled"),
            macro_one,
        ];
        caps.extra
            .insert("keys".to_owned(), serde_json::json!(["a", "ctrl"]));
        caps.extra
            .insert("custom_hint".to_owned(), serde_json::json!("key:ctrl+a"));
        caps
    }

    #[test]
    fn buttons_with_declared_choices_become_pickers_with_names() {
        let caps = picker_caps();
        let value = Value::Other(serde_json::json!({"b1": "mouse:left", "b2": "key:ctrl+a"}));
        let mut state = BTreeMap::new();
        state.insert(
            "onboard.macros".to_owned(),
            Value::Other(serde_json::json!({"1": {"name": "Spam F12"}})),
        );
        let blocks = block_vms(&caps, 2, Some(&value), &state);
        let [
            BlockVm::ActionPick {
                label,
                current_label,
                choices,
                keys,
                hint,
                ..
            },
            BlockVm::ActionPick {
                label: second,
                current_label: shown,
                key,
                ..
            },
        ] = blocks.as_slice()
        else {
            panic!("expected two pickers, got {blocks:?}");
        };
        assert_eq!(
            (label.as_str(), current_label.as_str()),
            ("Left click", "Left click")
        );
        // No label: the id stands in. An unlisted action is shown readably.
        assert_eq!((second.as_str(), key.as_str()), ("b2", "b2"));
        assert_eq!(shown, "Key: ctrl+a");
        // A macro option follows the macro's name.
        assert_eq!(choices[2].label, "Macro 1 · Spam F12");
        assert_eq!(choices[2].value, "macro:1");
        assert_eq!(keys.as_slice(), ["a", "ctrl"]);
        assert_eq!(hint, "key:ctrl+a");

        // Without a name, the plain label is kept.
        let blocks = block_vms(&caps, 2, Some(&value), &BTreeMap::new());
        let BlockVm::ActionPick { choices, .. } = &blocks[0] else {
            panic!("picker expected");
        };
        assert_eq!(choices[2].label, "Macro 1");
    }

    #[test]
    fn a_picker_edit_parses_like_any_button_edit() {
        let caps = picker_caps();
        assert_eq!(
            parse_setting_value(&caps, "b2=macro:1", None),
            Ok(Value::Other(serde_json::json!({"b2": "macro:1"})))
        );
        assert!(parse_setting_value(&caps, "b9=macro:1", None).is_err());
    }

    fn macro_caps() -> SettingCaps {
        let mut caps = SettingCaps::new(SettingKind::Other("macro_editor".to_owned()), "Macros");
        caps.buttons = vec![ButtonCaps {
            id: "1".to_owned(),
            label: "Macro 1".to_owned(),
            extra: Extra::new(),
        }];
        caps.extra.insert(
            "modes".to_owned(),
            serde_json::json!([{"value": "once", "label": "Run once", "fields": []},
                {"value": "toggle", "label": "Toggle on / off", "fields": ["interval_ms"]}]),
        );
        caps.extra.insert(
            "step_kinds".to_owned(),
            serde_json::json!([{"value": "tap", "label": "Tap keys"}]),
        );
        caps
    }

    #[test]
    fn macro_slots_show_name_mode_and_step_count() {
        let caps = macro_caps();
        let value = Value::Other(serde_json::json!({"1": {
            "name": "Spam", "mode": "toggle", "interval_ms": 200,
            "steps": [{"type": "tap", "keys": "f12"}],
        }}));
        let blocks = block_vms(&caps, 4, Some(&value), &BTreeMap::new());
        let [
            BlockVm::MacroSlot {
                label,
                summary,
                key,
                setting,
                draft,
                ..
            },
        ] = blocks.as_slice()
        else {
            panic!("expected one macro slot, got {blocks:?}");
        };
        assert_eq!(
            (label.as_str(), key.as_str(), *setting),
            ("Macro 1", "1", 4)
        );
        assert_eq!(summary, "Spam · Toggle on / off · 1 step");
        assert_eq!(draft.interval_ms, 200);

        // An empty slot says so.
        let blocks = block_vms(&caps, 4, None, &BTreeMap::new());
        let [BlockVm::MacroSlot { summary, .. }] = blocks.as_slice() else {
            panic!("slot expected");
        };
        assert_eq!(summary, "Empty");
    }

    #[test]
    fn a_macro_editor_without_declared_modes_is_not_offered() {
        let caps = SettingCaps::new(SettingKind::Other("macro_editor".to_owned()), "Macros");
        let blocks = block_vms(&caps, 4, None, &BTreeMap::new());
        assert!(matches!(blocks.as_slice(), [BlockVm::Readout { .. }]));
    }

    #[test]
    fn macro_edits_accept_objects_or_script_text_for_declared_slots() {
        let caps = macro_caps();
        let object = r#"{"1": {"mode": "once", "steps": []}}"#;
        assert!(parse_setting_value(&caps, object, None).is_ok());
        assert_eq!(
            parse_setting_value(&caps, "1=a; 30ms", None),
            Ok(Value::Other(serde_json::json!({"1": "a; 30ms"})))
        );
        assert!(parse_setting_value(&caps, r#"{"7": "a"}"#, None).is_err());
        assert!(parse_setting_value(&caps, r#"{"1": 5}"#, None).is_err());
        assert!(parse_setting_value(&caps, "nonsense", None).is_err());
    }

    #[test]
    fn map_edits_are_judged_by_the_entries_that_changed() {
        let sent = Value::Other(serde_json::json!({"1": {"mode": "once", "steps": []}}));
        let back = Value::Other(serde_json::json!({
            "1": {"mode": "once", "steps": [], "script": ""},
            "2": {"mode": "once", "steps": []},
        }));
        assert_eq!(map_entries_confirmed(&sent, &back), Some(true));
        let different = Value::Other(serde_json::json!({"1": {"mode": "toggle", "steps": []}}));
        assert_eq!(map_entries_confirmed(&sent, &different), Some(false));
        assert_eq!(map_entries_confirmed(&Value::Int(3), &Value::Int(3)), None);
    }

    #[test]
    fn declared_class_wins_over_heuristics() {
        assert_eq!(declared_class(Some("headset")), Some(DeviceClass::Headset));
        assert_eq!(declared_class(Some("Mouse")), Some(DeviceClass::Mouse));
        assert_eq!(
            declared_class(Some("microphone")),
            Some(DeviceClass::Microphone)
        );
        assert_eq!(declared_class(Some("hologram")), None);
        assert_eq!(declared_class(None), None);
        // A Kraken-like unknown PID/model would guess keyboard without the hint.
        assert_eq!(class_for(0x056d, "Kraken V4 X"), DeviceClass::Keyboard);
    }

    #[test]
    fn slider_entry_strips_units_and_checks_bounds() {
        // The G502 DPI range from the module: 100-25600.
        let dpi = |text: &str| parse_slider_entry(text, 100, 25600, " dpi");
        assert_eq!(dpi("3200"), Ok(3200));
        assert_eq!(dpi("  3200  "), Ok(3200));
        assert_eq!(dpi("3200 dpi"), Ok(3200));
        assert_eq!(dpi("3200dpi"), Ok(3200));
        assert_eq!(dpi("3200 DPI"), Ok(3200));
        assert_eq!(dpi("+800"), Ok(800));
        // Bounds are inclusive and never clamped.
        assert_eq!(dpi("100"), Ok(100));
        assert_eq!(dpi("25600"), Ok(25600));
        let range = "Use 100\u{2013}25600 dpi".to_owned();
        assert_eq!(dpi("99"), Err(range.clone()));
        assert_eq!(dpi("25601"), Err(range.clone()));
        assert_eq!(dpi("-5"), Err(range.clone()));
        // Not numbers.
        assert_eq!(dpi(""), Err("Type a number".to_owned()));
        assert_eq!(dpi("dpi"), Err("Type a number".to_owned()));
        assert_eq!(dpi("fast"), Err("Not a number".to_owned()));
        assert_eq!(dpi("32 00"), Err("Not a number".to_owned()));
        assert_eq!(dpi("3200.5"), Err("Whole numbers only".to_owned()));
        assert_eq!(dpi("99999999999"), Err(range.clone()));
        assert_eq!(dpi("inf"), Err("Not a number".to_owned()));
        assert_eq!(dpi("1e3"), Err("Whole numbers only".to_owned()));
        // A percent slider, and a unit-less one with a negative range.
        assert_eq!(parse_slider_entry("45%", 0, 100, "%"), Ok(45));
        assert_eq!(parse_slider_entry("45 %", 0, 100, "%"), Ok(45));
        assert_eq!(
            parse_slider_entry("101%", 0, 100, "%"),
            Err("Use 0\u{2013}100%".to_owned())
        );
        assert_eq!(parse_slider_entry("-3 dB", -12, 12, " dB"), Ok(-3));
        assert_eq!(parse_slider_entry("7", 0, 42, ""), Ok(7));
    }

    #[test]
    fn microphone_class_has_its_own_glyph_art_and_stage_slot() {
        let mic = DeviceClass::Microphone;
        assert_eq!(mic.glyph(), 5);
        assert_eq!(mic.generic_wireframe(), Wireframe::GenericMicrophone);
        assert_eq!(Wireframe::GenericMicrophone.art(), 8);
        // Sorts after every other class on the stage.
        for other in [
            DeviceClass::Laptop,
            DeviceClass::Keyboard,
            DeviceClass::Mouse,
            DeviceClass::Headset,
        ] {
            assert!(other.rank() < mic.rank());
            assert_ne!(other.glyph(), mic.glyph());
        }
        // Unknown PIDs get the generic microphone art, not a headset or keyboard.
        assert_eq!(wireframe_for(0x1234, mic), Wireframe::GenericMicrophone);
        // The name guess finds it, but a headset microphone stays a headset.
        assert_eq!(class_for(0x1234, "Studio Microphone"), mic);
        assert_eq!(
            class_for(0x1234, "Gaming Headset Microphone"),
            DeviceClass::Headset
        );
    }

    #[test]
    fn slider_parses_numbers_and_rejects_text() {
        let caps = caps_slider();
        assert_eq!(parse_setting_value(&caps, "42", None), Ok(Value::Int(42)));
        assert_eq!(
            parse_setting_value(&caps, "12.5", None),
            Ok(Value::Float(12.5))
        );
        assert!(parse_setting_value(&caps, "loud", None).is_err());
    }

    #[test]
    fn enum_parses_index_label_and_wire_value() {
        let caps = caps_enum();
        assert_eq!(parse_setting_value(&caps, "0", None), Ok(Value::Int(125)));
        assert_eq!(
            parse_setting_value(&caps, "1000 Hz", None),
            Ok(Value::Int(1000))
        );
        assert_eq!(
            parse_setting_value(&caps, "1000", None),
            Ok(Value::Int(1000))
        );
        assert!(parse_setting_value(&caps, "7", None).is_err());
        assert!(parse_setting_value(&caps, "turbo", None).is_err());
    }

    #[test]
    fn toggle_color_and_action_parse_strictly() {
        let toggle = SettingCaps::new(SettingKind::Toggle, "Sync");
        assert_eq!(
            parse_setting_value(&toggle, "true", None),
            Ok(Value::Bool(true))
        );
        assert_eq!(
            parse_setting_value(&toggle, "off", None),
            Ok(Value::Bool(false))
        );
        assert!(parse_setting_value(&toggle, "maybe", None).is_err());

        let color = SettingCaps::new(SettingKind::Color, "Logo");
        assert_eq!(
            parse_setting_value(&color, "#00ff00", None),
            Ok(Value::String("#00ff00".to_owned()))
        );
        assert!(parse_setting_value(&color, "green", None).is_err());
        assert!(parse_setting_value(&color, "#00ff0", None).is_err());

        let action = SettingCaps::new(SettingKind::Action, "Reset");
        assert_eq!(
            parse_setting_value(&action, "run", None),
            Ok(Value::Bool(true))
        );
        assert!(parse_setting_value(&action, "later", None).is_err());
    }

    #[test]
    fn matrix_cell_toggles_against_current_state() {
        let caps = caps_matrix();
        let current = Value::Other(serde_json::json!({"k00": "#ff8800"}));

        let off = parse_setting_value(&caps, "0,0", Some(&current)).unwrap();
        assert_eq!(off, Value::Other(serde_json::json!({})));

        let on = parse_setting_value(&caps, "1,1", Some(&current)).unwrap();
        assert_eq!(
            on,
            Value::Other(serde_json::json!({"k00": "#ff8800", "k11": ACCENT_HEX}))
        );

        assert!(parse_setting_value(&caps, "9,9", Some(&current)).is_err());
        assert!(parse_setting_value(&caps, "{\"nope\":\"#000000\"}", None).is_err());
    }

    #[test]
    fn zones_and_buttons_parse_declared_ids() {
        let zones = caps_zones();
        let value = parse_setting_value(&zones, "0,#123456", None).unwrap();
        assert_eq!(
            value,
            Value::Other(serde_json::json!({
                "logo": {"effect": "fixed", "color": "#123456"}
            }))
        );
        assert!(parse_setting_value(&zones, "wheel,#123456", None).is_err());

        let value = parse_setting_value(
            &zones,
            r##"{"logo":{"effect":"breathing","color":"#4c8dff","period":2000}}"##,
            None,
        )
        .unwrap();
        assert_eq!(
            value,
            Value::Other(serde_json::json!({
                "logo": {"effect": "breathing", "color": "#4c8dff", "period": 2000}
            }))
        );
        assert!(parse_setting_value(&zones, r#"{"logo":{"effect":"sparkle"}}"#, None).is_err());

        let buttons = caps_buttons();
        let value = parse_setting_value(&buttons, "{\"left\":\"back\"}", None).unwrap();
        assert_eq!(value, Value::Other(serde_json::json!({"left": "back"})));
        assert!(parse_setting_value(&buttons, "{\"side\":\"back\"}", None).is_err());
    }

    #[test]
    fn change_for_maps_each_widget_to_key_and_value() {
        let change = change_for(&caps_slider(), "light.brightness", "42", None).unwrap();
        assert_eq!(change.key, "light.brightness");
        assert_eq!(change.value, Value::Int(42));

        let change = change_for(&caps_enum(), "report.rate", "1", None).unwrap();
        assert_eq!(change.key, "report.rate");
        assert_eq!(change.value, Value::Int(1000));

        let toggle = SettingCaps::new(SettingKind::Toggle, "Sync");
        let change = change_for(&toggle, "sync", "false", None).unwrap();
        assert_eq!(change.value, Value::Bool(false));

        assert!(change_for(&caps_slider(), "light.brightness", "loud", None).is_err());
    }

    #[test]
    fn readout_and_chart_are_not_editable() {
        let readout = SettingCaps::new(SettingKind::Readout, "Firmware");
        assert!(parse_setting_value(&readout, "1", None).is_err());
        let chart = SettingCaps::new(SettingKind::Chart, "History");
        assert!(parse_setting_value(&chart, "1", None).is_err());
    }

    #[test]
    fn device_without_snapshot_uses_declared_defaults() {
        let input = DeviceInput {
            record: 0,
            module_id: "mock".to_owned(),
            info: info(
                "d",
                "Device",
                0x1001,
                vec![panel_of("p", &["light.brightness"])],
                vec![("light.brightness", caps_slider())],
            ),
            snapshot: Snapshot::default(),
            conflict: None,
        };
        let bundle = Bundle::build(Vec::new(), vec![input]);
        match &bundle.devices[0].panels[0].blocks[0] {
            BlockVm::Slider { value, display, .. } => {
                assert_eq!(*value, 70);
                assert_eq!(display, "70%");
            }
            other => panic!("expected slider, got {other:?}"),
        }
        assert_eq!(bundle.devices[0].battery, None);
        assert_eq!(bundle.devices[0].firmware, "");
    }

    fn card(
        record: usize,
        module: &str,
        id: &str,
        vendor: &str,
        model: &str,
        pid: u16,
    ) -> DeviceInput {
        let mut info = info(
            id,
            model,
            pid,
            vec![panel_of("lighting", &["light.brightness"])],
            vec![("light.brightness", caps_slider())],
        );
        info.vendor = vendor.to_owned();
        DeviceInput {
            record,
            module_id: module.to_owned(),
            info,
            snapshot: Snapshot::default(),
            conflict: None,
        }
    }

    #[test]
    fn the_same_product_from_two_modules_becomes_one_card() {
        let mut audio = card(0, "audio", "audio", "Acme", "Acme Foo X", 0x56d);
        audio.info.panels = vec![panel_of("audio", &["light.brightness"])];
        let mut light = card(1, "light", "light", "Acme", "Foo X", 0x56d);
        light.info.panels = vec![
            panel_of("lighting", &["light.brightness"]),
            panel_of("audio", &["light.brightness"]),
        ];
        let bundle = Bundle::build(Vec::new(), vec![audio, light]);
        assert_eq!(bundle.devices.len(), 1);
        let merged = &bundle.devices[0];
        assert_eq!(merged.name, "Foo X");
        assert_eq!(merged.records.len(), 2);
        assert_eq!(merged.modules.len(), 2);
        // Panels with the same id join; new ones are added.
        let labels: Vec<&str> = merged
            .panels
            .iter()
            .map(|panel| panel.id.as_str())
            .collect();
        assert_eq!(labels, ["audio", "lighting"]);
        assert_eq!(merged.panels[0].blocks.len(), 2);
        // Every block edits a setting that is owned by the right record.
        let owners: Vec<usize> = merged
            .settings
            .iter()
            .map(|setting| setting.record)
            .collect();
        assert_eq!(owners, [0, 1]);
        for panel in &merged.panels {
            for block in &panel.blocks {
                if let BlockVm::Slider { setting, .. } = block {
                    assert!(*setting < merged.settings.len());
                }
            }
        }
        let record_of_block = |panel: usize, block: usize| match &merged.panels[panel].blocks[block]
        {
            BlockVm::Slider { setting, .. } => merged.settings[*setting].record,
            other => panic!("{other:?}"),
        };
        assert_eq!(record_of_block(0, 0), 0);
        assert_eq!(record_of_block(0, 1), 1);
        assert_eq!(record_of_block(1, 0), 1);
    }

    #[test]
    fn identical_units_from_one_module_never_merge() {
        let one = card(0, "mice", "m1", "Acme", "Mouse", 0x1234);
        let two = card(1, "mice", "m2", "Acme", "Mouse", 0x1234);
        let bundle = Bundle::build(Vec::new(), vec![one, two]);
        assert_eq!(bundle.devices.len(), 2);
        assert!(
            bundle
                .devices
                .iter()
                .all(|device| device.records.len() == 1)
        );
    }

    #[test]
    fn ambiguous_pairings_and_different_products_stay_separate() {
        // Two units in one module plus one in another: no way to pair them.
        let cards = vec![
            card(0, "a", "a1", "Acme", "Mouse", 0x1234),
            card(1, "a", "a2", "Acme", "Mouse", 0x1234),
            card(2, "b", "b1", "Acme", "Mouse", 0x1234),
        ];
        assert_eq!(Bundle::build(Vec::new(), cards).devices.len(), 3);
        // Same pid, different vendor.
        let cards = vec![
            card(0, "a", "a1", "Acme", "Thing", 0x1234),
            card(1, "b", "b1", "Other", "Thing", 0x1234),
        ];
        assert_eq!(Bundle::build(Vec::new(), cards).devices.len(), 2);
        // Different pid.
        let cards = vec![
            card(0, "a", "a1", "Acme", "Thing", 0x1234),
            card(1, "b", "b1", "Acme", "Thing", 0x1235),
        ];
        assert_eq!(Bundle::build(Vec::new(), cards).devices.len(), 2);
    }

    #[test]
    fn vendor_prefix_is_not_repeated_in_the_name() {
        assert_eq!(
            display_name("Razer", "Razer Kraken V4 X", "k"),
            "Kraken V4 X"
        );
        assert_eq!(display_name("razer", "RAZER Kraken", "k"), "Kraken");
        assert_eq!(display_name("Razer", "Razerblade", "k"), "Razerblade");
        assert_eq!(display_name("Razer", "Razer", "k"), "Razer");
        assert_eq!(display_name("", "Kraken", "k"), "Kraken");
        assert_eq!(display_name("Acme", "", "id-1"), "id-1");
    }

    #[test]
    fn order_and_nav_indices_are_stable() {
        assert_eq!(VIEW_DEVICES, 0);
        assert_eq!(VIEW_SETTINGS, 1);
        assert_eq!(VIEW_MODULES, 2);
        assert_eq!(VIEW_ABOUT, 3);
        assert_eq!(VIEW_DEVICE, 4);
    }
}
