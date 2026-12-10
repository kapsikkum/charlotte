//! Glue for the two editor overlays: the button action picker and the macro
//! editor. The window only draws what is pushed here; every change is applied
//! through [`State::apply`], so the module validates and reads it back.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use serde_json::json;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::Bridge;
use crate::macros::{
    ComboCapture, MOUSE_PREFIX, MacroDraft, MacroSpec, Recorder, Step, key_name, parse_number,
};
use crate::model::{BlockVm, ChoiceVm};
use crate::state::View;
use crate::worker;
use crate::{AppWindow, Editors, MacroEd, PickerState, UiChoice, UiStep, ui};

/// A recording in progress.
struct Recording {
    recorder: Recorder,
    /// Steps that were in the macro before recording began.
    base: Vec<Step>,
    started: Option<Instant>,
}

struct MacroSession {
    device: usize,
    setting: usize,
    slot: String,
    spec: Arc<MacroSpec>,
    draft: MacroDraft,
    recording: Option<Recording>,
    error: String,
    status: String,
    advanced: bool,
}

struct PickerSession {
    device: usize,
    setting: usize,
    key: String,
    keys: Arc<Vec<String>>,
    combo: Option<ComboCapture>,
}

#[derive(Default)]
struct Sessions {
    editor: Option<MacroSession>,
    picker: Option<PickerSession>,
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn number_text(value: u64) -> String {
    if value == 0 {
        String::new()
    } else {
        value.to_string()
    }
}

fn kind_index(kind: &str) -> i32 {
    match kind {
        "tap" => 0,
        "down" => 1,
        "up" => 2,
        "delay" => 3,
        "click" => 4,
        "mouse_down" => 5,
        "mouse_up" => 6,
        _ => 7,
    }
}

// ---------------------------------------------------------------------------
// Macro editor view
// ---------------------------------------------------------------------------

fn push_texts(ui: &AppWindow, session: &MacroSession) {
    let editor = ui.global::<MacroEd>();
    let draft = &session.draft;
    editor.set_name(draft.name.clone().into());
    editor.set_count(draft.count.to_string().into());
    editor.set_interval(number_text(draft.interval_ms).into());
    editor.set_hold(number_text(draft.hold_ms).into());
}

fn push_preview(ui: &AppWindow, session: &MacroSession) {
    let editor = ui.global::<MacroEd>();
    editor.set_preview(session.draft.preview(&session.spec).into());
    let notes = session.draft.timing_notes(&session.spec);
    editor.set_hint(notes.hint.into());
    editor.set_hint_error(notes.problem);
    editor.set_warning(notes.warning.into());
    editor.set_error(session.error.clone().into());
    editor.set_status(session.status.clone().into());
}

/// Everything except the text fields, which keep what the user is typing.
fn push_structure(ui: &AppWindow, session: &MacroSession) {
    let editor = ui.global::<MacroEd>();
    let spec = &session.spec;
    let draft = &session.draft;
    editor.set_modes(model(
        spec.modes
            .iter()
            .map(|mode| UiChoice {
                value: mode.value.clone().into(),
                label: if mode.label.is_empty() {
                    mode.value.clone()
                } else {
                    mode.label.clone()
                }
                .into(),
                on: mode.value == draft.mode,
            })
            .collect(),
    ));
    editor.set_add_kinds(model(
        spec.step_kinds
            .iter()
            .map(|kind| UiChoice {
                value: kind.value.clone().into(),
                label: if kind.label.is_empty() {
                    kind.value.clone()
                } else {
                    kind.label.clone()
                }
                .into(),
                on: false,
            })
            .collect(),
    ));
    editor.set_show_count(spec.mode_uses(&draft.mode, "count"));
    editor.set_show_interval(spec.mode_uses(&draft.mode, "interval_ms"));
    editor.set_show_hold(spec.mode_uses(&draft.mode, "hold_ms"));
    editor.set_hold_placeholder(
        if spec.default_hold_ms > 0 {
            format!("default ({} ms)", spec.default_hold_ms)
        } else {
            "default".to_owned()
        }
        .into(),
    );
    let last = draft.steps.len().saturating_sub(1);
    editor.set_steps(model(
        draft
            .steps
            .iter()
            .enumerate()
            .map(|(index, step)| UiStep {
                index: index as i32,
                kind: kind_index(&step.kind),
                kind_label: draft.kind_label(spec, index).into(),
                keys: step.field_text().to_owned().into(),
                ms: number_text(step.ms).into(),
                hold: number_text(step.hold_ms).into(),
                first: index == 0,
                last: index == last,
            })
            .collect(),
    ));
    editor.set_recording(session.recording.is_some());
    editor.set_unreadable(draft.unreadable);
    editor.set_advanced(session.advanced);
    editor.set_script(draft.script.clone().into());
    push_preview(ui, session);
}

fn finish_recording(session: &mut MacroSession) {
    let Some(mut recording) = session.recording.take() else {
        return;
    };
    // Anything still down when recording stops is released at once.
    let at = recording
        .started
        .map_or(0, |started| started.elapsed().as_millis() as u64);
    for key in recording.recorder.held().to_vec() {
        recording.recorder.event(at, &key, false);
    }
    let captured = recording.recorder.steps(&session.spec);
    let count = captured.len();
    session.draft.steps = recording.base;
    session.draft.steps.extend(captured);
    session.draft.unreadable = false;
    session.status = if count == 0 {
        "Nothing was recorded".to_owned()
    } else {
        format!(
            "Recorded {count} step{}. Edit any of them below.",
            if count == 1 { "" } else { "s" }
        )
    };
}

fn show_recording(session: &mut MacroSession) {
    if let Some(recording) = &session.recording {
        let mut steps = recording.base.clone();
        steps.extend(recording.recorder.steps(&session.spec));
        session.draft.steps = steps;
    }
}

// ---------------------------------------------------------------------------
// Applying
// ---------------------------------------------------------------------------

/// Queue one value on the worker thread. The module validates and reads it
/// back there; the outcome arrives as a worker update on the main window, so
/// the only error this can report synchronously is a stale device/setting.
fn apply(
    ui: &AppWindow,
    bridge: &Rc<Bridge>,
    device: usize,
    setting: usize,
    value: &str,
) -> Result<(), String> {
    let (module, device_id, setting_key) = bridge
        .identity(device as i32, setting as i32)
        .ok_or_else(|| "device or setting is gone".to_owned())?;
    bridge.send(
        ui,
        worker::Command::Apply {
            module,
            device_id,
            setting_key,
            raw: value.to_owned(),
        },
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Opening
// ---------------------------------------------------------------------------

enum Target {
    Macro {
        label: String,
        spec: Arc<MacroSpec>,
        draft: MacroDraft,
    },
    Picker {
        label: String,
        current: String,
        current_label: String,
        choices: Arc<Vec<ChoiceVm>>,
        keys: Arc<Vec<String>>,
        hint: String,
    },
}

fn find_target(view: &View, device: usize, setting: usize, key: &str) -> Option<Target> {
    let device = view.bundle.device(device)?;
    for panel in &device.panels {
        for block in &panel.blocks {
            match block {
                BlockVm::MacroSlot {
                    label,
                    key: slot,
                    spec,
                    draft,
                    setting: at,
                    ..
                } if *at == setting && slot == key => {
                    return Some(Target::Macro {
                        label: label.clone(),
                        spec: Arc::clone(spec),
                        draft: draft.clone(),
                    });
                }
                BlockVm::ActionPick {
                    label,
                    key: button,
                    current,
                    current_label,
                    choices,
                    keys,
                    hint,
                    setting: at,
                } if *at == setting && button == key => {
                    return Some(Target::Picker {
                        label: label.clone(),
                        current: current.clone(),
                        current_label: current_label.clone(),
                        choices: Arc::clone(choices),
                        keys: Arc::clone(keys),
                        hint: hint.clone(),
                    });
                }
                _ => {}
            }
        }
    }
    None
}

fn push_picker_choices(ui: &AppWindow, choices: &[ChoiceVm], current: &str) {
    ui.global::<PickerState>().set_choices(model(
        choices
            .iter()
            .map(|choice| UiChoice {
                value: choice.value.clone().into(),
                label: choice.label.clone().into(),
                on: choice.value == current,
            })
            .collect(),
    ));
}

/// Register every callback of both editors on the window.
pub fn install(app: &AppWindow, bridge: &Rc<Bridge>) {
    let sessions = Rc::new(RefCell::new(Sessions::default()));
    install_open(app, bridge, &sessions);
    install_picker(app, bridge, &sessions);
    install_macro_fields(app, &sessions);
    install_macro_steps(app, &sessions);
    install_macro_actions(app, bridge, &sessions);
}

fn install_open(app: &AppWindow, bridge: &Rc<Bridge>, sessions: &Rc<RefCell<Sessions>>) {
    let weak = app.as_weak();
    let bridge = Rc::clone(bridge);
    let sessions = Rc::clone(sessions);
    app.global::<Editors>().on_open(move |setting, key| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        let device = ui.get_device_index();
        if device < 0 {
            return;
        }
        let (device, setting) = (device as usize, setting as usize);
        let target = find_target(&bridge.view.borrow(), device, setting, key.as_str());
        match target {
            Some(Target::Macro { label, spec, draft }) => {
                let session = MacroSession {
                    device,
                    setting,
                    slot: key.to_string(),
                    spec,
                    draft,
                    recording: None,
                    error: String::new(),
                    status: String::new(),
                    advanced: false,
                };
                let editor = ui.global::<MacroEd>();
                editor.set_title(label.into());
                editor.set_busy(false);
                push_texts(&ui, &session);
                push_structure(&ui, &session);
                sessions.borrow_mut().editor = Some(session);
                editor.set_open(true);
            }
            Some(Target::Picker {
                label,
                current,
                current_label,
                choices,
                keys,
                hint,
            }) => {
                let picker = ui.global::<PickerState>();
                picker.set_title(label.into());
                picker.set_current(current_label.into());
                picker.set_hint(hint.into());
                picker.set_error("".into());
                picker.set_can_capture(!keys.is_empty());
                picker.set_capturing(false);
                push_picker_choices(&ui, &choices, &current);
                sessions.borrow_mut().picker = Some(PickerSession {
                    device,
                    setting,
                    key: key.to_string(),
                    keys,
                    combo: None,
                });
                picker.set_open(true);
            }
            None => {}
        }
    });
}

// ---------------------------------------------------------------------------
// Picker callbacks
// ---------------------------------------------------------------------------

fn install_picker(app: &AppWindow, bridge: &Rc<Bridge>, sessions: &Rc<RefCell<Sessions>>) {
    let picker = app.global::<PickerState>();

    // Shared by the three ways to choose: a listed action, typed text, or a
    // captured shortcut.
    let submit = {
        let weak = app.as_weak();
        let bridge = Rc::clone(bridge);
        let sessions = Rc::clone(sessions);
        Rc::new(move |value: String| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let target = sessions
                .borrow()
                .picker
                .as_ref()
                .map(|session| (session.device, session.setting, session.key.clone()));
            let Some((device, setting, key)) = target else {
                return;
            };
            let payload = json!({ key: value }).to_string();
            let picker = ui.global::<PickerState>();
            match apply(&ui, &bridge, device, setting, &payload) {
                Ok(()) => {
                    sessions.borrow_mut().picker = None;
                    picker.set_capturing(false);
                    picker.set_open(false);
                }
                Err(error) => picker.set_error(error.into()),
            }
        })
    };

    {
        let submit = Rc::clone(&submit);
        picker.on_choose(move |value| submit(value.to_string()));
    }
    {
        let submit = Rc::clone(&submit);
        let weak = app.as_weak();
        picker.on_custom(move |text| {
            let text = text.trim();
            if text.is_empty() {
                if let Some(ui) = weak.upgrade() {
                    ui.global::<PickerState>()
                        .set_error("Type an action first, for example key:ctrl+shift+a".into());
                }
                return;
            }
            submit(text.to_owned());
        });
    }
    {
        let weak = app.as_weak();
        let sessions = Rc::clone(sessions);
        picker.on_toggle_capture(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let picker = ui.global::<PickerState>();
            let capturing = !picker.get_capturing();
            if let Some(session) = sessions.borrow_mut().picker.as_mut() {
                session.combo = capturing.then(ComboCapture::default);
            }
            picker.set_capturing(capturing);
            picker.set_error("".into());
        });
    }
    {
        let submit = Rc::clone(&submit);
        let weak = app.as_weak();
        let sessions = Rc::clone(sessions);
        picker.on_key_event(move |text, down| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let picker = ui.global::<PickerState>();
            let name = match key_name(text.as_str()) {
                Ok(name) => name,
                Err(error) => {
                    if down {
                        picker.set_error(error.into());
                    }
                    return;
                }
            };
            let completed = {
                let mut sessions = sessions.borrow_mut();
                let Some(session) = sessions.picker.as_mut() else {
                    return;
                };
                if !session.keys.is_empty() && !session.keys.contains(&name) {
                    drop(sessions);
                    if down {
                        picker.set_error(format!("“{name}” can't be stored on this device").into());
                    }
                    return;
                }
                session
                    .combo
                    .as_mut()
                    .and_then(|combo| combo.event(&name, down))
            };
            if let Some(combo) = completed {
                submit(format!("key:{combo}"));
            }
        });
    }
    {
        let weak = app.as_weak();
        let sessions = Rc::clone(sessions);
        picker.on_close(move || {
            sessions.borrow_mut().picker = None;
            if let Some(ui) = weak.upgrade() {
                let picker = ui.global::<PickerState>();
                picker.set_capturing(false);
                picker.set_open(false);
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Macro editor callbacks
// ---------------------------------------------------------------------------

/// Run `edit` on the open macro session and hand the result to `then`.
fn with_session(
    weak: &slint::Weak<AppWindow>,
    sessions: &Rc<RefCell<Sessions>>,
    edit: impl FnOnce(&mut MacroSession),
    then: impl FnOnce(&AppWindow, &MacroSession),
) {
    let Some(ui) = weak.upgrade() else {
        return;
    };
    let mut sessions = sessions.borrow_mut();
    if let Some(session) = sessions.editor.as_mut() {
        edit(session);
        then(&ui, session);
    }
}

fn install_macro_fields(app: &AppWindow, sessions: &Rc<RefCell<Sessions>>) {
    let editor = app.global::<MacroEd>();

    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_set_mode(move |index| {
            with_session(
                &weak,
                &sessions,
                |session| {
                    session.draft.set_mode(&session.spec, index as usize);
                    session.error.clear();
                },
                push_structure,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_set_name(move |text| {
            with_session(
                &weak,
                &sessions,
                |session| {
                    let limit = session.spec.max_name;
                    if text.chars().count() > limit {
                        session.error = format!("The name can be at most {limit} characters");
                    } else {
                        session.error.clear();
                        session.draft.name = text.to_string();
                    }
                },
                push_preview,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_set_count(move |text| {
            with_session(
                &weak,
                &sessions,
                |session| match parse_number(text.as_str(), "Repeat count", session.spec.max_count)
                {
                    Ok(count) => {
                        session.draft.count = count.max(1);
                        session.error.clear();
                    }
                    Err(error) => session.error = error,
                },
                push_preview,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_set_interval(move |text| {
            with_session(
                &weak,
                &sessions,
                |session| match parse_number(text.as_str(), "Firing interval", session.spec.max_ms)
                {
                    Ok(ms) => {
                        session.draft.interval_ms = ms;
                        session.error.clear();
                    }
                    Err(error) => session.error = error,
                },
                push_preview,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_set_hold(move |text| {
            with_session(
                &weak,
                &sessions,
                |session| match parse_number(text.as_str(), "Key hold time", session.spec.max_ms) {
                    Ok(ms) => {
                        session.draft.hold_ms = ms;
                        session.error.clear();
                    }
                    Err(error) => session.error = error,
                },
                push_preview,
            );
        });
    }
}

fn install_macro_steps(app: &AppWindow, sessions: &Rc<RefCell<Sessions>>) {
    let editor = app.global::<MacroEd>();

    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_add_step(move |kind| {
            with_session(
                &weak,
                &sessions,
                |session| {
                    session.draft.add_step(&session.spec, kind.as_str());
                    session.error.clear();
                },
                push_structure,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_remove_step(move |index| {
            with_session(
                &weak,
                &sessions,
                |session| session.draft.remove_step(index as usize),
                push_structure,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_move_step(move |index, direction| {
            with_session(
                &weak,
                &sessions,
                |session| session.draft.move_step(index as usize, direction),
                push_structure,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_cycle_kind(move |index| {
            with_session(
                &weak,
                &sessions,
                |session| session.draft.cycle_step_kind(&session.spec, index as usize),
                push_structure,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_clear_steps(move || {
            with_session(
                &weak,
                &sessions,
                |session| {
                    session.draft.steps.clear();
                    session.status.clear();
                },
                push_structure,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_set_keys(move |index, text| {
            with_session(
                &weak,
                &sessions,
                |session| {
                    if let Some(step) = session.draft.steps.get_mut(index as usize) {
                        step.set_field_text(text.as_str());
                    }
                    session.error.clear();
                },
                push_preview,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_set_ms(move |index, text| {
            with_session(
                &weak,
                &sessions,
                |session| match parse_number(text.as_str(), "The wait", session.spec.max_ms) {
                    Ok(ms) => {
                        if let Some(step) = session.draft.steps.get_mut(index as usize) {
                            step.ms = ms;
                        }
                        session.error.clear();
                    }
                    Err(error) => session.error = error,
                },
                push_preview,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_set_step_hold(move |index, text| {
            with_session(
                &weak,
                &sessions,
                |session| match parse_number(text.as_str(), "The hold time", session.spec.max_ms) {
                    Ok(ms) => {
                        if let Some(step) = session.draft.steps.get_mut(index as usize) {
                            step.hold_ms = ms;
                        }
                        session.error.clear();
                    }
                    Err(error) => session.error = error,
                },
                push_preview,
            );
        });
    }
}

fn install_macro_actions(app: &AppWindow, bridge: &Rc<Bridge>, sessions: &Rc<RefCell<Sessions>>) {
    let editor = app.global::<MacroEd>();

    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_toggle_record(move || {
            with_session(
                &weak,
                &sessions,
                |session| {
                    if session.recording.is_some() {
                        finish_recording(session);
                    } else {
                        session.recording = Some(Recording {
                            recorder: Recorder::default(),
                            base: session.draft.steps.clone(),
                            started: None,
                        });
                        session.status =
                            "Press the keys you want, at the pace you want.".to_owned();
                        session.error.clear();
                    }
                },
                push_structure,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_key_event(move |text, down| {
            with_session(
                &weak,
                &sessions,
                |session| record_key(session, text.as_str(), down),
                push_structure,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_mouse_event(move |button, down| {
            with_session(
                &weak,
                &sessions,
                |session| record_mouse(session, button.as_str(), down),
                push_structure,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_toggle_advanced(move || {
            with_session(
                &weak,
                &sessions,
                |session| session.advanced = !session.advanced,
                push_structure,
            );
        });
    }
    {
        let (weak, sessions) = (app.as_weak(), Rc::clone(sessions));
        editor.on_close(move || {
            sessions.borrow_mut().editor = None;
            if let Some(ui) = weak.upgrade() {
                ui.global::<MacroEd>().set_open(false);
            }
        });
    }

    // Saving: either the structured macro or the script text.
    let save = {
        let weak = app.as_weak();
        let bridge = Rc::clone(bridge);
        let sessions = Rc::clone(sessions);
        Rc::new(move |script: Option<String>| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let target = {
                let sessions = sessions.borrow();
                let Some(session) = sessions.editor.as_ref() else {
                    return;
                };
                let entry = match script {
                    Some(text) => json!(text),
                    None => session.draft.to_value(&session.spec),
                };
                (
                    session.device,
                    session.setting,
                    json!({ session.slot.clone(): entry }).to_string(),
                )
            };
            let editor = ui.global::<MacroEd>();
            editor.set_busy(true);
            let result = apply(&ui, &bridge, target.0, target.1, &target.2);
            editor.set_busy(false);
            match result {
                Ok(()) => {
                    sessions.borrow_mut().editor = None;
                    editor.set_open(false);
                }
                Err(error) => {
                    if let Some(session) = sessions.borrow_mut().editor.as_mut() {
                        session.error = error;
                        push_preview(&ui, session);
                    }
                }
            }
        })
    };
    {
        let save = Rc::clone(&save);
        editor.on_save(move || save(None));
    }
    {
        let save = Rc::clone(&save);
        editor.on_save_script(move |text| save(Some(text.to_string())));
    }
}

/// Feed one pointer button event from the capture box into the recording.
/// `button` is Slint's button name; only clicks inside the focused box reach
/// here, and only while recording.
fn record_mouse(session: &mut MacroSession, button: &str, down: bool) {
    let Some(recording) = session.recording.as_mut() else {
        return;
    };
    if !session.spec.supports_mouse_button(button) {
        if down {
            session.status = if session.spec.has_kind("click") {
                format!(
                    "the {button} mouse button can't be stored on this device yet, so it was skipped"
                )
            } else {
                "this device can't store mouse buttons in a macro, so the click was skipped"
                    .to_owned()
            };
        }
        return;
    }
    let now = Instant::now();
    let started = *recording.started.get_or_insert(now);
    let at = now.duration_since(started).as_millis() as u64;
    recording
        .recorder
        .event(at, &format!("{MOUSE_PREFIX}{button}"), down);
    let count = recording.recorder.steps(&session.spec).len();
    session.status = format!(
        "Recording: {count} step{} so far. Press Stop when you are done.",
        if count == 1 { "" } else { "s" }
    );
    show_recording(session);
}

/// Feed one key event from the capture box into the recording.
fn record_key(session: &mut MacroSession, text: &str, down: bool) {
    let Some(recording) = session.recording.as_mut() else {
        return;
    };
    let name = match key_name(text) {
        Ok(name) => name,
        Err(error) => {
            if down {
                session.status = error;
            }
            return;
        }
    };
    if !session.spec.supports_key(&name) {
        if down {
            session.status = if crate::macros::is_modifier(&name) {
                format!(
                    "“{name}” is a modifier key; modifiers are not verified on this device yet, so it was skipped"
                )
            } else {
                format!("“{name}” can't be stored on this device, so it was skipped")
            };
        }
        return;
    }
    let now = Instant::now();
    let started = *recording.started.get_or_insert(now);
    let at = now.duration_since(started).as_millis() as u64;
    recording.recorder.event(at, &name, down);
    let count = recording.recorder.steps(&session.spec).len();
    session.status = format!(
        "Recording: {count} step{} so far. Press Stop when you are done.",
        if count == 1 { "" } else { "s" }
    );
    show_recording(session);
}
