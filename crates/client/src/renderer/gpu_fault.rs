//! What went wrong on the renderer's device, kept for the head of the next
//! frame (`App::gpu_fault`): wgpu's own handler panics, and it drops the
//! errors of a lost device.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum GpuFault {
    OutOfMemory,
    /// The device by the driver's reason, or the window's surface.
    Lost(String),
}

/// Distinct errors logged a renderer: a frame that fails repeats its own.
const LOG_CAP: usize = 64;

#[derive(Default)]
pub(crate) struct GpuFaults {
    pending: Mutex<Option<GpuFault>>,
    pub(super) logged: Mutex<HashSet<String>>,
}

impl GpuFaults {
    pub(crate) fn watch(device: &wgpu::Device) -> Arc<GpuFaults> {
        let faults = Arc::<GpuFaults>::default();
        let lost = faults.clone();
        device.set_device_lost_callback(move |_, why| lost.raise(GpuFault::Lost(why)));
        let errors = faults.clone();
        device.on_uncaptured_error(Arc::new(move |e| errors.error(&e)));
        faults
    }

    /// A lost device stays the fault until it is taken.
    pub(crate) fn raise(&self, fault: GpuFault) {
        let mut pending = self.pending.lock().unwrap();
        if !matches!(*pending, Some(GpuFault::Lost(_))) {
            *pending = Some(fault);
        }
    }

    pub(crate) fn take(&self) -> Option<GpuFault> {
        self.pending.lock().unwrap().take()
    }

    pub(super) fn error(&self, e: &wgpu::Error) {
        let text = match e {
            wgpu::Error::OutOfMemory { source } => {
                self.raise(GpuFault::OutOfMemory);
                format!("{e}: {source}")
            }
            _ => e.to_string(),
        };
        let mut logged = self.logged.lock().unwrap();
        if logged.len() < LOG_CAP && !logged.contains(&text) {
            log::error!("GPU: {text}");
            logged.insert(text);
        }
    }
}
