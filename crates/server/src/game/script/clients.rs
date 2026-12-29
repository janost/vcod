//! The per-slot mirrors the engine writes and reads, the session and
//! roster reads, client events and the carry.

use super::*;
use crate::game::commands::Recipient;

/// The attachments a `clientState_t` has room for, on every game.
const WIRE_ATTACHMENTS: usize = 6;

impl ScriptRuntime {
    /// One client's health as the script left it, read every frame the way
    /// `HostClient::weapons` is.
    pub fn client_vitals(&self, slot: usize) -> crate::game::host::Vitals {
        self.host
            .clients
            .get(slot)
            .map(|c| &c.vitals)
            .copied()
            .unwrap_or_default()
    }

    /// [`crate::spectate::ClientSim::land_gunner_goals`] on the host's
    /// copies of the slot's body, which script traces and tags read.
    pub fn land_gunner_goals(&mut self, slot: usize, legs: &crate::spectate::TurretLegs) {
        let Some(c) = self.host.clients.get_mut(slot) else {
            return;
        };
        for b in [&mut c.body, &mut c.dobj].into_iter().flatten() {
            b.pose.turret_leaves.clone_from(&legs.0);
            b.pose.turret_left.clone_from(&legs.1);
        }
    }

    /// The controls the slot's last skeleton build eased to
    /// (`GameHost::dobj_posed`).
    pub fn dobj_record(&self, slot: usize) -> Option<vcod_common::playerpose::Controllers> {
        self.host.dobj_posed.get(slot)?.record()
    }

    /// A client's ammo arrays as the tick's moves left them, for the item
    /// pass and `dropItem`. Ops still queued for that client's sim are
    /// re-applied on top, since the sim has not seen them yet.
    pub fn set_client_ammo(
        &mut self,
        slot: usize,
        ammo: [i16; vcod_common::pmove::weapon::NUM_AMMO],
        clip: [i16; vcod_common::pmove::weapon::NUM_AMMO],
    ) {
        let host = &mut self.host;
        let Some(a) = host.clients.get_mut(slot).map(|c| &mut c.ammo) else {
            return;
        };
        *a = crate::game::host::AmmoArrays { ammo, clip };
        for (_, op) in host.client_weapon_ops.iter().filter(|(s, _)| *s == slot) {
            a.apply(*op);
        }
    }

    /// `Cmd_MenuResponse_f` (0x486d8): notifies the client with the menu's name, not the index he
    /// sent, and the answer. The event name folds; the answer is a string value and does not.
    pub fn menu_response(&mut self, slot: usize, menu: &MenuRef, response: &str) {
        let Some(id) = self.client_entity(slot) else {
            return;
        };
        let menu = match menu {
            MenuRef::Index(i) => crate::configstrings::script_menu_name(
                &self.host.configstrings,
                self.host.allocators.layout(),
                *i,
            )
            .to_string(),
            MenuRef::Name(name) => name.clone(),
        };
        if !self.charge_client_strings(slot, &[&menu, response]) {
            return;
        }
        let (event, menu, response) = self.vm.with_cx(|cx| {
            (
                cx.intern_folded(MENURESPONSE_NOTIFY),
                cx.intern_exact(&menu),
                cx.intern_exact(response),
            )
        });
        self.vm
            .notify(id, event, &[Value::String(menu), Value::String(response)]);
    }

    /// Whether `slot` may add `texts` to the interner: what is not interned
    /// yet counts against [`CLIENT_STRING_BUDGET`]. A refusal is logged once
    /// an address a level.
    pub(crate) fn charge_client_strings(&mut self, slot: usize, texts: &[&str]) -> bool {
        let interner = self.vm.interner();
        let new: usize = texts
            .iter()
            .filter(|t| interner.get_exact(t).is_none())
            .map(|t| t.len().max(1))
            .sum();
        if new == 0 {
            return true;
        }
        let addr = self.host.clients.get(slot).and_then(|c| c.addr);
        let (used, warned) = self.client_strings.entry(addr.ok_or(slot)).or_default();
        if *used + new > CLIENT_STRING_BUDGET {
            if !*warned {
                *warned = true;
                log::warn!(
                    "client {slot}: past {CLIENT_STRING_BUDGET} bytes of new script strings this level; its menu answers and votes with new text are dropped"
                );
            }
            return false;
        }
        *used += new;
        true
    }

