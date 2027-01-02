//! A CoD2 level as the wire carries it (`vcod_cod2::net::fields`): each
//! client's playerstate with its HUD elements, the player entities
//! `BG_PlayerStateToEntityState` builds, and the object table's entities,
//! every one built in CoD2's own numbers ([`COD2_ENTITY_NUMBERS`],
//! cod2-protocol.md 14.1). Until the engine takes `EntityState2` they sit
//! in vcod's `EntityState` over 118's table
//! ([`vcod_cod2::net::Cod2Wire::as_cod1_shim`], identity maps), which
//! [`to_cod2_entity`] copies out.

use std::collections::BTreeMap;

use vcod_cod2::net::PROTOCOL_118;
use vcod_cod2::net::delta::{ClientState2, EntityState2, HudElem2, MAX_HUDELEMS, PlayerState2};
use vcod_cod2::net::events as c2ev;
use vcod_cod2::net::fields::HUDELEM_FIELDS;
use vcod_cod2::net::usercmd::CmdSource;
use vcod_cod2::pmove::{Stance, pm_type};
use vcod_cod2::{cs, es, ps};
use vcod_common::net::cod1::flags as v1;
use vcod_common::net::msg::{EntityState, EsField};
use vcod_gsc::{EntId, Value};

use super::cod2::Cod2Level;
use super::entity::HudState;
use super::fields::{Route, route_hud_cod2};
use super::host::GameHost;
use super::temp_entity::withheld;

/// What `game::wire` builds a CoD2 entity in (cod2-protocol.md 12, 14.1): CoD2 has no 1.1
/// `ET_MOVER`, so a brush mover is a 6 like the script models, and an item's `eFlags` are 0.
pub static COD2_ENTITY_NUMBERS: super::wire::EntityNumbers = super::wire::EntityNumbers {
    et_item: c2ev::ET_ITEM,
    et_mover: c2ev::ET_SCRIPTMOVER,
    et_scriptmover: c2ev::ET_SCRIPTMOVER,
    et_fx: c2ev::ET_FX,
    et_turret: c2ev::ET_TURRET,
    ef_teleport: vcod_cod2::net::flags::EF_TELEPORT_BIT,
    ef_nodraw: EF_NODRAW,
    ef_nonsolid: vcod_cod2::net::flags::EF_NONSOLID_BMODEL,
    ef_firing: vcod_cod2::net::flags::EF_FIRING,
    item_eflags: 0,
    event: event_to_cod2,
    tr_type: tr_type_to_cod2,
};

/// CoD2's `EF_NODRAW`: every model handler skips the entity (12.1),
/// `G_ExplodeMissile` sets it (0x810d970).
const EF_NODRAW: i32 = 0x20;

/// A 1.1 `trType` as CoD2's `BG_EvaluateTrajectory` (0x80df5d4) numbers it: gravity paused,
/// accelerate and decelerate are 6, 7 and 8, not 8, 9 and 10. A client drops on a type past 8.
pub fn tr_type_to_cod2(t: i32) -> i32 {
    use vcod_common::net::trajectory as v1tr;
    match t {
        v1tr::TR_GRAVITY_PAUSED => vcod_cod2::trajectory::TR_GRAVITY_PAUSED,
        v1tr::TR_ACCELERATE => vcod_cod2::trajectory::TR_ACCELERATE,
        v1tr::TR_DECCELERATE => vcod_cod2::trajectory::TR_DECELERATE,
        t => t,
    }
}

/// `TR_INTERPOLATE` and `TR_LINEAR_STOP` in CoD2's numbering (12.2).
const TR_INTERPOLATE: i32 = 1;
const TR_LINEAR_STOP: i32 = 3;
/// What `g_smoothClients`' extrapolating arm (0x80f56f8) gives a player's
/// `pos.trDuration`.
const SMOOTH_DURATION_MS: i32 = 50;

