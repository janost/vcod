//! The system clipboard, read for a paste into a text field.

use std::sync::mpsc;
use std::time::Duration;

use vcod_common::game::Game;
use winit::keyboard::{Key, KeyCode, ModifiersState};

/// How long a paste waits: on X11 and Wayland the program that copied the
/// text sends it, and one that hangs never does.
const WAIT: Duration = Duration::from_millis(500);

/// Whether a key pastes: Shift+Insert (CoDMP.exe 0x40c8d9), or Ctrl+V where the layout has the V
/// (0x40ca89). With Alt it is Windows' AltGr, which types a character.
pub(crate) fn is_paste(code: KeyCode, key: &Key, mods: ModifiersState) -> bool {
    let v = match key {
        Key::Character(c) if c.is_ascii() => c.eq_ignore_ascii_case("v"),
        _ => code == KeyCode::KeyV,
    };
    match (mods.control_key(), mods.shift_key(), mods.alt_key()) {
        (true, false, false) => v,
        (false, true, false) => code == KeyCode::Insert,
        _ => false,
    }
}

/// The clipboard's [`first_line`]; empty, with a line in the log, when it
/// holds no text.
pub(crate) fn read(game: Game) -> String {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let text = arboard::Clipboard::new().and_then(|mut c| c.get_text());
        let _ = tx.send(text);
    });
    match rx.recv_timeout(WAIT) {
        Ok(Ok(text)) => return first_line(&text, game),
        Ok(Err(e)) => log::warn!("nothing pasted: {e}"),
        Err(_) => log::warn!("nothing pasted: the program that copied the text does not answer"),
    }
    String::new()
}

/// What a paste types: the first line that is not empty (`strtok`, CoDMP.exe 0x463300), what a
/// field takes of it and no more than the longest field.
pub(crate) fn first_line(text: &str, game: Game) -> String {
    text.split(['\n', '\r', '\u{8}'])
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .chars()
        .filter(|&c| crate::console::typed(c, game))
        .take(crate::console::FIELD_MAX)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_v_and_shift_insert_paste_whatever_the_layout() {
        use ModifiersState as M;
        let char = |c: &str| Key::Character(c.into());
        for (code, key, mods, pastes) in [
            (KeyCode::KeyV, char("v"), M::CONTROL, true),
            (KeyCode::KeyV, char("V"), M::CONTROL, true),
            (KeyCode::KeyV, char("v"), M::empty(), false),
            (KeyCode::KeyV, char("@"), M::CONTROL | M::ALT, false),
            // Dvorak's V and what stands on V there; a Cyrillic V key.
            (KeyCode::Period, char("v"), M::CONTROL, true),
            (KeyCode::KeyV, char("k"), M::CONTROL, false),
            (KeyCode::KeyV, char("\u{43c}"), M::CONTROL, true),
            (KeyCode::Insert, char(""), M::SHIFT, true),
            (KeyCode::Insert, char(""), M::empty(), false),
        ] {
            assert_eq!(
                is_paste(code, &key, mods),
                pastes,
                "{code:?} {key:?} {mods:?}"
            );
        }
    }
}
