//! One message box from the desktop, for an error with no terminal to read
//! it in (`fatal::end`). It waits for the player to close it.

#![allow(unsafe_code)]

use std::io::IsTerminal;

/// Whether the player would see nothing without a box: vcod was started from
/// the desktop. On Windows that gives it a console of its own, which closes
/// with it.
#[cfg(windows)]
pub fn wanted() -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    }
    let mut list = [0u32; 2];
    // SAFETY: `list` holds the `count` ids the call may write.
    let on_console = unsafe { GetConsoleProcessList(list.as_mut_ptr(), 2) };
    on_console == 0 || (on_console == 1 && std::io::stderr().is_terminal())
}

#[cfg(not(windows))]
pub fn wanted() -> bool {
    let set = |v: &str| std::env::var_os(v).is_some_and(|v| !v.is_empty());
    let desktop = cfg!(target_os = "macos") || set("DISPLAY") || set("WAYLAND_DISPLAY");
    desktop && !std::io::stderr().is_terminal()
}

#[cfg(windows)]
pub fn show(text: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(
            owner: *mut std::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            kind: u32,
        ) -> i32;
    }
    const MB_ICONERROR: u32 = 0x10;
    const MB_SETFOREGROUND: u32 = 0x1_0000;
    let wide = |s: &str| -> Vec<u16> { s.replace('\0', " ").encode_utf16().chain([0]).collect() };
    let (text, caption) = (wide(text), wide(crate::TITLE));
    // SAFETY: both strings end in a 0 and outlive the call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

/// macOS' `osascript`, else the first of `zenity` and `kdialog` there is.
#[cfg(not(windows))]
pub fn show(text: &str) {
    let zenity = [
        "--error".to_string(),
        "--no-markup".into(),
        format!("--title={}", crate::TITLE),
        format!("--text={text}"),
    ];
    let kdialog = [
        "--title".to_string(),
        crate::TITLE.into(),
        "--error".into(),
        text.into(),
    ];
    let osascript = [
        "-e".to_string(),
        "on run a".into(),
        "-e".into(),
        "display dialog (item 1 of a) with title (item 2 of a) buttons {\"OK\"} with icon stop"
            .into(),
        "-e".into(),
        "end run".into(),
        text.into(),
        crate::TITLE.into(),
    ];
    let tools: &[(&str, &[String])] = match cfg!(target_os = "macos") {
        true => &[("osascript", &osascript)],
        false => &[("zenity", &zenity), ("kdialog", &kdialog)],
    };
    for (tool, args) in tools {
        if std::process::Command::new(tool)
            .args(*args)
            .status()
            .is_ok()
        {
            return;
        }
    }
}