impl Cod2Level {
    /// `slot`'s playerstate as its snapshot carries it: pmove's fields, the weapons and ammo the
    /// script gave, the health in `stats`, and `team`'s HUD elements.
    pub fn wire_playerstate(&self, slot: usize, team: i32) -> Option<PlayerState2> {
        let p = self.players.get(slot)?.as_ref()?;
        let voted = self
            .rt
            .host
            .clients
            .get(slot)
            .map(|c| &c.voted)
            .copied()
            .unwrap_or(false);
        let own_ef = if voted { super::cod2_cmds::EF_VOTED } else { 0 };
        // A follower is sent its target's playerstate with the follow flags, its own vote bit and
        // its own non-archived HUD elements.
        if let Some(f) = self.sent_follow(slot) {
            let mut w = match &p.follow_copy {
                Some(copy) => (**copy).clone(),
                None => self.wire_playerstate(f.target, f.team)?,
            };
            let (pm, ef) = (ps!("pm_flags"), ps!("eFlags"));
            let mask = self.rt.host.clients[slot].no_spectate;
            let (pm_flags, e_flags) =
                Cod2Level::follow_flags(w.f[pm], w.f[ef], own_ef, f.forced, mask);
            w.f[pm] = pm_flags;
            w.f[ef] = e_flags;
            w.hud_current = hud_elems(&self.rt.host, slot, team).1;
            return Some(w);
        }
        let mut w = p.ps.to_wire(&PlayerState2::default());
        let ef = ps!("eFlags");
        w.f[ef] = (w.f[ef] & !super::cod2_cmds::EF_VOTED) | own_ef;
        let mut set = |i: usize, v: u32| w.f[i] = v;
        let host = &self.rt.host;
        set(ps!("clientNum"), slot as u32);
        // The turret's view lock and the cursor hint (cod2-turrets.md 4, 6).
        let g = &p.gunner;
        set(ps!("viewlocked"), g.viewlocked as u32);
        set(ps!("viewlocked_entNum"), g.viewlocked_ent);
        set(ps!("cursorHint"), g.hint as u32);
        set(ps!("cursorHintString"), g.hint_string as u32);
        set(ps!("iCompassFriendInfo"), p.compass_friend as u32);
        let weapons = host
            .clients
            .get(slot)
            .map(|c| c.weapons)
            .unwrap_or_default();
        set(ps!("weapon"), u32::from(weapons.current));
        set(ps!("weapons[0]"), weapons.held as u32);
        set(ps!("weapons[1]"), (weapons.held >> 32) as u32);
        // Four slot bytes a word (`ps+0x554`), read off the layout.
        let pack = |s: &[u8]| s.iter().rev().fold(0u32, |a, &b| a << 8 | u32::from(b));
        set(
            ps!("weaponslots[0]"),
            pack(&weapons.slots[..weapons.slots.len().min(4)]),
        );
        if weapons.slots.len() > 4 {
            set(
                ps!("weaponslots[4]"),
                pack(&weapons.slots[4..weapons.slots.len().min(8)]),
            );
        }
        set(
            ps!("offHandIndex"),
            u32::from(host.cod2().clients[slot].offhand),
        );
        // `ClientEndFrame`'s playing arm alone copies `setViewModel`'s word (0x80f76b2).
        let watches = (pm_type::SPECTATOR..=pm_type::INTERMISSION).contains(&p.ps.pm_type);
        let hands = host.clients.get(slot).filter(|_| !watches);
        set(
            ps!("viewmodelIndex"),
            hands.map_or(0, |c| c.viewmodel) as u32,
        );
        let shock = host.clients.get(slot).map_or([0; 3], |c| c.life.shellshock);
        set(ps!("shellshockIndex"), shock[0] as u32);
        set(ps!("shellshockTime"), shock[1] as u32);
        set(ps!("shellshockDuration"), shock[2] as u32);
        // The use pass runs in the playing arm only: a spectator keeps `ClientSpawn`'s 0
        // (cod2-protocol.md 15.6). A dead body's pass resets it to -1 (cod2-turrets.md 14).
        if watches {
            set(ps!("cursorHintString"), 0);
        }
        // `PM_Weapon`'s half of the playerstate.
        let ws = &p.ws;
        set(ps!("weaponstate"), ws.state as u32);
        set(ps!("weaponTime"), ws.weapon_time as u32);
        set(ps!("weaponDelay"), ws.weapon_delay as u32);
        set(ps!("grenadeTimeLeft"), ws.grenade_time_left as u32);
        set(ps!("weaponRestrictKickTime"), ws.restrict_kick_time as u32);
        set(ps!("weapAnim"), ws.weap_anim as u32);
        set(ps!("fWeaponPosFrac"), ws.pos_frac.to_bits());
        set(ps!("holdBreathScale"), ws.hold_breath_scale.to_bits());
        set(ps!("holdBreathTimer"), ws.hold_breath_timer as u32);
        set(ps!("adsDelayTime"), ws.ads_delay_time as u32);
        set(ps!("weaponrechamber[0]"), ws.rechamber as u32);
        set(ps!("weaponrechamber[1]"), (ws.rechamber >> 32) as u32);
        set(ps!("damageEvent"), p.damage_event as u32 & 0xff);
        set(ps!("damageYaw"), p.damage_yaw as u32 & 0xff);
        set(ps!("damagePitch"), p.damage_pitch as u32 & 0xff);
        if let Some(a) = host.clients.get(slot).map(|c| &c.ammo) {
            for (to, from) in w.ammo.iter_mut().zip(a.ammo) {
                *to = i32::from(from);
            }
            for (to, from) in w.ammoclip.iter_mut().zip(a.clip) {
                *to = i32::from(from);
            }
        }
        // `stats[3]` and `[4]` are the crosshair scan's client and health (cod2-hud.md 19.6), `[5]`
        // is `ClientSpawn`'s count (cod2-protocol.md 15.6). Max health in `[2]` is 1.1's layout.
        let v = self.rt.client_vitals(slot);
        if p.ps.pm_type < pm_type::SPECTATOR {
            w.stats[0] = v.health;
        }
        // The session's own, which each spawn and the script's `maxhealth` store (0x80f92e7).
        w.stats[2] = v.max_health;
        if p.ps.pm_type >= pm_type::DEAD {
            w.stats[1] = p.dead_yaw;
        }
        let identify = host.cod2().clients[slot].identify;
        w.stats[3] = identify.map_or(63, |(n, _)| i32::from(n));
        w.stats[4] = identify.map_or(0, |(_, h)| h);
        w.stats[5] = host.cod2().clients[slot].spawn_count;
        let (archived, current) = hud_elems(host, slot, team);
        w.hud_archival = archived;
        w.hud_current = current;
        if let Some(copy) = host.clients.get(slot).map(|c| &c.objectives) {
            for (dst, o) in w.objectives.iter_mut().zip(copy) {
                *dst = objective_wire(o);
            }
        }
        Some(w)
    }

    /// The follow whose playerstate `slot` is sent for its own.
    fn sent_follow(&self, slot: usize) -> Option<super::cod2_cmds::FollowView> {
        let p = self.players.get(slot)?.as_ref()?;
        p.follow.filter(|f| {
            f.target != slot
                && (p.follow_copy.is_some()
                    || self
                        .players
                        .get(f.target)
                        .and_then(Option::as_ref)
                        .is_some_and(|t| t.follow.is_none()))
        })
    }

