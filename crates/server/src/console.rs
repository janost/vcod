//! What every server console prints, `Info_Print`, and CoD1's `sv_mapRotation`
//! walk (docs/research/cod11-map-cycle.md section 5;
//! docs/research/cod11-server-handshake.md, "rcon").

use std::collections::VecDeque;

/// `Info_Print`: one line per pair, the key padded to 20 columns and not
/// cut when longer.
pub fn info_print(info: &str) -> String {
    let mut out = String::new();
    let mut parts = info.strip_prefix('\\').unwrap_or(info).split('\\');
    while let Some(k) = parts.next() {
        if k.is_empty() {
            break;
        }
        let v = parts.next().unwrap_or("MISSING VALUE");
        out.push_str(&format!("{k:<20}{v}\n"));
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
pub enum Rotate {
    /// `noautoexec`: UO's `map <m> noautoexec`, after an `exec` word.
    Map {
        map: String,
        noautoexec: bool,
    },
    Restart,
}

/// `sv_mapRotationCurrent`: a queue eaten one token at a time, refilled from
/// `sv_mapRotation` when empty (doc 5).
#[derive(Default, Debug)]
pub struct Rotation {
    pub current: String,
    pub warnings: Vec<String>,
    /// UO's `exec`, `allow_jeeps` and `allow_tanks`, for the caller to run.
    pub uo: Vec<crate::engine::rotation::UoWord>,
}

impl Rotation {
    /// `SV_MapRotate_f`'s loop (doc 5.2) through [`crate::engine::rotation::next_map`]: the
    /// map to load, or `Restart` when the rotation names none. A `gametype` token writes
    /// `gametype`; another than the live value makes the caller drop its `savePersist`.
    pub fn rotate(
        &mut self,
        full: &str,
        gametype: &mut String,
        keywords: crate::engine::rotation::Keywords,
        exists: impl Fn(&str) -> bool,
    ) -> Rotate {
        use crate::engine::rotation::{End, Words, next_map};
        let mut walk = next_map(full, &mut self.current, Words::Cod1, keywords, exists);
        let noautoexec = walk.noautoexec();
        let skipped = walk.skipped();
        self.uo.append(&mut walk.uo);
        if let Some(g) = walk.gametype {
            *gametype = g;
        }
        self.warnings.extend(skipped);
        if let Some(w) = walk.end.warning() {
            self.warnings.push(w.into());
        }
        match walk.end {
            End::Map(map) => Rotate::Map { map, noautoexec },
            _ => Rotate::Restart,
        }
    }
}

/// The lines a builtin queued and `Server::drain_console` eats, one per
/// `tick` (`Cbuf_Execute`).
pub type Console = VecDeque<String>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::rotation::Keywords::Base;

    #[test]
    fn map_rotate_consumes_one_map_per_call_and_wraps() {
        let mut r = Rotation::default();
        let mut gt = "dm".to_string();
        let full = "gametype tdm map mp_carentan map mp_brecourt";
        assert_eq!(
            r.rotate(full, &mut gt, Base, |_| true),
            Rotate::Map {
                map: "mp_carentan".into(),
                noautoexec: false
            }
        );
        assert_eq!(gt, "tdm");
        assert_eq!(
            r.rotate(full, &mut gt, Base, |_| true),
            Rotate::Map {
                map: "mp_brecourt".into(),
                noautoexec: false
            }
        );
        // The queue is empty: refill once from the full list.
        assert_eq!(
            r.rotate(full, &mut gt, Base, |_| true),
            Rotate::Map {
                map: "mp_carentan".into(),
                noautoexec: false
            }
        );
    }

    #[test]
    fn map_rotate_without_a_map_falls_back_to_restart() {
        let mut r = Rotation::default();
        let mut gt = "dm".to_string();
        assert_eq!(r.rotate("", &mut gt, Base, |_| true), Rotate::Restart);
        assert_eq!(
            r.rotate("gametype tdm", &mut gt, Base, |_| true),
            Rotate::Restart
        );
        assert_eq!(gt, "tdm");
    }

    #[test]
    fn map_rotate_warns_on_an_unknown_keyword_and_continues() {
        let mut r = Rotation::default();
        let mut gt = "dm".to_string();
        assert_eq!(
            r.rotate("bogus map mp_ship", &mut gt, Base, |_| true),
            Rotate::Map {
                map: "mp_ship".into(),
                noautoexec: false
            }
        );
        assert_eq!(
            r.warnings,
            vec!["Unknown keyword 'bogus' in sv_mapRotation.".to_string()]
        );
    }

    /// Handshake doc, "rcon": the key padded to 20, a longer one runs into its
    /// value.
    #[test]
    fn info_print_matches_retail() {
        assert_eq!(
            info_print("\\bg_fallDamageMaxHeight\\480\\pmove_msec\\8"),
            "bg_fallDamageMaxHeight480\npmove_msec          8\n"
        );
    }
}