    /// For an engine notify raised outside a builtin (CoD2's binocular and vote notifies). Its
    /// waiters run in the next thread pass.
    pub fn notify_client(&mut self, slot: usize, event: &str, args: &[&str]) {
        let Some(id) = self.client_entity(slot) else {
            return;
        };
        let (event, args) = self.vm.with_cx(|cx| {
            let args: Vec<Value> = args
                .iter()
                .map(|a| Value::String(cx.intern_exact(a)))
                .collect();
            (cx.intern_folded(event), args)
        });
        self.vm.notify(id, event, &args);
    }

    /// [`Self::notify_client`] with one value argument (CoD4's
    /// `confirm_location` vector).
    pub fn notify_client_value(&mut self, slot: usize, event: &str, arg: Option<Value>) {
        let Some(id) = self.client_entity(slot) else {
            return;
        };
        let event = self.vm.with_cx(|cx| cx.intern_folded(event));
        let args: Vec<Value> = arg.into_iter().collect();
        self.vm.notify(id, event, &args);
    }

    /// `cl->ping` as `SV_CalcPings` left it, which the scoreboard sends.
    pub fn set_ping(&mut self, slot: usize, ping: i32) {
        if let Some(r) = self.host.clients[slot].roster.as_mut() {
            r.ping = ping;
        }
    }

    /// `GameHost::scoreboard` over the roster last mirrored in.
    pub fn scoreboard(&mut self) -> String {
        let host = &mut self.host;
        self.vm.with_cx(|cx| host.scoreboard(cx))
    }

    /// `G_Say` for a client's own `say`, `say_team` or `tell`; the lines it
    /// queued, in order.
    pub fn say(
        &mut self,
        slot: usize,
        target: Option<usize>,
        mode: crate::game::say::SayMode,
        text: &str,
    ) -> Vec<(Recipient, String)> {
        let from = self.host.client_commands.len();
        let host = &mut self.host;
        self.vm.with_cx(|cx| host.say(cx, slot, target, mode, text));
        self.host.client_commands.split_off(from)
    }

    /// 1.5's `matchtimeout` (`timein` false) or `matchtimein` from `slot`:
    /// the server commands it sends, `None` addressing everyone
    /// ([`GameHost::match_timeout`]).
    pub fn match_timeout(
        &mut self,
        slot: usize,
        timein: bool,
        now_ms: i32,
    ) -> Vec<(Option<usize>, String)> {
        let host = &mut self.host;
        self.vm.with_cx(|cx| {
            if timein {
                host.match_timein(cx, slot, now_ms)
            } else {
                host.match_timeout(cx, slot, now_ms)
            }
        })
    }

    /// `Cmd_CallVote_f` (`callvote`) or `Cmd_Vote_f` (`vote`) for `slot`;
    /// `argv` is the whole command.
    pub fn vote_command(
        &mut self,
        slot: usize,
        argv: &[String],
        svs_ms: i32,
    ) -> crate::game::vote::Sends {
        if let Some(sends) = self.cod2_script_vote(slot, argv) {
            return sends;
        }
        let host = &mut self.host;
        self.vm.with_cx(|cx| {
            if argv[0].eq_ignore_ascii_case("vote") {
                host.cast_vote(cx, slot, argv.get(1).map_or("", String::as_str))
            } else {
                host.call_vote(cx, slot, argv, svs_ms)
            }
        })
    }