    /// What `MSG_SetDefaultUserCmd` reads of [`Self::wire_playerstate`], without building the 9 KB
    /// of it: every client packet with a move asks.
    pub fn cmd_source(&self, slot: usize) -> Option<CmdSource> {
        let p = self.players.get(slot)?.as_ref()?;
        let host = &self.rt.host;
        if let Some(f) = self.sent_follow(slot) {
            let mut c = match &p.follow_copy {
                Some(copy) => CmdSource::of(copy),
                None => self.cmd_source(f.target)?,
            };
            let mask = host.clients[slot].no_spectate;
            (c.pm_flags, c.e_flags) =
                Cod2Level::follow_flags(c.pm_flags, c.e_flags, 0, f.forced, mask);
            return Some(c);
        }
        Some(CmdSource {
            weapon: host.clients.get(slot).map_or(0, |c| c.weapons.current),
            off_hand_index: host.cod2().clients[slot].offhand,
            view_angles: p.ps.view_angles,
            delta_angles: p.ps.delta_angles,
            pm_flags: p.ps.pm_flags,
            e_flags: p.ps.e_flags,
            leanf: p.ps.leanf,
            weapon_pos_frac: p.ws.pos_frac,
        })
    }

    /// The body `slot` puts in other clients' snapshots (0x80f56f8, `g_smoothClients`), over
    /// [`PROTOCOL_118`]'s table so the snapshot cull reads it. `None` for a client not playing.
    pub fn player_entity(&self, slot: usize) -> Option<EntityState> {
        if !self.playing(slot) {
            return None;
        }
        let mut e = self.body_entity(slot)?;
        // `.headicon` and `.headiconteam` write the entity's own words (0x80f81d4), which the
        // playerstate copy leaves alone (cod2-protocol.md 15.8).
        let (icon, team) = self.rt.host.head_icon(slot);
        e.fields[es!("iHeadIcon")] = icon;
        e.fields[es!("iHeadIconTeam")] = team;
        Some(e)
    }

    /// [`Self::player_entity`] for any client in the world, the dead
    /// included: what `cloneplayer` copies. `None` for a spectator.
    pub fn body_entity(&self, slot: usize) -> Option<EntityState> {
        let player = self.players.get(slot)?.as_ref()?;
        let ps = &player.ps;
        if matches!(ps.pm_type, pm_type::SPECTATOR | pm_type::INTERMISSION) {
            return None;
        }
        let p = PROTOCOL_118.as_cod1_shim();
        let mut e = EntityState::null(p);
        e.number = slot as u32;
        let mut seti = |i: usize, v: i32| e.fields[i] = v;
        // `pm_flags` 0x800000 or 0x400000 is a body; [`Cod2Level::playing`]
        // is the first.
        seti(es!("eType"), v1::ET_PLAYER);
        seti(es!("pos.trType"), TR_LINEAR_STOP);
        seti(es!("pos.trTime"), ps.command_time);
        seti(es!("pos.trDuration"), SMOOTH_DURATION_MS);
        seti(es!("apos.trType"), TR_INTERPOLATE);
        // The snap truncates toward zero through the integer (0x80dfd2b), so -0.95 goes out as +0
        // (cod2-protocol.md 15.7).
        let snap = |v: f32| v as i32 as f32;
        for k in 0..3 {
            seti(es!(3 "pos.trBase")[k], snap(ps.origin[k]).to_bits() as i32);
            seti(es!(3 "pos.trDelta")[k], ps.velocity[k].to_bits() as i32);
            seti(
                es!(3 "apos.trBase")[k],
                snap(ps.view_angles[k]).to_bits() as i32,
            );
        }
        seti(es!("angles2[1]"), (ps.movement_dir as f32).to_bits() as i32);
        let mut eflags = ps.e_flags as i32;
        if ps.pm_type >= pm_type::DEAD {
            eflags |= 0x20000;
        } else {
            eflags &= !0x20000;
        }
        if ps.pm_flags & vcod_cod2::net::flags::PMF_SIGHT as u32 != 0 {
            eflags |= 0x40000;
        } else {
            eflags &= !0x40000;
        }
        // A gunner names his gun (0x80dfe91), and nobody from his release on (0x810b9a4).
        if ps.e_flags & vcod_cod2::net::flags::EF_TURRET_STANCE as u32 != 0 {
            seti(es!("otherEntityNum"), player.gunner.viewlocked_ent as i32);
        } else if player.gunner.let_go == Some(self.level_time()) {
            eflags |= vcod_cod2::net::flags::EF_TURRET_STANCE;
        }
        seti(es!("eFlags"), eflags);
        seti(es!("solid"), player.solid);
        seti(es!("clientNum"), slot as i32);
        seti(es!("groundEntityNum"), ps.ground_entity_num & 0xffff);
        seti(es!("leanf"), ps.leanf.to_bits() as i32);
        // The anims pmove and the death picked, toggles and all (0x80dfcc2).
        seti(es!("legsAnim"), ps.legs_anim);
        seti(es!("torsoAnim"), ps.torso_anim);
        let weapon = self
            .rt
            .host
            .clients
            .get(slot)
            .map(|c| &c.weapons)
            .map_or(0, |w| w.current);
        seti(es!("weapon"), i32::from(weapon));
        // The prone pitches; the lerp across a stance change is not done
        // (the factor reads 1).
        if ps.effective_stance() == Stance::Prone {
            seti(es!("fTorsoHeight"), ps.prone_valid[0].to_bits() as i32);
            seti(es!("fTorsoPitch"), ps.prone_valid[1].to_bits() as i32);
            seti(es!("fWaistPitch"), ps.prone_valid[2].to_bits() as i32);
        }
        // The playerstate's ring less the events kept for the client's own ears
        // (`BodyEvents::copy_from`).
        let ring = &player.body_events;
        seti(es!("eventSequence"), ring.sequence & 0xff);
        for k in 0..4 {
            seti(es!(4 "events")[k], ring.events[k]);
            seti(es!(4 "eventParms")[k], ring.parms[k]);
        }
        Some(e)
    }

