//! SIGINT, SIGTERM and SIGHUP (Ctrl-C and the console window's X on
//! Windows, which tells a program with windows no log-off) as a quit
//! request, so an online client leaves through `NetClient::disconnect`
//! instead of holding its server slot until `sv_timeout`.

use std::sync::atomic::{AtomicBool, Ordering};

static REQUESTED: AtomicBool = AtomicBool::new(false);

/// Installs the handler. The first signal sets the flag the main loops poll;
/// a second one exits at once, for a loop that never polls it.
pub fn install() {
    let on_signal = || {
        if REQUESTED.swap(true, Ordering::Relaxed) {
            vcod_common::os::exit(130);
        }
    };
    let installed = vcod_common::os::keep_ignored_hangup(|| ctrlc::set_handler(on_signal));
    let closed = vcod_common::os::on_console_close(|| {
        REQUESTED.store(true, Ordering::Relaxed);
        true
    });
    if let Err(e) = closed {
        log::warn!("no console close handler: {e}");
    }
    if let Err(e) = installed {
        log::warn!("no quit signal handler: {e}");
    }
}

/// Whether a quit signal has arrived.
pub fn requested() -> bool {
    REQUESTED.load(Ordering::Relaxed)
}
