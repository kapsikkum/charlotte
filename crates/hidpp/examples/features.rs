//! Diagnostic: print the HID++ feature map for one hidraw node.
//!
//! Build with `cargo run -p charlotte-hidpp --example features -- /dev/hidrawN`.

use charlotte_hidpp::Device;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: features <hidraw path>")?;
    let mut device = Device::at(charlotte_hid::open(&path)?, 0x00);
    if device.feature(0x0000).is_none() {
        device = Device::at(charlotte_hid::open(&path)?, 0xFF);
    }

    let candidates = [
        0x0000u16, 0x0001, 0x0003, 0x0005, 0x1000, 0x1001, 0x1004, 0x1300, 0x1814, 0x1815, 0x1b04,
        0x1df3, 0x1e00, 0x2110, 0x2111, 0x2201, 0x2205, 0x8060, 0x8061, 0x8070, 0x8071, 0x8080,
        0x8081, 0x8100,
    ];
    for id in candidates {
        match device.feature(id) {
            Some(info) => println!(
                "{id:#06x} present index={:#04x} type={:#04x} version={:#04x}",
                info.index, info.kind, info.version
            ),
            None => println!("{id:#06x} absent"),
        }
    }

    if let Some(raw) = std::env::args().nth(2) {
        let id = u16::from_str_radix(raw.trim_start_matches("0x"), 16)?;
        let Some(info) = device.feature(id) else {
            println!("{id:#06x} absent");
            return Ok(());
        };
        let params: Vec<u8> = std::env::args()
            .nth(3)
            .map(|raw| {
                raw.as_bytes()
                    .chunks(2)
                    .filter_map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
                    .collect()
            })
            .unwrap_or_else(|| vec![0]);
        for function in 0..=15u8 {
            match device.call_index(info.index, function, &params) {
                Ok(reply) => println!("fn {function:02} ok   {reply:02x?}"),
                Err(error) => println!("fn {function:02} err  {error}"),
            }
        }
    }
    Ok(())
}