    /// The frame's entities before any client's cull, in vcod's 1.1
    /// numbering over [`PROTOCOL_118`]'s table: the object table's and
    /// every playing client's body, with whether each is broadcast.
    pub fn world_entities(&mut self, svs: i32) -> BTreeMap<u32, (EntityState, bool)> {
        let level = self;
        level.rt.expire_broadcast_times(svs);
        let mut out: BTreeMap<u32, (EntityState, bool)> = level
            .rt
            .packet_entities(PROTOCOL_118.as_cod1_shim())
            .into_iter()
            .map(|(n, e)| (n, (e, level.rt.in_snapshot_broadcast(n))))
            .collect();
        for slot in 0..level.players.len() {
            if let Some(e) = level.player_entity(slot) {
                out.insert(slot as u32, (e, false));
            }
        }
        // The missiles are `SVF_BROADCAST`; a temp entity goes by its scope and the PVS.
        out.extend(
            level
                .rt
                .body_entities(PROTOCOL_118.as_cod1_shim())
                .map(|(n, e)| (n, (e, false))),
        );
        out.extend(level.temps());
        out.extend(
            level
                .missile_entities()
                .into_iter()
                .map(|(n, e)| (n, (e, true))),
        );
        out
    }

    /// The live temp entities, each with whether it is broadcast: raised in 1.1's numbering and
    /// built in CoD2's. One CoD2 has no event for stays off the wire.
    fn temps(&self) -> Vec<(u32, (EntityState, bool))> {
        let temps = self.rt.temp_entities().filter_map(|(n, te)| {
            let broadcast = te.scope == crate::game::temp_entity::Scope::Broadcast;
            Some((n, (temp_entity(te, n)?, broadcast)))
        });
        temps.collect()
    }

    /// `SV_CreateBaseline`: every linked entity as the load left it, a temp entity too
    /// (cod2-protocol.md 14).
    pub fn baselines(&mut self) -> BTreeMap<u32, EntityState2> {
        let mut all = self.rt.baseline_entities(PROTOCOL_118.as_cod1_shim());
        all.extend(self.temps().into_iter().map(|(n, (e, _))| (n, e)));
        let sent = all.values().filter_map(to_cod2_entity);
        sent.map(|e| (e.number, e)).collect()
    }

    /// `G_GetClientState` for `slot` named `name`: its team, body model
    /// and attachments as its end frame left them.
    pub fn client_state(&mut self, slot: usize) -> ClientState2 {
        let mut cs = bare_client_state(slot, self.rt.host.client_name(slot));
        cs.f[cs!("team")] = self.rt.client_team(slot).wire() as u32;
        cs.f[cs!("modelindex")] = self.rt.client_model_index(slot) as u32;
        let models = cs!(6 "attachModelIndex");
        let tags = cs!(6 "attachTagIndex");
        for (n, (m, tag)) in self.rt.client_attachments(slot).iter().take(6).enumerate() {
            cs.f[models[n]] = *m as u32;
            cs.f[tags[n]] = *tag as u32;
        }
        cs
    }

    /// What `SV_BuildClientSnapshot` (Mac 0x195f84; cod2-killcam.md 4) sends `slot` of `world`,
    /// culled by 1.5's rule. A client whose `archivetime` finds an archived frame gets that frame's
    /// entities and roster, the second half; the lookup's trim goes back into `archivetime`.
    pub fn snapshot_entities(
        &mut self,
        live: &[Culled],
        slot: usize,
        ps: &PlayerState2,
    ) -> (Vec<EntityState2>, Option<std::rc::Rc<Vec<ClientState2>>>) {
        let mut age = self.rt.client_archive_ms(slot);
        let frame = if self.rt.host.archive_on && age > 0 {
            let found = self.archive.lookup(&mut age, true);
            if age != self.rt.client_archive_ms(slot) {
                self.rt.set_client_archive_ms(slot, age);
            }
            found.and_then(|i| self.archive.frame(i).cloned())
        } else {
            None
        };
        let client_num = ps.f[ps!("clientNum")];
        let viewer = client_num as usize;
        match frame {
            None => {
                let hidden = withheld(&self.rt.snapshot_scopes(true), viewer);
                (self.cull(live, &hidden, client_num, ps, 0), None)
            }
            Some(f) => {
                let hidden = withheld(&f.scopes, viewer);
                let ents = f.entities.iter().map(|(n, e)| (*n, &e.0, e.1));
                let ents = self.prepare_cull(ents, f.time);
                let shift = self.level_time() - f.time;
                let ents = self.cull(&ents, &hidden, client_num, ps, shift);
                (ents, Some(f.roster.clone()))
            }
        }
    }

    /// The world entities a snapshot cull reads, each with its broadcast flag and, unless
    /// broadcast, its link at `time`. A snapshot round prepares the live world once for every
    /// client.
    pub fn prepare_cull<'a>(
        &self,
        ents: impl Iterator<Item = (u32, &'a EntityState, bool)>,
        time: i32,
    ) -> Vec<Culled> {
        let vis = &self.world.vis;
        ents.filter_map(|(n, e, broadcast)| {
            let e = to_cod2_entity(e)?;
            let link = (!broadcast).then(|| link(vis, &e, time));
            Some(Culled { n, e, link })
        })
        .collect()
    }

    /// The distance squared `G_setfog` (0x80fe4bc) keeps for the three culls.
    pub(super) fn fog_cull(&self) -> Option<f32> {
        crate::world::fog_cull(&self.rt.configstrings()[PROTOCOL_118.cs.fog])
    }

    fn cull(
        &self,
        ents: &[Culled],
        hidden: &std::collections::HashSet<u32>,
        client_num: u32,
        ps: &PlayerState2,
        shift: i32,
    ) -> Vec<EntityState2> {
        let word = |i: usize| f32::from_bits(ps.f[i]);
        let [x, y, z] = ps!(3 "origin");
        let eye = [word(x), word(y), word(z) + word(ps!("viewHeightCurrent"))];
        let vis = &self.world.vis;
        // The eye's cluster and area, placed once for every entity.
        let viewer = std::cell::OnceCell::new();
        let at = || *viewer.get_or_init(|| crate::world::Viewer::at(vis, eye));
        let fog = self.fog_cull();
        ents.iter()
            .filter(|c| c.n != client_num && !hidden.contains(&c.n))
            // 1.5's rule: an entity touching no cluster is not sent.
            .filter(|c| {
                c.link
                    .as_ref()
                    .is_none_or(|l| crate::world::link_in_view(vis, at, l, false, fog))
            })
            .map(|c| {
                let mut e = c.e;
                if shift != 0 {
                    super::cod2_archive::shift_entity(&mut e, shift);
                }
                e
            })
            .collect()
    }