    /// CoD2's votes under `g_oldVoting` 0, handed to the script: `Cmd_CallVote_f` (cod2_lnxded
    /// 0x80ffbb2), refused on a `;` (vcod also on a control byte), and `Cmd_Vote_f` (0x8100960),
    /// whose yes test is Q3's. `None` where the engine's vote runs.
    fn cod2_script_vote(
        &mut self,
        slot: usize,
        argv: &[String],
    ) -> Option<crate::game::vote::Sends> {
        use crate::game::builtins::cvar::atoi;
        let flag = |v: &str| v.is_empty() || atoi(v) != 0;
        if !self.host.profile.votes.script_votes || flag(self.host.cvars.get("g_oldVoting")) {
            return None;
        }
        let arg = |i: usize| argv.get(i).map_or("", String::as_str);
        if argv[0].eq_ignore_ascii_case("vote") {
            let yes = crate::game::vote::is_yes(arg(1));
            self.notify_client(slot, "vote", &[if yes { "yes" } else { "no" }]);
            return Some(Vec::new());
        }
        if !flag(self.host.cvars.get("g_allowVote")) {
            return Some(vec![(Some(slot), "e \"GAME_VOTINGNOTENABLED\"".into())]);
        }
        // CoD4's two-client floor comes ahead of the script's call too
        // (0x80adc1d).
        if self
            .host
            .clients
            .iter()
            .filter_map(|c| c.roster.as_ref())
            .count()
            < self.host.profile.votes.min_connected
        {
            return Some(vec![(
                Some(slot),
                "e \"GAME_VOTINGNOTENOUGHPLAYERS\"".into(),
            )]);
        }
        let (a, b, c) = (arg(1), arg(2), arg(3));
        if [a, b, c].iter().any(|s| s.contains(';'))
            || crate::game::vote::holds_control_byte(&[a, b, c])
        {
            return Some(vec![(Some(slot), "e \"GAME_INVALIDVOTESTRING\"".into())]);
        }
        if self.charge_client_strings(slot, &[a, b, c]) {
            self.notify_client(slot, "call_vote", &[a, b, c]);
        }
        Some(Vec::new())
    }

    /// `CheckVote`: the lines for everyone and whether configstring 15
    /// changed.
    pub fn check_vote(&mut self, svs_ms: i32) -> (Vec<String>, bool) {
        let host = &mut self.host;
        self.vm.with_cx(|cx| host.check_vote(cx, svs_ms))
    }

    /// What UO's `G_DObjUpdate`s saw `slot` wear since the last call, in
    /// order (`GameHost::dobj_updates`).
    pub fn take_dobj_updates_of(&mut self, slot: usize) -> Vec<crate::game::hitrig::Assembly> {
        let (mine, rest) = std::mem::take(&mut self.host.dobj_updates)
            .into_iter()
            .partition(|(s, _)| *s == slot);
        self.host.dobj_updates = rest;
        mine.into_iter().map(|(_, a)| a).collect::<Vec<_>>()
    }

    /// Whether [`Self::take_ops_of`] would hand anything back for `slot`.
    pub fn has_ops_of(&self, slot: usize) -> bool {
        self.host.client_weapon_ops.iter().any(|(s, _)| *s == slot)
            || !self.spawn_pending(slot) && self.host.client_sim_ops.iter().any(|(s, _)| *s == slot)
    }

    fn spawn_pending(&self, slot: usize) -> bool {
        self.host.client_spawns.iter().any(|s| s.slot == slot)
    }

    /// `slot`'s share of the weapon and sim ops, for what the move pass
    /// lands before the client's next cmd; every other client's stay queued,
    /// and his sim ops behind a spawn that lands in the frame.
    pub fn take_ops_of(
        &mut self,
        slot: usize,
    ) -> (
        Vec<crate::game::host::WeaponOp>,
        Vec<crate::game::host::SimOp>,
    ) {
        fn split<T>(all: &mut Vec<(usize, T)>, slot: usize) -> Vec<T> {
            let (mine, rest) = std::mem::take(all)
                .into_iter()
                .partition::<Vec<_>, _>(|(s, _)| *s == slot);
            *all = rest;
            mine.into_iter().map(|(_, op)| op).collect()
        }
        let sim_ops = if self.spawn_pending(slot) {
            Vec::new()
        } else {
            split(&mut self.host.client_sim_ops, slot)
        };
        (split(&mut self.host.client_weapon_ops, slot), sim_ops)
    }

    /// Reads a field off an entity through the same routing script uses,
    /// rendered as text by `render`.
    pub fn field_str(&mut self, ent: EntId, name: &str) -> String {
        use vcod_gsc::Host;
        let host = &mut self.host;
        self.vm.with_cx(|cx| {
            let atom = cx.intern_folded(name);
            let v = host.get_field(cx, ent, atom);
            render(cx, v)
        })
    }

    /// One field off a client's entity, rendered the way `field_str` renders
    /// one. `None` when the slot holds no client entity.
    pub fn client_field(&mut self, slot: usize, name: &str) -> Option<String> {
        let ent = self.client_entity(slot)?;
        Some(self.field_str(ent, name))
    }

