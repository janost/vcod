//! Configstrings 0 and 1, the dvar mirror and the heartbeat of CoD2's and
//! CoD4's servers, one routine each in both engines (cod2-protocol.md 15.4.1,
//! cod4-handshake.md 2.1), over [`ConnGame`].

use vcod_common::net::protocol::WireGame;

use super::conn::ConnGame;
use super::{Engine, StatusQuery, answer_status};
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
        self.game
            .dvars_mut()
            .take_modified_flags(flag::ANY_SERVERINFO | flag::SYSTEMINFO | flag::MIRRORED);
    }

    /// `SV_Frame`'s head (CoD2 0x8096d16..0x8096da3, CoD4 0x8176f5d..0x8176fd4): configstrings 0
    /// and 1 and the mirror again, each when a write changed a dvar of its flag (4 or a script's
    /// 0x400, 8, 0x100) since the last frame, and only where it changed.
    pub(crate) fn refresh_info_configstrings(&mut self) {
        if self
            .game
            .dvars_mut()
            .take_modified_flags(flag::ANY_SERVERINFO)
        {
            self.set_configstring(0, G::serverinfo(self).to_string());
        }
        if self.game.dvars_mut().take_modified_flags(flag::SYSTEMINFO) {
            self.set_configstring(1, G::configstring_1(self));
        }
        if self.game.dvars_mut().take_modified_flags(flag::MIRRORED) {
            for (i, v) in self.mirror_writes() {
                self.set_configstring(i, v);
            }
        }
    }

    /// `SV_MasterHeartbeat` (CoD4 0x81780e4, CoD2 0x8096ed6) at `dedicated 2`, to `sv_master1..5`,
    /// the game's own master while `sv_master1` is empty (cod4-server-frame.md 5). `flatline` is
    /// `SV_Shutdown`'s, past the timer.
    pub(crate) fn heartbeat(&mut self, flatline: bool) {
        let (dedicated, now) = (self.int("dedicated"), self.core.sv_time_ms);
        let (masters, dvars) = (&mut self.core.masters, self.game.dvars());
        masters.sync_cvars(self.core.transport.master().host, |n| dvars.get(n));
        let beats = if flatline {
            masters.shutdown(dedicated, now)
        } else {
            masters.heartbeat(dedicated, now, G::HEARTBEAT_GAME, self.core.resolver)
        };
        self.core.outbox.extend(beats);
        if G::PUSHES_STATUS && !flatline {
            let argv1 = self.core.argv1.clone();
            for to in self.core.masters.status(dedicated, now) {
                answer_status(self, to, StatusQuery::Status, &argv1);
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