    /// `SV_ArchiveSnapshot` (Mac 0x194da8; cod2-killcam.md 2) while `setarchive` is on: the frame's
    /// entities, its roster and the view of every client `GetFollowPlayerState` answers for.
    /// `world` is `None` while only bots are connected.
    pub fn archive_frame(
        &mut self,
        world: Option<&std::collections::BTreeMap<u32, (EntityState, bool)>>,
        roster: &[vcod_cod2::net::delta::ClientState2],
    ) {
        if !self.rt.host.archive_on {
            return;
        }
        use super::cod2_archive::{ArchivedPs, Frame};
        let mut clients = Vec::with_capacity(self.players.len());
        for slot in 0..self.players.len() {
            let own = self.players[slot].as_ref().is_some_and(|p| {
                p.follow.is_none() && p.ps.pm_flags & super::cod2::PMF_PLAYING != 0
            }) && roster.iter().any(|cs| cs.number as usize == slot);
            let archived = own
                .then(|| {
                    let team = self.rt.client_team(slot).wire();
                    let ps = self.wire_playerstate(slot, team)?;
                    Some(std::rc::Rc::new(ArchivedPs::new(&ps, team)))
                })
                .flatten();
            clients.push(archived);
        }
        let scopes = self.rt.snapshot_scopes(false);
        let frame = Frame {
            time: self.level_time(),
            unread: world.is_none(),
            entities: (world.into_iter().flatten())
                .map(|(n, e)| (*n, std::rc::Rc::new(e.clone())))
                .collect(),
            scopes,
            roster: std::rc::Rc::new(roster.to_vec()),
            clients,
        };
        self.archive.push(frame);
    }
}

/// A client state with no level behind it: a spectator with its name.
pub fn bare_client_state(slot: usize, name: &str) -> ClientState2 {
    let mut cs = ClientState2::null(slot as u32);
    cs.f[cs!("team")] = TEAM_SPECTATOR;
    let mut bytes = vcod_cod2::net::write::latin1_bytes(name);
    bytes.resize(32, 0);
    bytes[31] = 0;
    // `name[0]`, `name[4]` .. `name[28]`: a word each.
    let words = [
        cs!("name[0]"),
        cs!("name[4]"),
        cs!("name[8]"),
        cs!("name[12]"),
        cs!("name[16]"),
        cs!("name[20]"),
        cs!("name[24]"),
        cs!("name[28]"),
    ];
    for (k, &ix) in words.iter().enumerate() {
        cs.f[ix] = u32::from_le_bytes(bytes[k * 4..k * 4 + 4].try_into().unwrap());
    }
    cs
}

/// `TEAM_SPECTATOR` in a client state's `team`.
const TEAM_SPECTATOR: u32 = 3;

/// `SV_LinkEntity`'s packed box (0x809c63a), 0 for contents that are no body: the middle byte is
/// `1 - mins.z`, not 1.1's `-mins.z` (cod2-protocol.md 15.6).
pub(super) fn pack_solid(ps: &vcod_cod2::pmove::PlayerState, contents: u32) -> i32 {
    if contents & (vcod_common::movetrace::CONTENTS_BODY | 1) == 0 {
        return 0;
    }
    let (mins, maxs) = ps.stance_box();
    let b = |v: f32| (v as i32).clamp(1, 255);
    b(32.0 + maxs.z) << 16 | b(1.0 - mins.z) << 8 | b(maxs.x)
}

/// An entity of [`Cod2Level::world_entities`] as CoD2's wire sends it: a copy, since every number
/// in it is already CoD2's. `None` for an `eType` past `ET_TURRET` below `ET_EVENTS`, or an event
/// past its table (`Bad entity type`).
pub fn to_cod2_entity(es: &EntityState) -> Option<EntityState2> {
    let mut out = EntityState2::null(es.number);
    for (to, from) in out.f.iter_mut().zip(&es.fields) {
        *to = *from as u32;
    }
    let t = out.f[es!("eType")] as i32;
    let events = c2ev::ET_EVENTS..c2ev::ET_EVENTS + c2ev::EV_NAMES.len() as i32;
    ((0..=c2ev::ET_TURRET).contains(&t) || events.contains(&t)).then_some(out)
}

/// The temp entity `te` at `number` in CoD2's numbers: its event through
/// [`event_to_cod2`], `None` for one CoD2 has no event for.
pub fn temp_entity(te: &crate::game::temp_entity::TempEntity, number: u32) -> Option<EntityState> {
    let p = PROTOCOL_118.as_cod1_shim();
    let event = event_to_cod2(te.event)?;
    let mut e = crate::game::temp_entity::build(te, number, p);
    let etype = EsField::EType.slot(p)?;
    e.fields[etype] = c2ev::ET_EVENTS + event;
    Some(e)
}

/// A world entity as [`Cod2Level::prepare_cull`] leaves it for the cull.
pub struct Culled {
    pub(super) n: u32,
    e: EntityState2,
    /// `None` for a broadcast entity, which skips the cull.
    pub(super) link: Option<(vcod_common::mapworld::LinkClusters, [f32; 3], [f32; 3])>,
}