    /// One key out of a client's `.pers`, rendered the same way. Array keys
    /// are exact-cased, unlike the field name (`docs/research/
    /// cod11-gsc-language.md`), so the key is interned as written.
    pub fn client_pers(&mut self, slot: usize, key: &str) -> Option<String> {
        use vcod_gsc::Host;
        let ent = self.client_entity(slot)?;
        let host = &mut self.host;
        self.vm.with_cx(|cx| {
            let atom = cx.intern_folded("pers");
            let Value::Array(a) = host.get_field(cx, ent, atom) else {
                return None;
            };
            let k = vcod_gsc::ArrayKey::Str(cx.intern_exact(key));
            Some(render(cx, cx.get_index(a, k)))
        })
    }

    /// Queues one client lifecycle event for the next `run_frame`. The
    /// netcode's only way into script: a callback that ran inline from
    /// `SV_ClientCommand` would reenter the VM mid-frame.
    pub fn push_client_event(&mut self, ev: ClientEvent) {
        if let ClientEvent::Connect { slot, name } = &ev {
            self.host.set_client_name(*slot, name);
        }
        self.host.client_events.push(ev);
    }

    /// The sim's origin onto the script entity: `positionWouldTelefrag` reads where the client
    /// stands, not where it last spawned.
    pub fn set_client_origin(&mut self, slot: usize, origin: [f32; 3]) {
        self.host.vehicles.lifted.remove(&slot);
        self.host.vehicles.stale_seated.remove(&slot);
        let Some(ent) = self.client_entity(slot) else {
            return;
        };
        self.set_vec_field(ent, "origin", origin);
    }

    /// Writes entity `id`'s vector field `name` through the script field
    /// write, no link.
    fn set_vec_field(&mut self, id: EntId, name: &str, v: [f32; 3]) {
        use vcod_gsc::Host;
        let host = &mut self.host;
        self.vm.with_cx(|cx| {
            let field = cx.intern_folded(name);
            let _ = host.set_field(cx, id, field, Value::Vector(v));
        });
    }

    /// Writes a client's `angles` field (`r.currentAngles`), no link.
    pub fn set_client_angles(&mut self, slot: usize, angles: [f32; 3]) {
        let Some(ent) = self.client_entity(slot) else {
            return;
        };
        self.set_vec_field(ent, "angles", angles);
    }

    /// Writes an entity's `origin` and `angles` as script would. Test-facing
    /// (`Server::test_place_entity`).
    pub fn place_entity(&mut self, num: u32, origin: [f32; 3], angles: [f32; 3]) {
        let Some(id) = self.host.ents.handle(num) else {
            return;
        };
        self.set_vec_field(id, "origin", origin);
        self.set_vec_field(id, "angles", angles);
    }

    /// Raises entity `num`'s `origin` by `dz` through the field write, and
    /// returns where it then stands.
    pub fn raise_entity(&mut self, num: u32, dz: f32) -> Option<[f32; 3]> {
        use vcod_gsc::Host;
        let id = self.host.ents.handle(num)?;
        let host = &mut self.host;
        self.vm.with_cx(|cx| {
            let field = cx.intern_folded("origin");
            let Value::Vector(mut o) = host.get_field(cx, id, field) else {
                return None;
            };
            o[2] += dz;
            if dz != 0.0 {
                let _ = host.set_field(cx, id, field, Value::Vector(o));
            }
            Some(o)
        })
    }

    /// Writes a player's `angles` the way `ClientThink_real` does after every
    /// cmd it runs: pitch and roll 0, yaw the view's
    /// (docs/research/cod11-gsc-object-model.md 23.6).
    pub fn set_client_yaw(&mut self, slot: usize, yaw: f32) {
        let Some(ent) = self.client_entity(slot) else {
            return;
        };
        self.set_vec_field(ent, "angles", [0.0, yaw, 0.0]);
    }

    /// The body model as `clientState.modelindex` (clientstate-wire-format.md), 0 without one.
    pub fn client_model_index(&mut self, slot: usize) -> i32 {
        let Some(name) = self.client_field(slot, "model") else {
            return 0;
        };
        // Before any `setModel` retail sends 0; "" must not match the first unused model slot.
        if name.is_empty() {
            return 0;
        }
        let (first, last) = self
            .host
            .allocators
            .layout()
            .bounds(crate::configstrings::CsRange::Model);
        self.host.configstrings[first..=last]
            .iter()
            .position(|cs| *cs == name)
            .map_or(0, |i| (i + 1) as i32)
    }

