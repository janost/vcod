//! Configstring changes, diffed and sent.

use super::*;
use crate::game::commands::Recipient;
use vcod_common::net::configstring::{PIECE, configstring_commands};

impl Server {
    /// `SV_SetConfigstring`'s `d <index> <text>` of one slot to one client, as `x`, `y`..., `z`
    /// chunks of 999 from 1000 bytes on. 1.1's systeminfo goes as its shorter mid-level copy: an
    /// `x` kills a 1.1 client (cod11-server-handshake.md, "Configstring 1, systeminfo").
    pub(super) fn send_configstring_update(&mut self, slot: usize, index: usize) {
        let text = match &self.game.systeminfo {
            // Not retail's bytes: retail's own `x` kills its 1.1 client (same section).
            Some((_, full, Some(mid))) if index == 1 && full == self.configstring(1) => mid,
            _ => self.configstring(index),
        };
        for cmd in configstring_commands(index, text, PIECE) {
            self.send_server_command(slot, &cmd);
        }
    }

    /// Every slot the running level changed, to each client past `CS_CONNECTED` (map-cycle doc
    /// 3.1): the game's in write order (`ConfigStrings::writes`), then the rest by slot. Call
    /// ahead of the client commands: the `d` naming an alias precedes the `s` that plays it.
    pub(super) fn broadcast_configstring_changes(&mut self) {
        let order: Vec<usize> = self
            .game
            .module
            .script
            .as_ref()
            .map(|rt| {
                rt.host
                    .configstrings
                    .writes()
                    .iter()
                    .map(|(i, _)| *i)
                    .collect()
            })
            .unwrap_or_default();
        self.broadcast_changes_in(&order);
    }

    /// [`Self::broadcast_configstring_changes`] with the game's write order
    /// given: each changed slot at its last place in `order`, the rest after.
    fn broadcast_changes_in(&mut self, order: &[usize]) {
        let mut changed: Vec<usize> = (0..self.core.configstrings.len())
            .filter(|&i| self.core.sent_configstrings.get(i) != self.core.configstrings.get(i))
            .collect();
        changed.sort_by_key(|&i| order.iter().rposition(|w| *w == i).unwrap_or(usize::MAX));
        if changed.is_empty() {
            return;
        }
        self.sync_sent_configstrings();
        for slot in 0..self.core.clients.len() {
            let has_table = self.core.clients[slot]
                .as_ref()
                .is_some_and(|c| c.state != ClientState::Connected);
            if !has_table {
                continue;
            }
            for &i in &changed {
                self.send_configstring_update(slot, i);
            }
        }
    }

    /// A frame's game writes and server commands in write order (`configstrings::next_write_seq`):
    /// first those ahead of the first command and the engine's own changes, then each later one
    /// with its own value between the commands it fell between.
    pub(super) fn send_frame_writes(
        &mut self,
        writes: Vec<(u64, usize, String)>,
        commands: Vec<(u64, Recipient, String)>,
    ) {
        let first = commands.first().map_or(u64::MAX, |c| c.0);
        let split = writes.partition_point(|w| w.0 < first);
        let (early, late) = writes.split_at(split);
        // Each late slot held at what the early writes (or the last frame)
        // left it, for the diff; its final value goes back after.
        let mut finals = Vec::new();
        for &(_, i, _) in late {
            if finals.iter().any(|(j, _)| *j == i) || i >= self.core.configstrings.len() {
                continue;
            }
            let before = early
                .iter()
                .rev()
                .find(|w| w.1 == i)
                .map(|w| w.2.clone())
                .or_else(|| self.core.sent_configstrings.get(i).cloned())
                .unwrap_or_default();
            finals.push((
                i,
                std::mem::replace(&mut self.core.configstrings[i], before),
            ));
        }
        let order: Vec<usize> = early.iter().map(|w| w.1).collect();
        self.broadcast_changes_in(&order);
        for (i, v) in finals {
            self.core.configstrings[i] = v;
        }
        let mut late = late.iter().peekable();
        for (seq, slot, cmd) in commands {
            while let Some((_, i, v)) = late.next_if(|w| w.0 < seq) {
                self.send_game_write(*i, v);
            }
            crate::tick_trace::step!("SV_GameSendServerCommand slot {slot}");
            self.send_to(slot, &cmd);
        }
        for (_, i, v) in late {
            self.send_game_write(*i, v);
        }
    }