/// Where a CoD2 entity links, and its clusters: a script mover at its trajectories at `time`,
/// anything else at its `trBase`s, with a brush model's bounds or its spawn's box
/// (`game::wire::link_box_of`).
fn link(
    vis: &vcod_common::mapworld::Visibility,
    e: &EntityState2,
    time: i32,
) -> (vcod_common::mapworld::LinkClusters, [f32; 3], [f32; 3]) {
    use super::wire::LinkBox;
    use vcod_cod2::trajectory::Trajectory2;
    let word = |i: usize| e.f[i] as i32;
    let etype = word(es!("eType"));
    let base = |ix: [usize; 3]| ix.map(|i| f32::from_bits(e.f[i]));
    let (o, a) = if etype == c2ev::ET_SCRIPTMOVER {
        // The cull's box only, as 1.1's `world::link_pose`.
        let at = |g: &str| Trajectory2::read(e, g).evaluate_f32(time).to_array();
        (at("pos"), at("apos"))
    } else {
        (base(es!(3 "pos.trBase")), base(es!(3 "apos.trBase")))
    };
    let bmodel = (word(es!("solid")) == vcod_common::net::flags::SOLID_BMODEL)
        .then(|| word(es!("index")) as usize);
    let class = match etype {
        c2ev::ET_TURRET => LinkBox::Turret,
        c2ev::ET_SCRIPTMOVER => LinkBox::ScriptMover,
        c2ev::ET_PLAYER | c2ev::ET_CORPSE => LinkBox::Body,
        _ => LinkBox::Point,
    };
    crate::world::link_at(vis, o, a, bmodel, super::wire::link_box_of(class))
}

/// CoD2's `EV_SOUND_ALIAS_AS_MASTER` among the host's events, which are 1.1's: that has none.
pub const EV_SOUND_ALIAS_AS_MASTER: i32 =
    vcod_common::net::event_ids::EV_FOREIGN | c2ev::EV_SOUND_ALIAS_AS_MASTER;

/// A 1.1 event as CoD2's table numbers it (cod2-protocol.md 15.2; the bullet hits cod2-efx.md 6.2).
/// `None` for one CoD2 has no event for, which is not sent.
pub fn event_to_cod2(event: i32) -> Option<i32> {
    use vcod_cod2::net::events as c2;
    use vcod_common::net::event_ids as v1;
    if (1..=v1::EV_STEP_VIEW).contains(&event) {
        return Some(event);
    }
    // vcod names 181..183 by what the cgame plays (cod2-efx.md 6.2).
    match event {
        v1::EV_BULLET_HIT_SMALL => return Some(c2::EV_BULLET_HIT_SMALL),
        v1::EV_BULLET_HIT_LARGE => return Some(c2::EV_BULLET_HIT_LARGE),
        EV_SOUND_ALIAS_AS_MASTER => return Some(c2::EV_SOUND_ALIAS_AS_MASTER),
        _ => {}
    }
    macro_rules! by_name {
        ($($n:ident),* $(,)?) => {
            match event {
                $(v1::$n => stringify!($n),)*
                _ => return None,
            }
        };
    }
    let name = by_name!(
        EV_WATER_TOUCH,
        EV_WATER_LEAVE,
        EV_ITEM_PICKUP,
        EV_ITEM_PICKUP_QUIET,
        EV_AMMO_PICKUP,
        EV_NOAMMO,
        EV_EMPTYCLIP,
        EV_RELOAD,
        EV_RELOAD_FROM_EMPTY,
        EV_RELOAD_START,
        EV_RELOAD_END,
        EV_RAISE_WEAPON,
        EV_PUTAWAY_WEAPON,
        EV_WEAPON_ALT,
        EV_PULLBACK_WEAPON,
        EV_FIRE_WEAPON,
        EV_FIRE_WEAPONB,
        EV_FIRE_WEAPON_LASTSHOT,
        EV_RECHAMBER_WEAPON,
        EV_EJECT_BRASS,
        EV_MELEE_SWIPE,
        EV_FIRE_MELEE,
        EV_MELEE_HIT,
        EV_MELEE_MISS,
        EV_FIRE_WEAPON_MG42,
        EV_FIRE_QUADBARREL_1,
        EV_FIRE_QUADBARREL_2,
        EV_BULLET_TRACER,
        EV_SOUND_ALIAS,
        EV_BULLET_HIT_CLIENT_SMALL,
        EV_BULLET_HIT_CLIENT_LARGE,
        EV_GRENADE_BOUNCE,
        EV_GRENADE_EXPLODE,
        EV_ROCKET_EXPLODE,
        EV_ROCKET_EXPLODE_NOMARKS,
        EV_MOLOTOV_EXPLODE,
        EV_MOLOTOV_EXPLODE_NOMARKS,
        EV_CUSTOM_EXPLODE,
        EV_CUSTOM_EXPLODE_NOMARKS,
        EV_RAILTRAIL,
        EV_BULLET,
        EV_PAIN,
        EV_CROUCH_PAIN,
        EV_DEATH,
        EV_DEBUG_LINE,
        EV_PLAY_FX,
        EV_PLAY_FX_DIR,
        EV_PLAY_FX_ON_TAG,
        EV_FLAMEBARREL_BOUNCE,
        EV_EARTHQUAKE,
        EV_DROPWEAPON,
        EV_ITEM_RESPAWN,
        EV_ITEM_POP,
        EV_PLAYER_TELEPORT_IN,
        EV_PLAYER_TELEPORT_OUT,
        EV_OBITUARY,
    );
    c2::EV_NAMES
        .iter()
        .position(|n| *n == name)
        .map(|i| i as i32)
}

/// The hud element fields the wire reads, by [`hr!`] index.
const HUD_READS: [&str; 14] = [
    "archived",
    "x",
    "y",
    "z",
    "fontscale",
    "font",
    "alignx",
    "aligny",
    "horzalign",
    "vertalign",
    "color",
    "label",
    "sort",
    "foreground",
];

const fn hud_read(name: &str) -> usize {
    let mut i = 0;
    while i < HUD_READS.len() {
        let (a, b) = (HUD_READS[i].as_bytes(), name.as_bytes());
        if a.len() == b.len() {
            let mut k = 0;
            while k < a.len() && a[k] == b[k] {
                k += 1;
            }
            if k == a.len() {
                return i;
            }
        }
        i += 1;
    }
    panic!("not in HUD_READS")
}