    /// `clientState.team` off `.sessionteam` (clientstate-wire-format.md). Unset reads
    /// `TEAM_SPECTATOR`, as retail's connect leaves it.
    pub fn client_team(&mut self, slot: usize) -> i32 {
        match self.client_field(slot, "sessionteam").as_deref() {
            Some("none") => TEAM_NONE,
            Some("axis") => TEAM_AXIS,
            Some("allies") => TEAM_ALLIES,
            _ => TEAM_SPECTATOR,
        }
    }

    /// What the follow pass reads off a client's script fields, `None` for a
    /// slot with no client entity. A `sessionstate` outside the four legal
    /// strings reads as playing, the arm `ClientEndFrame` falls through to.
    pub fn client_session(&mut self, slot: usize) -> Option<crate::follow::Session> {
        use crate::follow::{Session, SessionState};
        let state = match self.client_field(slot, "sessionstate")?.as_str() {
            "spectator" => SessionState::Spectator,
            "dead" => SessionState::Dead,
            "intermission" => SessionState::Intermission,
            _ => SessionState::Playing,
        };
        let spectator_client = self
            .client_field(slot, "spectatorclient")
            .and_then(|v| v.parse().ok())
            .unwrap_or(-1);
        let archive_ms = self.client_archive_ms(slot);
        let no_spectate = self
            .host
            .clients
            .get(slot)
            .map(|c| c.no_spectate)
            .unwrap_or(0);
        Some(Session {
            state,
            spectator_client,
            archive_ms,
            no_spectate,
        })
    }

    /// The character `slot`'s entity carries: its model and attachments,
    /// what a CoD2 or CoD4 hit rig is built from.
    pub fn client_character(&mut self, slot: usize) -> Option<vcod_cod2::player::Character> {
        let strip = |s: &str| s.strip_prefix("xmodel/").unwrap_or(s).to_string();
        let body = strip(&self.client_field(slot, "model")?);
        if body.is_empty() {
            return None;
        }
        let id = self.client_entity(slot)?;
        let (attachments, ignore_collision) = self.with_host(|h, cx| {
            h.ents.get(id).map_or_else(
                || (Vec::new(), 0),
                |e| {
                    let list = e
                        .attachments
                        .iter()
                        .map(|(m, t)| {
                            let tag = cx.resolve(*t).to_string();
                            (strip(cx.resolve(*m)), (!tag.is_empty()).then_some(tag))
                        })
                        .collect();
                    (list, e.attach_ignore_collision)
                },
            )
        });
        Some(vcod_cod2::player::Character {
            body,
            attachments,
            ignore_collision,
        })
    }

    /// A client's `archivetime` in the milliseconds the engine reads, 0 for
    /// a slot with no client entity.
    pub fn client_archive_ms(&mut self, slot: usize) -> i32 {
        let i = crate::game::fields::client_index("archivetime");
        self.client_entity(slot)
            .and_then(|ent| self.host.ents.get(ent))
            .and_then(|e| e.client.as_ref())
            .map_or(0, |c| crate::game::host::archive_time_ms(c[i]))
    }

    /// The engine's own write to `archivetime`: the archive's trim and
    /// `SpectatorClientEndFrame`'s retry store milliseconds straight into the
    /// field (`crate::archive`).
    pub fn set_client_archive_ms(&mut self, slot: usize, ms: i32) {
        let Some(ent) = self.client_entity(slot) else {
            return;
        };
        let i = crate::game::fields::client_index("archivetime");
        if let Some(c) = self.host.ents.get_mut(ent).and_then(|e| e.client.as_mut()) {
            c[i] = Value::Int(ms);
        }
    }

    /// `ClientEndFrame`'s own `ClientSpawn` (0x40f82). Unlike the `spawn` builtin it leaves the
    /// health, which the dead end of a killcam reads 0 on.
    pub fn engine_client_spawn(&mut self, slot: usize, origin: [f32; 3], yaw_deg: f32) {
        if let Some(c) = self.host.clients.get_mut(slot) {
            c.weapons = crate::weapons::PlayerWeapons::default();
        }
        if let Some(c) = self.host.clients.get_mut(slot) {
            c.ammo = crate::game::host::AmmoArrays::default();
        }
        if let Some(c) = self.host.clients.get_mut(slot) {
            c.life = Default::default();
        }
        self.set_client_origin(slot, origin);
        let Some(ent) = self.client_entity(slot) else {
            return;
        };
        self.set_vec_field(ent, "angles", [0.0, yaw_deg, 0.0]);
    }

