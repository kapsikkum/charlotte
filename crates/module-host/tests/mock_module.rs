use std::fs;
use std::path::{Path, PathBuf};

use charlotte_device_core::{Change, EventKind, ModuleError, Transport, Value};
use charlotte_module_host::{
    HostError, LoadState, PollOutcome, ProcessModule, discover_in, load_in,
};

fn modules_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../modules")
}

fn enable_dev() {
    // Tests exercise the developer-only mock module.
    unsafe { std::env::set_var("CHARLOTTE_DEV_MODULES", "1") };
}

fn find_mock() -> charlotte_module_host::DiscoveredModule {
    enable_dev();
    let found = discover_in(&[modules_dir()]);
    found
        .into_iter()
        .find(|module| module.manifest.id == "mock")
        .expect("modules/mock is not discoverable")
}

#[test]
fn discovers_mock_module() {
    let mock = find_mock();
    assert_eq!(mock.state, LoadState::Ready);
    assert_eq!(mock.manifest.abi, 1);
    assert!(
        mock.manifest
            .os
            .iter()
            .any(|os| os == "linux" || os == "windows")
    );
    let entry = mock.entry.as_ref().expect("entry point");
    assert!(entry.ends_with(Path::new("modules/mock/module.py")));
}

#[test]
fn speaks_protocol_v1() {
    let mock = find_mock();
    let mut process = ProcessModule::spawn(&mock).expect("spawn mock module");

    assert_eq!(process.hello().abi, 1);
    assert_eq!(process.hello().name, "Charlotte Mock Module");

    let devices = process.enumerate().expect("enumerate");
    assert_eq!(devices.len(), 2);

    let keyboard = devices
        .iter()
        .find(|device| device.id == "keyboard")
        .expect("keyboard");
    assert_eq!(keyboard.transport, Transport::Usb);
    assert_eq!(keyboard.unit_id.as_deref(), Some("MOCK-KB-0001"));
    assert!(keyboard.settings.contains_key("light.matrix"));

    let mouse = devices
        .iter()
        .find(|device| device.id == "mouse")
        .expect("mouse");
    assert_eq!(mouse.transport, Transport::Receiver { slot: 2 });

    process.open("keyboard").expect("open");

    let snapshot = process.read("keyboard").expect("read");
    assert_eq!(
        snapshot.state.get("light.brightness"),
        Some(&Value::Int(70))
    );
    assert_eq!(snapshot.sensors.len(), 1);

    let applied = process
        .apply(
            "keyboard",
            Change {
                key: "light.brightness".to_owned(),
                value: Value::Int(57),
            },
        )
        .expect("apply");
    assert_eq!(applied.requested, Value::Int(57));
    assert_eq!(applied.actual, Value::Int(55));

    let snapshot = process.read("keyboard").expect("read after apply");
    assert_eq!(
        snapshot.state.get("light.brightness"),
        Some(&Value::Int(55))
    );

    let error = process
        .apply(
            "keyboard",
            Change {
                key: "future.unknown".to_owned(),
                value: Value::Int(1),
            },
        )
        .expect_err("unknown key must be rejected");
    match error {
        HostError::Module(ModuleError::Unsupported(message)) => {
            assert!(message.contains("future.unknown"), "{message}");
        }
        other => panic!("expected unsupported, got {other:?}"),
    }

    match process
        .poll_events_timeout("keyboard", 1_000)
        .expect("events")
    {
        PollOutcome::Events(events) => {
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].kind, EventKind::Battery);
            assert_eq!(events[0].device, "keyboard");
        }
        other => panic!("expected a battery event, got {other:?}"),
    }

    assert_eq!(
        process
            .poll_events_timeout("keyboard", 1_000)
            .expect("second events"),
        PollOutcome::Timeout
    );

    process.shutdown();
}

#[test]
fn bad_module_does_not_take_down_the_host() {
    enable_dev();
    let base =
        std::env::temp_dir().join(format!("charlotte-module-host-test-{}", std::process::id()));
    let bad = base.join("broken");
    fs::create_dir_all(&bad).expect("create temp module dir");
    fs::write(
        bad.join("module.toml"),
        "id = \"broken\"\nname = \"Broken\"\nversion = \"0.1.0\"\nabi = 1\nos = [\"linux\"]\narch = [\"x86_64\"]\nentry = \"module.py\"\n",
    )
    .expect("write manifest");
    fs::write(bad.join("module.py"), "import sys\nsys.exit(1)\n").expect("write entry");

    let hosted = load_in(&[base.clone(), modules_dir()]);
    let mock = hosted
        .iter()
        .find(|module| module.id() == "mock")
        .expect("mock still loaded");
    assert_eq!(mock.state, LoadState::Loaded);

    let broken = hosted
        .iter()
        .find(|module| module.id() == "broken")
        .expect("broken discovered");
    assert!(
        matches!(broken.state, LoadState::Failed(_)),
        "{:?}",
        broken.state
    );

    drop(hosted);
    let _ = fs::remove_dir_all(&base);
}