/// A `HUD_READS` index, resolved at compile time.
macro_rules! hr {
    ($name:literal) => {
        const { hud_read($name) }
    };
}

/// Each `HUD_READS` field's engine cell, routed once.
fn hud_cells() -> &'static [Option<usize>; 14] {
    static CELLS: std::sync::OnceLock<[Option<usize>; 14]> = std::sync::OnceLock::new();
    CELLS.get_or_init(|| {
        HUD_READS.map(|name| match route_hud_cod2(name) {
            Route::Engine { slot, .. } => Some(slot),
            _ => None,
        })
    })
}

/// `HudElem_UpdateClient` (0x8104882): the pool walked from slot 0, each element `team` or the
/// client may see into the archived or the current array, 31 a side.
pub fn hud_elems(
    host: &GameHost,
    slot: usize,
    team: i32,
) -> ([HudElem2; MAX_HUDELEMS], [HudElem2; MAX_HUDELEMS]) {
    let mut archived = [[0; HUDELEM_FIELDS.len()]; MAX_HUDELEMS];
    let mut current = archived;
    let (mut na, mut nc) = (0, 0);
    for (id, _, state) in crate::game::wire::hud_visible(host, slot, team, true) {
        let (out, n) = if hud_i32(host, id, hr!("archived")) != 0 {
            (&mut archived, &mut na)
        } else {
            (&mut current, &mut nc)
        };
        if *n < MAX_HUDELEMS {
            out[*n] = build_hud_elem(host, id, &state);
            *n += 1;
        }
    }
    (archived, current)
}

/// 1.1's `he_type_t` as CoD2 numbers it: three name strings take 3..5, so the shader is 6 and the
/// timers and clocks 7..12 (`HECmd_SetShader` 0x8104022, the timers through 0x8104124, the clocks
/// 0x81041d8). `setWaypoint`'s 13 is already CoD2's.
pub(crate) fn cod2_elem_type(t: i32) -> i32 {
    match t {
        3 => 6,
        4..=9 => t + 3,
        14..=16 => t - 11,
        t => t,
    }
}

fn build_hud_elem(host: &GameHost, id: EntId, s: &HudState) -> HudElem2 {
    let mut w = [0u32; HUDELEM_FIELDS.len()];
    let mut set = |i: usize, v: u32| w[i] = v;
    let f = |v: f32| v.to_bits();
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "type"),
        cod2_elem_type(s.elem_type) as u32,
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "x"),
        f(hud_f32(host, id, hr!("x"))),
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "y"),
        f(hud_f32(host, id, hr!("y"))),
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "z"),
        f(hud_f32(host, id, hr!("z"))),
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "fontScale"),
        f(hud_f32(host, id, hr!("fontscale"))),
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "font"),
        hud_i32(host, id, hr!("font")) as u32,
    );
    // `alignx << 2 | aligny` and `horzalign << 3 | vertalign`
    // (`vcod_cod2::hudelem`).
    let org = (hud_i32(host, id, hr!("alignx")) << 2 | hud_i32(host, id, hr!("aligny"))) as u32;
    let screen =
        (hud_i32(host, id, hr!("horzalign")) << 3 | hud_i32(host, id, hr!("vertalign"))) as u32;
    set(vcod_cod2::field!(HUDELEM_FIELDS, "alignOrg"), org);
    set(vcod_cod2::field!(HUDELEM_FIELDS, "alignScreen"), screen);
    set(vcod_cod2::field!(HUDELEM_FIELDS, "fromAlignOrg"), org);
    set(vcod_cod2::field!(HUDELEM_FIELDS, "fromAlignScreen"), screen);
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "color.rgba"),
        hud_i32(host, id, hr!("color")) as u32,
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "fromColor.rgba"),
        s.from_color as u32,
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "fadeStartTime"),
        s.fade_start as u32,
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "fadeTime"),
        s.fade_ms as u32,
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "label"),
        hud_i32(host, id, hr!("label")) as u32,
    );
    set(vcod_cod2::field!(HUDELEM_FIELDS, "width"), s.width as u32);
    set(vcod_cod2::field!(HUDELEM_FIELDS, "height"), s.height as u32);
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "materialIndex"),
        s.shader as u32,
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "fromWidth"),
        s.from_width as u32,
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "fromHeight"),
        s.from_height as u32,
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "scaleStartTime"),
        s.scale_start as u32,
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "scaleTime"),
        s.scale_ms as u32,
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "fromX"),
        f(s.from_x as f32),
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "fromY"),
        f(s.from_y as f32),
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "moveStartTime"),
        s.move_start as u32,
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "moveTime"),
        s.move_ms as u32,
    );
    set(vcod_cod2::field!(HUDELEM_FIELDS, "time"), s.time as u32);
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "duration"),
        s.duration as u32,
    );
    set(vcod_cod2::field!(HUDELEM_FIELDS, "value"), f(s.value));
    set(vcod_cod2::field!(HUDELEM_FIELDS, "text"), s.text as u32);
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "sort"),
        f(hud_f32(host, id, hr!("sort"))),
    );
    set(
        vcod_cod2::field!(HUDELEM_FIELDS, "foreground"),
        u32::from(hud_i32(host, id, hr!("foreground")) != 0),
    );
    w
}

fn hud_value(host: &GameHost, id: EntId, read: usize) -> Option<Value> {
    let slot = hud_cells()[read]?;
    host.ents.get(id).map(|e| e.engine[slot])
}

fn hud_i32(host: &GameHost, id: EntId, read: usize) -> i32 {
    hud_value(host, id, read)
        .and_then(Value::as_i32)
        .unwrap_or(0)
}

fn hud_f32(host: &GameHost, id: EntId, read: usize) -> f32 {
    hud_value(host, id, read)
        .and_then(Value::as_f32)
        .unwrap_or(0.0)
}