    /// The spectators `ClientDisconnect` (CoD2 1.3 0x80f94ce, CoD4 1.7 0x80a7eda) stops when
    /// `target` leaves.
    pub fn followers_of(&mut self, target: usize) -> Vec<usize> {
        use crate::follow::SessionState;
        let spectates = |c: crate::follow::Session| c.state == SessionState::Spectator;
        (0..self.host.clients.len())
            .filter(|&s| {
                self.host.following(s) == Some(target)
                    && self.client_session(s).is_some_and(spectates)
            })
            .collect()
    }

    /// The engine's own write to `spectatorclient`: `SpectatorClientEndFrame`
    /// and `StopFollowing` put -1 there without going through script.
    pub fn set_client_spectator_client(&mut self, slot: usize, v: i32) {
        let Some(ent) = self.client_entity(slot) else {
            return;
        };
        let i = crate::game::fields::client_index("spectatorclient");
        if let Some(c) = self.host.ents.get_mut(ent).and_then(|e| e.client.as_mut()) {
            c[i] = Value::Int(v);
        }
    }

    /// Up to six `(attachModelIndex, attachTagIndex)` pairs for the roster. The tag takes its
    /// configstring here, not at `attach`, and only for a playing or dead client (1.1 0x413f6, UO
    /// 0x52c81; object model doc, "attach and detach").
    pub fn client_attachments(&mut self, slot: usize) -> Vec<(i32, i32)> {
        let Some(ent) = self.client_entity(slot) else {
            return Vec::new();
        };
        let Some(e) = self.host.ents.get(ent) else {
            return Vec::new();
        };
        let pairs: Vec<(String, String)> = {
            self.vm.with_cx(|cx| {
                e.attachments
                    .iter()
                    .map(|(m, t)| (cx.resolve(*m).to_string(), cx.resolve(*t).to_string()))
                    .collect()
            })
        };
        // CoD2 (0x80f7516) and 1.7 (0x80a68b8) index every connected client's tags, ahead of the
        // session checks (cod2-player-anims.md 1, cod4-player-anims.md 5).
        let own_body = matches!(
            self.host.profile.game,
            vcod_common::game::Game::Cod4 | vcod_common::game::Game::Cod2
        ) || self.client_session(slot).is_some_and(|s| {
            matches!(
                s.state,
                crate::follow::SessionState::Playing | crate::follow::SessionState::Dead
            )
        });
        let layout = self.host.allocators.layout();
        let mut out = Vec::with_capacity(pairs.len());
        for (m, t) in pairs.iter().take(WIRE_ATTACHMENTS) {
            let tag = if t.is_empty() {
                None
            } else if own_body {
                self.host
                    .allocators
                    .index(
                        &mut self.host.configstrings,
                        crate::configstrings::CsRange::Tag,
                        t,
                    )
                    .ok()
            } else {
                self.host.allocators.find_folded(
                    &self.host.configstrings,
                    crate::configstrings::CsRange::Tag,
                    t,
                )
            };
            let model = if m.is_empty() {
                None
            } else {
                self.host.allocators.find_folded(
                    &self.host.configstrings,
                    crate::configstrings::CsRange::Model,
                    m,
                )
            };
            let rel =
                |slot: Option<usize>, range| slot.map_or(0, |s| (s - layout.base(range)) as i32);
            out.push((
                rel(model, crate::configstrings::CsRange::Model),
                rel(tag, crate::configstrings::CsRange::Tag),
            ));
        }
        out
    }

    /// The models a client wears, by name: what the locational trace poses.
    pub fn client_assembly(&mut self, slot: usize) -> Option<crate::game::hitrig::Assembly> {
        let ent = self.client_entity(slot)?;
        let host = &mut self.host;
        self.vm.with_cx(|cx| wear(host, cx, ent))
    }

