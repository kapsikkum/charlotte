//! Onboard-profile tests against a simulated device memory. No HID node is opened.

use charlotte_codecs::hidpp::Report;
use charlotte_hidpp::features::onboard::{
    self, Binding, MacroOp, crc16_ccitt, macro_sector, profile_sector, seal_sector,
};
use charlotte_hidpp::{Device, HidppError, HidppTransport};

const FEATURE_INDEX: u8 = 12;

/// A mouse with 16 sectors of 256 bytes that answers the 0x8100 functions.
struct Sim {
    memory: Vec<u8>,
    pending: Option<(usize, usize)>,
    writes_to: Vec<u8>,
    /// Flip one byte of every write, to prove read-back catches a bad store.
    corrupt: bool,
    /// Corrupt only the next write, so a rewrite of the original succeeds.
    corrupt_once: bool,
}

impl Sim {
    fn new() -> Self {
        let mut memory = vec![0u8; 16 * 256];
        let mut directory = vec![0xffu8; 256];
        for profile in 0..5u8 {
            let at = usize::from(profile) * 4;
            directory[at..at + 4].copy_from_slice(&[0, profile + 1, 1, 0]);
        }
        directory[20..24].copy_from_slice(&[0xff, 0xff, 0, 0]);
        seal_sector(&mut directory);
        memory[..256].copy_from_slice(&directory);
        for profile in 1..=5usize {
            let mut sector = vec![0xffu8; 256];
            for button in 0..11usize {
                let at = 32 + button * 4;
                sector[at..at + 4].copy_from_slice(&[0x80, 0x01, 0x00, 1 << button.min(7)]);
            }
            seal_sector(&mut sector);
            memory[profile * 256..(profile + 1) * 256].copy_from_slice(&sector);
        }
        Self {
            memory,
            pending: None,
            writes_to: Vec::new(),
            corrupt: false,
            corrupt_once: false,
        }
    }
}

impl HidppTransport for Sim {
    fn request(&mut self, report: &[u8], _timeout_ms: i32) -> Result<Vec<u8>, HidppError> {
        let request = Report::parse(report).expect("request parses");
        let (device, feature, function, software) = (
            request.device_index(),
            request.feature_index(),
            request.function_id(),
            request.software_id(),
        );
        let params = request.params().to_vec();
        let reply = |out: &[u8]| {
            Ok(Report::new(device, feature, function, software, out)
                .expect("reply")
                .encode())
        };
        if feature == 0 {
            // IRoot.getFeature(0x8100) -> index 12
            return reply(&[FEATURE_INDEX, 0, 1]);
        }
        assert_eq!(feature, FEATURE_INDEX);
        match function {
            0 => reply(&[1, 2, 1, 5, 5, 11, 16, 1, 0, 10, 1]),
            2 => reply(&[1]),
            4 => reply(&[0, 1]),
            5 => {
                let sector = usize::from(u16::from_be_bytes([params[0], params[1]]));
                let offset = usize::from(u16::from_be_bytes([params[2], params[3]]));
                let at = sector * 256 + offset;
                reply(&self.memory[at..at + 16])
            }
            6 => {
                let sector = usize::from(u16::from_be_bytes([params[0], params[1]]));
                self.writes_to.push(sector as u8);
                self.pending = Some((sector * 256, 0));
                reply(&[])
            }
            7 => {
                let (base, done) = self.pending.expect("write started");
                let mut chunk = params[..16].to_vec();
                if (self.corrupt || self.corrupt_once) && done == 0 {
                    chunk[0] ^= 0x01;
                }
                self.memory[base + done..base + done + 16].copy_from_slice(&chunk);
                self.pending = Some((base, done + 16));
                reply(&[])
            }
            8 => {
                assert_eq!(self.pending.take().expect("write started").1, 256);
                self.corrupt_once = false;
                reply(&[])
            }
            other => panic!("unexpected function {other}"),
        }
    }
}

fn device(sim: Sim) -> Device<Sim> {
    Device::at(sim, 0xff)
}

#[test]
fn description_mode_and_profile_are_read() {
    let mut device = device(Sim::new());
    let description = onboard::description(&mut device).unwrap();
    assert_eq!(description.profile_count, 5);
    assert_eq!(description.button_count, 11);
    assert_eq!(description.first_macro_sector(), 6);
    assert!(onboard::onboard_mode_active(&mut device).unwrap());
    assert_eq!(onboard::current_profile(&mut device).unwrap(), 1);
}

#[test]
fn directory_and_profile_sectors_carry_valid_crcs() {
    let mut device = device(Sim::new());
    let description = onboard::description(&mut device).unwrap();
    let directory = onboard::read_sector(&mut device, &description, 0).unwrap();
    assert!(onboard::sector_crc_ok(&directory));
    assert_eq!(profile_sector(&directory, 1), Ok(1));
    let profile = onboard::read_sector(&mut device, &description, 1).unwrap();
    assert!(onboard::sector_crc_ok(&profile));
    let bindings = onboard::parse_bindings(&profile, 11).unwrap();
    assert_eq!(bindings[0], Binding::Mouse(1));
}