/// One `objective_t` as CoD2's six netfield words (`OBJECTIVE_FIELDS`):
/// the origin's floats, the entity, the team and the icon.
fn objective_wire(o: &vcod_common::net::msg::Objective) -> vcod_cod2::net::delta::Objective2 {
    let mut w = vcod_cod2::net::delta::Objective2 {
        state: o.state as u32,
        ..Default::default()
    };
    for (i, f) in vcod_cod2::net::fields::OBJECTIVE_FIELDS.iter().enumerate() {
        w.f[i] = match f.name {
            "origin[0]" => o.origin[0] as u32,
            "origin[1]" => o.origin[1] as u32,
            "origin[2]" => o.origin[2] as u32,
            "icon" => o.icon as u32,
            "entNum" => o.ent_num as u32,
            "teamNum" => o.team_num as u32,
            _ => 0,
        };
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_events_go_out_in_cod2s_numbers() {
        use vcod_common::net::event_ids as v1;
        assert_eq!(event_to_cod2(v1::EV_SOUND_ALIAS), Some(179));
        assert_eq!(event_to_cod2(v1::EV_BULLET_HIT_SMALL), Some(182));
        assert_eq!(event_to_cod2(v1::EV_BULLET_HIT_CLIENT_LARGE), Some(186));
        assert_eq!(event_to_cod2(v1::EV_OBITUARY), Some(198));
        assert_eq!(event_to_cod2(v1::EV_PLAY_FX_DIR), None);
        // The rest go by name.
        use vcod_cod2::net::events as c2;
        for (from, to) in [
            (v1::EV_PLAY_FX_ON_TAG, "EV_PLAY_FX_ON_TAG"),
            (v1::EV_FIRE_WEAPON_MG42, "EV_FIRE_WEAPON_MG42"),
            (v1::EV_GRENADE_BOUNCE, "EV_GRENADE_BOUNCE"),
            (v1::EV_ITEM_PICKUP, "EV_ITEM_PICKUP"),
            (v1::EV_FOOTSTEP_RUN_BASE + 3, "EV_FOOTSTEP_RUN_CARPET"),
        ] {
            assert_eq!(c2::event_name(event_to_cod2(from).unwrap()), Some(to));
        }
    }

    #[test]
    fn a_cod2_entity_is_built_in_cod2s_numbers() {
        use vcod_common::net::event_ids as ev;
        use vcod_gsc::{Host, Value};
        let (mut vm, mut host) = crate::game::testing::fixture();
        host.set_profile(&crate::game::profile::COD2);
        let p = PROTOCOL_118.as_cod1_shim();
        let c = vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            let atom = cx.intern_folded("classname");
            let v = Value::String(cx.intern_exact("script_model"));
            host.set_field(cx, e, atom, v).unwrap();
            let ent = host.ents.get_mut(e).unwrap();
            ent.hidden_from = u64::MAX;
            ent.events.events[0] = ev::EV_FIRE_WEAPON_MG42;
            ent.events.parms[0] = 7;
            ent.events.events[1] = ev::EV_UO_OVERHEATING;
            ent.events.parms[1] = 3;
            ent.events.seq = 2;
            let ents = crate::game::wire::packet_entities(&mut host, cx, p);
            to_cod2_entity(&ents[&e.0]).unwrap()
        });
        assert_eq!((c.i32("eType"), c.i32("eFlags")), (6, 0x20));
        assert_eq!(
            (c.i32("events[0]"), c.i32("eventParms[0]")),
            (vcod_cod2::net::events::EV_FIRE_WEAPON_MG42, 7)
        );
        assert_eq!((c.i32("events[1]"), c.i32("eventParms[1]")), (0, 0));
    }

    /// `ScriptMover_Move`'s types (0x8118c4a).
    #[test]
    fn a_cod2_mover_ramps_in_cod2s_tr_types() {
        use vcod_gsc::{Host, Value};
        let (mut vm, mut host) = crate::game::testing::fixture();
        host.set_profile(&crate::game::profile::COD2);
        let p = PROTOCOL_118.as_cod1_shim();
        let types = vm.with_cx(|cx| {
            let e = host.ents.spawn(cx).unwrap();
            let atom = cx.intern_folded("classname");
            let v = Value::String(cx.intern_exact("script_model"));
            host.set_field(cx, e, atom, v).unwrap();
            let ramp = crate::game::mover::Ramp::new(3.0, 1.0, 1.0);
            host.movers.move_to(
                e,
                0,
                glam::Vec3::ZERO,
                glam::Vec3::new(300.0, 0.0, 0.0),
                ramp,
            );
            // The entity pass steps a segment on the frame that sees it end.
            let mut frame = 0;
            [500, 1500, 2500].map(|t| {
                while frame < t {
                    frame += 50;
                    host.level_time_ms = frame;
                    crate::game::mover::run_one(&mut host, cx, e);
                }
                let ents = crate::game::wire::packet_entities(&mut host, cx, p);
                to_cod2_entity(&ents[&e.0]).unwrap().i32("pos.trType")
            })
        });
        assert_eq!(types, [7, 3, 8]);
    }

    #[test]
    fn a_built_entity_goes_out_whole() {
        let p = PROTOCOL_118.as_cod1_shim();
        let mut e = EntityState::null(p);
        e.number = 80;
        let i = |n| EntityState::field_index(p, n).unwrap();
        e.fields[i("eType")] = c2ev::ET_MISSILE;
        e.fields[i("eFlags")] = 0x0100_0000;
        e.fields[i("scale")] = 4;
        let c = to_cod2_entity(&e).unwrap();
        assert_eq!(
            c.f,
            e.fields.iter().map(|&v| v as u32).collect::<Vec<_>>()[..]
        );
        e.fields[i("eType")] = c2ev::ET_EVENTS + c2ev::EV_OBITUARY;
        assert!(to_cod2_entity(&e).is_some());
        e.fields[i("eType")] = c2ev::ET_EVENTS + 199;
        assert!(to_cod2_entity(&e).is_none());
    }
}
