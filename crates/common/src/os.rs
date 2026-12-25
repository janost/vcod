//! What each system does its own way, under one name here, so callers hold
//! no `cfg`.

#![allow(unsafe_code)]

/// Asks `quit` when Windows is about to end the process with its console, the window's X above all;
/// true gives the main loop some 5 s to end. Goes in after `ctrlc::set_handler`, whose own handler
/// would end it at once: the last one in is asked first. The first `quit` stays.
#[cfg(windows)]
pub fn on_console_close(quit: impl Fn() -> bool + Send + Sync + 'static) -> std::io::Result<()> {
    use std::sync::OnceLock;
    use windows_sys::Win32::System::Console::{
        CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT, SetConsoleCtrlHandler,
    };
    use windows_sys::core::BOOL;

    static QUIT: OnceLock<Box<dyn Fn() -> bool + Send + Sync>> = OnceLock::new();

    /// Runs on a thread of its own; Windows ends the process when it
    /// returns, and `main` returning first ends this thread.
    unsafe extern "system" fn handler(event: u32) -> BOOL {
        let closing = matches!(
            event,
            CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT
        );
        if !closing || !QUIT.get().is_some_and(|quit| quit()) {
            return 0;
        }
        std::thread::sleep(std::time::Duration::from_secs(10));
        1
    }

    let _ = QUIT.set(Box::new(quit));
    // SAFETY: `handler` matches PHANDLER_ROUTINE and touches only `QUIT`.
    match unsafe { SetConsoleCtrlHandler(Some(handler), 1) } {
        0 => Err(std::io::Error::last_os_error()),
        _ => Ok(()),
    }
}

#[cfg(not(windows))]
pub fn on_console_close(_: impl Fn() -> bool + Send + Sync + 'static) -> std::io::Result<()> {
    Ok(())
}
