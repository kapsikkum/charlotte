//! Command transport: one Razer request, one validated reply.

use std::thread::sleep;
use std::time::Duration;

use charlotte_codecs::razer::{HID_REPORT_LEN, Request, Response, Status};

/// Failure of one command exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// The device node could not be read or written.
    Io(String),
    /// The reply failed framing checks or did not answer this command.
    Protocol(String),
    /// The device answered "busy" on every retry.
    Busy,
    /// The device does not implement the command.
    NotSupported,
    /// The device actioned the command and rejected it.
    Failed,
}

/// Something that can send a feature report and fetch the reply.
pub trait Feature: Send {
    fn set_report(&mut self, report: &[u8]) -> Result<(), String>;
    fn get_report(&mut self, buf: &mut [u8]) -> Result<usize, String>;
}

/// One keyboard command channel.
pub trait Link: Send {
    fn exchange(&mut self, request: &Request) -> Result<Response, LinkError>;
}

/// Link over a feature-report transport. Retries `busy` replies a few times.
pub struct ReportLink<F: Feature> {
    feature: F,
    settle: Duration,
}

impl<F: Feature> ReportLink<F> {
    pub fn new(feature: F, settle: Duration) -> Self {
        Self { feature, settle }
    }
}

impl<F: Feature> Link for ReportLink<F> {
    fn exchange(&mut self, request: &Request) -> Result<Response, LinkError> {
        for _ in 0..4 {
            self.feature
                .set_report(&request.encode_report())
                .map_err(LinkError::Io)?;
            sleep(self.settle);
            let mut buf = [0u8; HID_REPORT_LEN];
            self.feature.get_report(&mut buf).map_err(LinkError::Io)?;
            let response = Response::parse(&buf).map_err(|e| LinkError::Protocol(e.to_string()))?;
            if response.command() != request.command() {
                return Err(LinkError::Protocol(format!(
                    "asked {} and got {}",
                    request.command(),
                    response.command()
                )));
            }
            match response.status() {
                Status::Successful => return Ok(response),
                Status::Busy => sleep(self.settle * 2),
                Status::NotSupported => return Err(LinkError::NotSupported),
                Status::Failure | Status::Timeout => return Err(LinkError::Failed),
                other => return Err(LinkError::Protocol(format!("status {other}"))),
            }
        }
        Err(LinkError::Busy)
    }
}

/// hidraw-backed feature transport.
pub struct HidFeature(pub charlotte_hid::Handle);

impl Feature for HidFeature {
    fn set_report(&mut self, report: &[u8]) -> Result<(), String> {
        self.0
            .feature_write(report)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn get_report(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        buf[0] = 0;
        self.0.feature_read(buf).map_err(|e| e.to_string())
    }
}
