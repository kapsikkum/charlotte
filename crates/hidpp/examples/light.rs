//! Diagnostic: read and set lighting on one hidraw node.
//!
//! `cargo run -p charlotte-hidpp --example light -- /dev/hidrawN [rrggbb]`

use charlotte_hidpp::features::lighting::Rgb;
use charlotte_hidpp::features::lighting::{self, LedEffect};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: light <hidraw path> [rrggbb]")?;
    let color = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "ff0000".to_owned());
    let color = Rgb::parse(&format!("#{color}")).ok_or("bad colour")?;

    let mut device = charlotte_hidpp::Device::new(charlotte_hid::open(&path)?)?;
    println!("index {:#04x}", device.index());
    println!("before: {:?}", {
        let state = device.led_effects()?;
        state.zones.first().map(|zone| zone.effect)
    });
    for attempt in 0..5 {
        let result = device.set_led_effect(0, &LedEffect::fixed(color));
        println!("set {attempt}: {result:?}");
        if result.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    let state = lighting::read(&mut device)?;
    for zone in &state.zones {
        println!("after: zone {} {:?}", zone.zone.index, zone.effect);
    }
    Ok(())
}
