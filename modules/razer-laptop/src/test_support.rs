//! Test-only transports. Not part of the shipped module.

use anyhow::Result;
use librazer::packet::{Packet, ResponseError};
use librazer::transport::HidTransport;

/// A librazer [`HidTransport`] answered by a closure. The command layer is the
/// only validation above the seam, so a response only needs the right arg bytes
/// (librazer's own `MockTransport` documents the same contract).
type Responder = Box<dyn Fn(&Packet) -> Result<Packet>>;

pub struct ScriptedTransport {
    responder: Responder,
}

impl ScriptedTransport {
    pub fn new(responder: impl Fn(&Packet) -> Result<Packet> + 'static) -> Self {
        Self {
            responder: Box::new(responder),
        }
    }

    pub fn always_err(error: ResponseError) -> Self {
        Self::new(move |_| Err(anyhow::Error::new(error)))
    }

    /// Fixed replies for every register this module reads, and an echo for every
    /// write. Enough to exercise capability building without hardware.
    pub fn canned() -> Self {
        Self::new(|request| {
            let command = request.command();
            let zone = request.get_args().get(1).copied().unwrap_or(0);
            let cluster = request.get_args().get(1).copied().unwrap_or(0);
            let args: Vec<u8> = match command {
                0x0d85 => vec![2, 60, 50, 0, 0],
                0x078c => vec![13, 13],
                0x0d88 => vec![0, zone, 28],
                0x0d82 => vec![0, zone, 4, 0],
                0x0d87 => vec![0, cluster, 1],
                0x0d81 => vec![0, zone, 40],
                0x0792 => vec![0xd0],
                0x0383 => vec![1, 5, 128],
                0x0f82 => vec![1, 5, 3],
                0x0380 => vec![1, 4, 1],
                0x0382 => vec![1, 4, 2],
                _ => request.get_args()[..request.data_len()].to_vec(),
            };
            let mut reply = Packet::new(command, &[]);
            reply.set_args(&args);
            Ok(reply)
        })
    }
}

impl HidTransport for ScriptedTransport {
    fn send(&self, packet: Packet) -> Result<Packet> {
        (self.responder)(&packet)
    }

    fn pause(&self, _duration: std::time::Duration) {}
}
