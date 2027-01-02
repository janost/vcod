//! Configstrings 0 and 1 and the dvar mirror of CoD2's and CoD4's servers, one
//! routine in both engines (cod2-protocol.md 15.4.1, cod4-handshake.md 2.1),
//! over [`ConnGame`].

use vcod_common::net::protocol::WireGame;

use super::Engine;
use super::conn::ConnGame;
use crate::cvars::flag;

impl<G: ConnGame> Engine<G> {
    /// A spawn's table: the level's, with configstrings 0 and 1 and the dvar mirror the engine's,
    /// the mirror over a cleared block. Writing them clears their modified bits (CoD2
    /// 0x8093486..0x8093514, CoD4 0x8174fe4..0x8175033).
    pub(crate) fn spawn_configstrings(&mut self) {
        if let Some(rt) = G::level_script(self) {
            self.core.configstrings = rt.configstrings().to_vec();
        }
        self.core.configstrings[0] = G::serverinfo(self).to_string();
        self.core.configstrings[1] = G::configstring_1(self);
        for i in G::wire(self).cs().cvar_mirror() {
            self.core.configstrings[i].clear();
        }
        for (i, v) in self.mirror_writes() {
            self.core.configstrings[i] = v;
        }
        G::dvars_mut(self)
            .take_modified_flags(flag::ANY_SERVERINFO | flag::SYSTEMINFO | flag::MIRRORED);
    }

    /// `SV_Frame`'s head (CoD2 0x8096d16..0x8096da3, CoD4 0x8176f5d..0x8176fd4): configstrings 0
    /// and 1 and the mirror again, each when a write changed a dvar of its flag (4 or a script's
    /// 0x400, 8, 0x100) since the last frame, and only where it changed.
    pub(crate) fn refresh_info_configstrings(&mut self) {
        if G::dvars_mut(self).take_modified_flags(flag::ANY_SERVERINFO) {
            self.set_configstring(0, G::serverinfo(self).to_string());
        }
        if G::dvars_mut(self).take_modified_flags(flag::SYSTEMINFO) {
            self.set_configstring(1, G::configstring_1(self));
        }
        if G::dvars_mut(self).take_modified_flags(flag::MIRRORED) {
            for (i, v) in self.mirror_writes() {
                self.set_configstring(i, v);
            }
        }
    }

    /// [`ConnGame::mirror_writes`], none when the block is full.
    fn mirror_writes(&self) -> Vec<(usize, String)> {
        G::mirror_writes(self).unwrap_or_else(|e| {
            log::warn!("{e}");
            Vec::new()
        })
    }
}