    /// One game write's `d` to every client with a table, as
    /// `SV_SetConfigstring` sends it at the write.
    fn send_game_write(&mut self, i: usize, v: &str) {
        if i < 2 || i >= self.core.configstrings.len() {
            return;
        }
        if self.core.sent_configstrings.get(i).is_some_and(|s| s == v) {
            return;
        }
        if let Some(s) = self.core.sent_configstrings.get_mut(i) {
            v.clone_into(s);
        }
        let cmds = configstring_commands(i, v, PIECE);
        for slot in 0..self.core.clients.len() {
            if self.core.clients[slot]
                .as_ref()
                .is_some_and(|c| c.state != ClientState::Connected)
            {
                for cmd in &cmds {
                    self.send_server_command(slot, cmd);
                }
            }
        }
    }

    /// Marks the whole table as known to every client: a map change hands it
    /// over in the gamestate, a restart in its burst (map-cycle doc 4.3).
    pub(super) fn sync_sent_configstrings(&mut self) {
        self.core.sent_configstrings = self.core.configstrings.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::tests::*;

    /// `G_SoundAliasIndex` has no `level.initializing` gate.
    #[test]
    fn a_configstring_allocated_after_a_wait_reaches_the_server() {
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        install_script(
            &mut sv,
            crate::game::script::ScriptRuntime::for_test(
                "main() { e = spawn(\"script_origin\", (0, 0, 0)); wait 0.5; e playsound(\"late_alias\"); }",
            ),
        );
        let slot = vcod_common::net::protocol::CS_SOUNDS_V1 + 1;
        // sv_time starts at 0 and each tick advances it one 50 ms frame, so
        // the thread is still suspended after the first.
        sv.tick(now);
        assert_eq!(sv.configstring(slot), "");
        for _ in 0..12 {
            sv.tick(now);
        }
        assert_eq!(sv.configstring(slot), "late_alias");
    }

    /// Retail's cvar flush sets configstring 0 after every serverinfo write (map-cycle doc
    /// 4.3); `main.rs` replays the `--set` list after `Server::new` has stamped the table.
    #[test]
    fn a_set_of_a_serverinfo_cvar_reaches_configstring_0() {
        let mut sv = Server::new(cfg(), Instant::now());
        assert!(sv.configstring(0).contains("g_gametype\\dm"));
        sv.set_cvar("g_gametype", "sd");
        assert!(
            sv.configstring(0).contains("g_gametype\\sd"),
            "serverinfo: {:?}",
            sv.configstring(0)
        );
    }

    /// By the next frame, and `getinfo` too, as `SV_Frame`'s flush makes it.
    #[test]
    fn a_script_write_of_a_serverinfo_cvar_reaches_configstring_0() {
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        install_script(
            &mut sv,
            crate::game::script::ScriptRuntime::for_test(
                "main() { wait 0.1; setCvar(\"sv_privateClients\", \"12\"); setCvar(\"sv_hostname\", \"scripted\"); }",
            ),
        );
        sv.tick(now);
        assert!(sv.configstring(0).contains("\\sv_privateClients\\0"));
        for _ in 0..4 {
            sv.tick(now);
        }
        let cs0 = sv.configstring(0).to_string();
        assert_eq!(info_value_for_key(&cs0, "sv_privateClients"), Some("12"));
        assert_eq!(info_value_for_key(&cs0, "sv_hostname"), Some("scripted"));
        sv.take_outgoing();
        sv.handle_packet(addr(20), &oob("getinfo x"), now);
        let (_, _, rest) = reply(&mut sv);
        let info = vcod_common::text::latin1(&rest);
        assert_eq!(info_value_for_key(&info, "sv_maxclients"), Some("-8"));
        assert_eq!(info_value_for_key(&info, "hostname"), Some("scripted"));
    }

    /// Map-cycle doc 3.1 and 4.3: `playLocalSound` allocates its alias slot and
    /// then sends `s <idx>`.
    #[test]
    fn a_configstring_allocated_mid_level_reaches_a_connected_client() {
        let huff = Huffman::new();
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        // The clients never spawn, so they are still G_InitGentity's "noclass".
        install_script(
            &mut sv,
            crate::game::script::ScriptRuntime::for_test(
                "main() { wait 0.5; p = getentarray(\"noclass\", \"classname\"); \
             p[0] playlocalsound(\"MP_announcer_allies_win\"); }",
            ),
        );
        let mut nc = begun(&mut sv, now);
        let mut seen: Vec<String> = Vec::new();
        for _ in 0..16 {
            sv.tick(now);
            for (_, pkt) in sv.take_outgoing() {
                seen.extend(server_commands(&mut nc, &pkt, &huff));
            }
        }
        let d = seen
            .iter()
            .position(|c| c == "d 525 MP_announcer_allies_win")
            .unwrap_or_else(|| panic!("no `d 525` in {seen:?}"));
        let s = seen
            .iter()
            .position(|c| c == "s 1")
            .unwrap_or_else(|| panic!("no `s 1` in {seen:?}"));
        assert!(
            d < s,
            "the announcer's `s 1` came before its `d 525`: {seen:?}"
        );
    }

    /// Paks trimmed and `sv_serverid` kept: retail's `x` kills its 1.1 client
    /// (cod11-server-handshake.md, "Configstring 1, systeminfo").
    #[test]
    fn a_1000_to_1023_byte_systeminfo_goes_mid_level_as_one_d() {
        use vcod_common::pk3::PakInfo;
        let huff = Huffman::new();
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        install_script(
            &mut sv,
            crate::game::script::ScriptRuntime::for_test("main() {}"),
        );
        let mut nc = begun(&mut sv, now);
        // The `d` and a snapshot pass the fragment size: a frame per fragment.
        let mut drain = |sv: &mut Server| {
            let mut out = Vec::new();
            for _ in 0..4 {
                sv.tick(now);
                for (_, pkt) in sv.take_outgoing() {
                    if let Some(msg) = nc.process_in(&pkt, &huff).expect("a netchan packet") {
                        let mut r = MsgReader::new(&msg[4..], &huff);
                        while r.read_byte() == msg::SVC_SERVER_COMMAND {
                            r.read_long();
                            out.push(r.read_big_string());
                        }
                    }
                }
            }
            out
        };
        drain(&mut sv);
        let pak = |name: String, checksum: i32| PakInfo {
            path: format!("main/{name}.pk3").into(),
            game: "main".into(),
            name,
            localized: false,
            checksum,
            crcs: Vec::new(),
        };
        let mut paks: Vec<PakInfo> = (0..=6)
            .rev()
            .map(|i| pak(format!("pak{i}"), 1_000_000_000 + i))
            .collect();
        let len = |paks: &[PakInfo]| {
            let lists = configstrings::PakLists::new(true, paks);
            configstrings::systeminfo(0x10, FallHeights::default(), false, &lists, None)
                .to_string()
                .len()
        };
        while len(&paks) < 1000 {
            let n = paks.len() as i32;
            paks.push(pak(format!("pakz_filler_{n:02}"), -1_000_000_000 - n));
        }
        sv.game.paks = configstrings::PakLists::new(true, &paks);
        let sent = drain(&mut sv);
        let full = sv.configstring(1).to_string();
        assert!((1000..=1023).contains(&full.len()), "{}", full.len());
        // Unacked, each message resends the reliable commands before it.
        let mut slot1: Vec<&String> = sent
            .iter()
            .filter(|c| c.get(1..4) == Some(" 1 ") && c.starts_with(['d', 'x', 'y', 'z']))
            .collect();
        slot1.dedup();
        assert_eq!(slot1.len(), 1, "{slot1:?}");
        let mid = slot1[0].strip_prefix("d 1 ").expect("a `d`");
        assert!(mid.len() < 1000, "{}", mid.len());
        for key in ["sv_serverid", "sv_paks", "sv_pakNames"] {
            assert_eq!(
                info_value_for_key(mid, key),
                info_value_for_key(&full, key),
                "{key}"
            );
        }
    }

    /// The gamestate it pulls carries every slot allocated by then (map-cycle
    /// doc 3.1).
    #[test]
    fn the_configstring_broadcast_skips_a_client_with_no_gamestate() {
        let now = Instant::now();
        let mut sv = Server::new(cfg(), now);
        let _nc = connected(&mut sv, addr(5), now);
        sv.sync_sent_configstrings();
        assert_eq!(
            sv.core.clients[0].as_ref().unwrap().state,
            ClientState::Connected
        );

        let seq = sv.core.clients[0]
            .as_ref()
            .unwrap()
            .link
            .netchan
            .reliable_sequence;
        sv.core.configstrings[524] = "MP_announcer_allies_win".to_string();
        sv.broadcast_configstring_changes();
        assert_eq!(
            sv.core.clients[0]
                .as_ref()
                .unwrap()
                .link
                .netchan
                .reliable_sequence,
            seq,
            "a client with no gamestate was sent a `d`"
        );

        // The same slot moving again once the gamestate has gone out does
        // reach it, so the skip above is the state and not the diff.
        sv.core.clients[0].as_mut().unwrap().state = ClientState::Primed;
        sv.core.configstrings[524] = "MP_announcer_axis_win".to_string();
        sv.broadcast_configstring_changes();
        let c = sv.core.clients[0].as_ref().unwrap();
        assert_eq!(c.link.netchan.reliable_sequence, seq + 1);
        assert_eq!(
            c.link.netchan.reliable
                [c.link.netchan.reliable_sequence as usize & (MAX_RELIABLE_COMMANDS - 1)],
            "d 524 MP_announcer_axis_win"
        );
    }

    /// Else the first tick after a map change queues a `d` for each slot the
    /// settle frames touched (map-cycle doc 3 step 20).
    #[test]
    fn a_spawn_re_syncs_the_table_the_broadcast_diffs_against() {
        let Some(fs) = vcod_common::testing::game_fs_11() else {
            eprintln!("COD_DIR unset or has no main/: skipping");
            return;
        };
        let now = Instant::now();
        let mut sv = Server::new(
            ServerConfig {
                gametype: "settle".into(),
                ..cfg()
            },
            now,
        );
        // The `wait` is due in the first of the three, and a status icon is one
        // precache retail takes past the first wait.
        sv.overlay_script(
            "maps/mp/gametypes/settle",
            "main() { maps\\mp\\gametypes\\_callbacksetup::SetupCallbacks(); \
             wait 0.05; precacheStatusIcon(\"gfx/hud/settle\"); }",
        );
        sv.load_scripts(Rc::new(fs)).expect("load the scripts");
        sv.spawn_server("mp_brecourt", &mut Redirect::log())
            .expect("the map load failed");
        // What the next tick reads back out of the script, which is what it
        // diffs the sent copy against.
        let rt = sv
            .game
            .module
            .script
            .as_ref()
            .expect("the spawn left no script");
        let mut live = rt.configstrings().to_vec();
        rt.cvars().write_mirror(&mut live).expect("the mirror fits");
        assert!(
            live.iter().any(|s| s == "gfx/hud/settle"),
            "the settle frames allocated nothing, so this proves nothing"
        );
        let stale = |table: &[String]| -> Vec<usize> {
            (0..live.len())
                .filter(|&i| table.get(i) != live.get(i))
                .collect()
        };
        assert!(
            stale(&sv.core.sent_configstrings).is_empty(),
            "the spawn left slots {:?} for the diff to send",
            stale(&sv.core.sent_configstrings)
        );
        assert!(
            stale(&sv.core.configstrings).is_empty(),
            "the server's own copy is a frame behind the script at slots {:?}",
            stale(&sv.core.configstrings)
        );
    }
}