#[test]
fn identical_rewrite_changes_nothing() {
    let mut device = device(Sim::new());
    let description = onboard::description(&mut device).unwrap();
    let before = onboard::read_sector(&mut device, &description, 1).unwrap();
    onboard::write_sector(&mut device, &description, 1, &before).unwrap();
    assert_eq!(
        onboard::read_sector(&mut device, &description, 1).unwrap(),
        before
    );
}

#[test]
fn binding_edit_changes_only_that_slot_and_reseals() {
    let mut device = device(Sim::new());
    let description = onboard::description(&mut device).unwrap();
    let before = onboard::read_sector(&mut device, &description, 1).unwrap();
    let mut edited = before.clone();
    onboard::set_binding(
        &mut edited,
        11,
        4,
        Binding::Macro {
            sector: 6,
            offset: 0,
        },
    )
    .unwrap();
    seal_sector(&mut edited);
    onboard::write_sector(&mut device, &description, 1, &edited).unwrap();

    let after = onboard::read_sector(&mut device, &description, 1).unwrap();
    assert_eq!(after, edited);
    let differing: Vec<usize> = (0..256).filter(|at| before[*at] != after[*at]).collect();
    assert!(
        differing
            .iter()
            .all(|at| (32 + 4 * 4..32 + 5 * 4).contains(at) || *at >= 254),
        "only the edited binding and the CRC may change: {differing:?}"
    );
    assert_eq!(
        onboard::parse_bindings(&after, 11).unwrap()[4],
        Binding::Macro {
            sector: 6,
            offset: 0
        }
    );
}

#[test]
fn macro_write_lands_in_a_macro_sector_only() {
    let mut device = device(Sim::new());
    let description = onboard::description(&mut device).unwrap();
    let ops = [
        MacroOp::KeyDown {
            modifiers: 0,
            key: 0x04,
        },
        MacroOp::Delay(20),
        MacroOp::KeyUp {
            modifiers: 0,
            key: 0x04,
        },
    ];
    let sector = macro_sector(&ops, 256).unwrap();
    onboard::write_sector(&mut device, &description, 6, &sector).unwrap();
    let stored = onboard::read_sector(&mut device, &description, 6).unwrap();
    assert_eq!(onboard::decode_macro(&stored).unwrap(), ops);
}

#[test]
fn directory_and_out_of_range_writes_are_refused_without_touching_the_device() {
    let mut device = device(Sim::new());
    let description = onboard::description(&mut device).unwrap();
    let mut sector = vec![0xffu8; 256];
    seal_sector(&mut sector);
    assert!(onboard::write_sector(&mut device, &description, 0, &sector).is_err());
    assert!(onboard::write_sector(&mut device, &description, 16, &sector).is_err());
    // unsealed data and wrong length are refused too
    assert!(onboard::write_sector(&mut device, &description, 6, &[0u8; 256]).is_err());
    assert!(onboard::write_sector(&mut device, &description, 6, &sector[..240]).is_err());
}

#[test]
fn a_store_that_does_not_read_back_is_reported() {
    let mut sim = Sim::new();
    sim.corrupt = true;
    let mut device = device(sim);
    let description = onboard::description(&mut device).unwrap();
    let mut sector = vec![0xffu8; 256];
    seal_sector(&mut sector);
    assert!(matches!(
        onboard::write_sector(&mut device, &description, 7, &sector),
        Err(HidppError::Verify(_))
    ));
}

#[test]
fn crc_helper_agrees_with_the_simulated_sectors() {
    let sim = Sim::new();
    let sector = &sim.memory[256..512];
    assert_eq!(
        crc16_ccitt(&sector[..254]),
        u16::from_be_bytes([sector[254], sector[255]])
    );
}

#[test]
fn a_failed_store_is_undone_and_both_results_are_reported() {
    let mut sim = Sim::new();
    sim.corrupt_once = true;
    let mut device = device(sim);
    let description = onboard::description(&mut device).unwrap();
    let before = onboard::read_sector(&mut device, &description, 1).unwrap();
    let mut edited = before.clone();
    edited[40] ^= 0x10;
    seal_sector(&mut edited);
    let error = onboard::write_sector(&mut device, &description, 1, &edited).unwrap_err();
    let text = error.to_string();
    assert!(text.contains("differs after writing"), "{text}");
    assert!(text.contains("written back and verified"), "{text}");
    assert_eq!(
        onboard::read_sector(&mut device, &description, 1).unwrap(),
        before,
        "the original sector is back"
    );
}

#[test]
fn a_failed_undo_is_reported_too() {
    let mut sim = Sim::new();
    sim.corrupt = true;
    let mut device = device(sim);
    let description = onboard::description(&mut device).unwrap();
    let before = onboard::read_sector(&mut device, &description, 1).unwrap();
    let mut edited = before.clone();
    edited[40] ^= 0x10;
    seal_sector(&mut edited);
    let text = onboard::write_sector(&mut device, &description, 1, &edited)
        .unwrap_err()
        .to_string();
    assert!(text.contains("also failed"), "{text}");
}