    /// A client entity's `.origin` as the scripts read it.
    pub fn client_origin(&mut self, slot: usize) -> [f32; 3] {
        let Some(ent) = self.client_entity(slot) else {
            return [0.0; 3];
        };
        let host = &mut self.host;
        self.vm
            .with_cx(|cx| host.vec_field(cx, ent, "origin").to_array())
    }

    /// The client's entity, once `Connect` has been drained. The object
    /// table is the single owner of that fact: an entity at the slot's own
    /// number with a `client` store is one `spawn_client` made.
    pub fn client_entity(&self, slot: usize) -> Option<EntId> {
        let id = self.host.ents.handle(u32::try_from(slot).ok()?)?;
        self.host
            .ents
            .get(id)
            .filter(|e| e.client.is_some())
            .map(|_| id)
    }

    /// `SV_DropClient`'s `ClientDisconnect`, run inside the drop. The queued events go first, so a
    /// slot's `Connect` never lands after its own drop; the threads its notifies woke wait for the
    /// next frame.
    pub fn client_disconnect(&mut self, slot: usize) {
        for ev in std::mem::take(&mut self.host.client_events) {
            self.dispatch_client_event(ev);
        }
        self.dispatch_client_event(ClientEvent::Disconnect(slot));
    }

    /// `SV_SpawnServer`'s client pass (map-cycle doc 3, step 22): the new level's `ClientConnect`
    /// for a client already on the netchan. Run, not queued: retail runs it inside the spawn, after
    /// the settle frames.
    pub fn reconnect_client(&mut self, slot: usize, name: String) {
        self.dispatch_client_event(ClientEvent::Connect { slot, name });
    }

    /// The animtrees the level's scripts name in `#using_animtree`.
    pub fn animtrees(&self) -> &[String] {
        self.scripts.as_ref().map_or(&[], |c| c.animtrees())
    }

    #[cfg(test)]
    pub(crate) fn compiled(&self) -> Option<&Rc<CompiledScripts>> {
        self.scripts.as_ref()
    }

    /// Drops the compiled closure a restart would reuse.
    pub(crate) fn forget_compiled(&mut self) {
        self.scripts = None;
    }

    /// `game[]` lifted for the next level, and every client's `pers[]` with
    /// it (docs/research/cod11-map-cycle.md section 1). Both leave this
    /// runtime intact; the caller drops it right after.
    pub fn take_carry(&self) -> Carry {
        let pers = (0..crate::server::MAX_CLIENTS)
            .map(|slot| {
                self.client_pers_array(slot)
                    .map(|id| self.vm.take_array(id))
            })
            .collect();
        Carry {
            game: Some(self.vm.take_game()),
            pers,
            items: Some(self.host.items.clone()),
            area: Some(self.host.area.clone()),
            map: self.map.clone(),
            scripts: self.scripts.clone(),
            gametype: self.scripts.as_ref().map(|s| s.gametype.clone()),
            seed: None,
            rand: None,
            spawn_pins: None,
            models: Some(crate::game::host::ModelCaches {
                collision: self.host.xmodel_collision.clone(),
                bounds: self.host.xmodel_bounds.clone(),
                rigs: self.host.vehicles.rigs.clone(),
                reads: self.host.xmodel_reads.clone(),
                untouched: self.host.xmodel_untouched.clone(),
                reload: None,
            }),
            weapon_files: match &self.host.ext {
                crate::game::host::HostExt::Cod2(c) => Some(c.weapon_files.clone()),
                _ => None,
            },
            cod4_weapons: None,
        }
    }

    /// A client's `.pers` array id, `None` for a slot with no client entity
    /// or one whose field is not an array.
    fn client_pers_array(&self, slot: usize) -> Option<vcod_gsc::ArrayId> {
        let id = self.client_entity(slot)?;
        let e = self.host.ents.get(id)?;
        match e
            .client
            .as_ref()?
            .get(crate::game::fields::client_index("pers"))?
        {
            Value::Array(a) => Some(*a),
            _ => None,
        }
    }

