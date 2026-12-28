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

/// Runs `install`, which puts a handler on SIGHUP, then ignores the signal again if it was ignored
/// before: `nohup` starts a program so.
#[cfg(unix)]
pub fn keep_ignored_hangup<T>(install: impl FnOnce() -> T) -> T {
    // SAFETY: a null new action only reads the old one into `old`.
    let ignored = unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGHUP, std::ptr::null(), &mut old) == 0
            && old.sa_sigaction == libc::SIG_IGN
    };
    let installed = install();
    if ignored {
        // SAFETY: installs `SIG_IGN`, no handler code runs.
        unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };
    }
    installed
}

#[cfg(not(unix))]
pub fn keep_ignored_hangup<T>(install: impl FnOnce() -> T) -> T {
    install()
}

/// The console's input mode to put back, 0 when nothing changed it.
#[cfg(windows)]
static INPUT_MODE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// QuickEdit stays off until its drop or [`exit`] ([`no_quick_edit`]).
#[must_use]
pub struct NoQuickEdit(());

/// Turns off QuickEdit: with it a click into the classic console window selects text, and until
/// a key ends that every write to the console waits, a log line on the frame loop too. The mode
/// is the console's, not the process's, so the shell gets it back.
pub fn no_quick_edit() -> NoQuickEdit {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{
            ENABLE_EXTENDED_FLAGS, ENABLE_INSERT_MODE, ENABLE_QUICK_EDIT_MODE, GetConsoleMode,
            GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
        };
        let mut mode = 0;
        // SAFETY: a stdin that is no console fails the call; `mode` outlives it.
        if unsafe { GetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), &mut mode) } != 0 {
            // Without this flag the other two are not reported; both are on by default.
            if mode & ENABLE_EXTENDED_FLAGS == 0 {
                mode |= ENABLE_EXTENDED_FLAGS | ENABLE_INSERT_MODE | ENABLE_QUICK_EDIT_MODE;
            }
            let off = mode & !ENABLE_QUICK_EDIT_MODE;
            // SAFETY: the console the call above read.
            if unsafe { SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), off) } != 0 {
                INPUT_MODE.store(mode, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
    NoQuickEdit(())
}

impl Drop for NoQuickEdit {
    fn drop(&mut self) {
        restore_console();
    }
}

fn restore_console() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode};
        let mode = INPUT_MODE.swap(0, std::sync::atomic::Ordering::Relaxed);
        if mode != 0 {
            // SAFETY: a mode this process read off the same console.
            unsafe { SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), mode) };
        }
    }
}

/// `std::process::exit`, which drops nothing, with the console's mode put back first.
pub fn exit(code: i32) -> ! {
    restore_console();
    std::process::exit(code)
}