    /// One queued client event. A callback the closure does not define is
    /// logged and skipped: a gametype without one is still a serving map,
    /// the same reading `load`'s missing-builtin pre-scan takes.
    pub(super) fn dispatch_client_event(&mut self, ev: ClientEvent) {
        match ev {
            ClientEvent::Connect { slot, name } => {
                let host = &mut self.host;
                let Some(id) = self.vm.with_cx(|cx| host.connect_client(cx, slot, &name)) else {
                    return;
                };
                self.start_callback("CodeCallback_PlayerConnect", id);
                // `ClientConnect` closes with `CalculateRanks` (1.1d 0x42677).
                self.host.ranks_dirty = true;
            }
            ClientEvent::Begin(slot) => {
                let Some(id) = self.client_entity(slot) else {
                    log::warn!("client {slot}: begin with no entity, connect never ran");
                    return;
                };
                // `ClientBegin` (1.1d 0x42f88): the notify's waiters run in the next frame's thread
                // pass (cod11-server-handshake.md, "When the game hears a drop").
                self.host.ranks_dirty = true;
                let event = self.vm.with_cx(|cx| cx.intern_folded(BEGIN_NOTIFY));
                self.vm.notify(id, event, &[]);
            }
            ClientEvent::Disconnect(slot) => {
                // `menuresponse` ("-1", "disconnect") (1.1d 0x42ad9, 1.5b 0x4cf5f, UO 0x55433). Its
                // waiters run on the next frame; the player's own die below.
                if let Some(id) = self.client_entity(slot) {
                    let (event, menu, response) = self.vm.with_cx(|cx| {
                        (
                            cx.intern_folded(MENURESPONSE_NOTIFY),
                            cx.intern_exact("-1"),
                            cx.intern_exact("disconnect"),
                        )
                    });
                    self.vm
                        .notify(id, event, &[Value::String(menu), Value::String(response)]);
                }
                self.host.complaints_about_gone(slot);
                // `ClientDisconnect` lets go of a vehicle seat first (0x45433).
                self.with_host(|host, cx| {
                    crate::game::vehicle::seat::unlink_player(
                        host,
                        cx,
                        slot,
                        false,
                        [0.0; 3],
                        ([0.0; 3], [0.0; 3]),
                    )
                });
                self.host.vehicles.drop_seat_ops(slot);
                self.host.vehicles.riders.remove(&slot);
                self.host.vehicles.overheated_gunners.retain(|&g| g != slot);
                // A carry a level boundary lifted dies with the client: the slot's next occupant
                // must not connect into its `pers[]`.
                if let Some(c) = self.host.pers_carry.get_mut(slot) {
                    *c = None;
                }
                // Before the callback, as retail (cod11-hud-protocol.md, "A client's elements die
                // with it"): the slot's next client has the owner's number.
                let elems = self.host.ents.free_client_hud_elems(slot);
                if self.host.profile.hud_free_notifies_death {
                    let death = self.vm.with_cx(|cx| cx.intern_folded("death"));
                    for id in elems {
                        self.vm.notify(Target::Entity(id), death, &[]);
                    }
                }
                // The callback runs first: it reads `self`, and freeing the
                // slot ahead of it would hand it a dead entity.
                if let Some(id) = self.client_entity(slot) {
                    self.start_callback("CodeCallback_PlayerDisconnect", id);
                    // A dead player's `waitRespawnButton` polled a freed entity otherwise.
                    self.vm.kill_threads_of(Target::Entity(id));
                }
                // `G_FreeEntity` on the player (turrets doc 8): a gun it
                // manned is unowned, its loop left to the unmanned think.
                for rec in self.host.turrets.values_mut() {
                    if rec.owner == Some(slot) {
                        rec.owner = None;
                        rec.busy = 0;
                    }
                }
                // `G_FreeEntity`'s unlink, owner and ground sweeps
                // (`ClientDisconnect` 0x42bfc).
                self.host.area.unlink(slot as u32);
                self.host.missiles.free_owner_refs(slot);
                for b in &mut self.host.barrages {
                    if b.owner == Some(slot) {
                        b.owner = None;
                    }
                }
                self.host.free_ground_refs(slot as u32);
                self.host.ents.free_client(slot);
                // `CalculateRanks` closes it on all three (1.1d 0x42c1f).
                self.host.ranks_dirty = true;
            }
        }
    }

    /// One `_callbacksetup` entry point on a client's entity.
    fn start_callback(&mut self, name: &str, id: EntId) {
        if let Err(e) = self.start(CALLBACK_SETUP, name, Some(Target::Entity(id))) {
            log::error!("gsc: {e:#}");
        }
    }
}
