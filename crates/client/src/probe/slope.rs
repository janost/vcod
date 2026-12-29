//! `--save-slope`: every cmd and snapshot of a scripted walk, for `moves_ab.rs` and `predict_ab.rs`.

use super::fixture::{
    PLAYERSTATE_FIXTURE_DIR, Save, cmd_fields, csv, nonzero_pairs, serverinfo_key, tagged_name,
    write_fixture_file,
};
use super::*;
use vcod_common::net::codec::NetField;
use vcod_common::net::msg::{EsField, PsField};

/// What `--save-slope` records, from the first spawned snapshot on.
#[derive(Default)]
pub(super) struct SlopeCapture {
    /// Every `pm_type`'s snapshots, not only a playing or linked body's.
    pub(super) every_state: bool,
    seen: Option<u32>,
    prev_seq: Option<i32>,
    cmds: Vec<net::msg::UserCmd>,
    /// `(index into cmds at which the snapshot arrived, the line)`.
    snaps: Vec<(usize, String)>,
    /// The last cmds sent before the first snapshot was logged: the one its
    /// `commandTime` names is the replay's base for the first pair, as a
    /// teleport hides its angles.
    before: std::collections::VecDeque<net::msg::UserCmd>,
}

impl SlopeCapture {
    pub(super) fn recording(&self) -> bool {
        !self.snaps.is_empty()
    }

    pub(super) fn sent(&mut self, c: net::msg::UserCmd) {
        if self.recording() {
            self.cmds.push(c);
        } else {
            if self.before.len() == 8 {
                self.before.pop_front();
            }
            self.before.push_back(c);
        }
    }

    pub(super) fn observe(&mut self, snap: &net::snapshot::Snapshot) {
        if self.seen == Some(snap.message_num) {
            return;
        }
        let p = wire();
        // A seat is `pm_type` 1, the link (docs/research/coduo-vehicles.md).
        if !self.every_state
            && !matches!(
                snap.ps.get(p, PsField::PmType),
                PM_NORMAL | net::flags::PM_NORMAL_LINKED
            )
        {
            return;
        }
        self.seen = Some(snap.message_num);
        let f = |n: PsField| snap.ps.get_f32(p, n);
        let i = |n: PsField| snap.ps.get(p, n);
        // The step events this snapshot brought: the ring is written below
        // the sequence, 8 bits on the wire, and holds four slots.
        let seq = i(PsField::EventSequence);
        let mut steps = Vec::new();
        let mut events = Vec::new();
        if let Some(prev) = self.prev_seq {
            let gained = ((seq - prev) & 0xff).min(4);
            for k in (seq - gained)..seq {
                let slot = (k & 3) as usize;
                let (ev, parm) = (
                    ev_v1(i(PsField::EVENTS[slot])),
                    i(PsField::EVENT_PARMS[slot]),
                );
                if ev == net::event_ids::EV_STEP_VIEW {
                    steps.push(parm - 128);
                }
                events.push(format!("{ev}:{parm}"));
            }
        }
        self.prev_seq = Some(seq);
        // Every non-zero field by name, so a replay can rebuild each one the
        // predictor or the drive reads.
        let fields = |names: &[NetField], values: &[i32]| {
            let set = names.iter().zip(values).filter(|(_, v)| **v != 0);
            csv(set.map(|(f, v)| format!("{}:{v}", f.name)))
        };
        let slots = |a: &[i16]| csv(nonzero_pairs(a).iter().map(|(k, v)| format!("{k}:{v}")));
        // The seat's vehicle: its angles, which the seated view clamps read,
        // and its whole entity state, for the server's drive replay.
        let vehicle = snap
            .entities
            .get(&(i(PsField::ViewlockedEntNum) as u32))
            .filter(|_| i(PsField::EFlags) & net::flags::EF_IN_VEHICLE_V22 != 0)
            .map(|e| {
                let state = fields(p.entity_fields, &e.fields);
                format!(" vang={} veh={state}", csv(e.angles(p)))
            })
            .unwrap_or_default();
        // Where the probe's own rounds struck, `num:x,y,z` `;`-separated. One
        // impact rides several snapshots.
        let struck = |e: &net::msg::EntityState| {
            p.event_of(e.get(p, EsField::EType))
                .map(nearest_v1)
                .is_some_and(|ev| {
                    ev == net::event_ids::EV_BULLET_HIT_SMALL
                        || ev == net::event_ids::EV_BULLET_HIT_LARGE
                })
        };
        let impacts: Vec<String> = snap
            .entities
            .iter()
            .filter(|(_, e)| struck(e))
            .map(|(num, e)| format!("{num}:{}", csv(e.origin(p))))
            .collect();
        let impacts = if impacts.is_empty() {
            String::new()
        } else {
            format!(" imp={}", impacts.join(";"))
        };
        let line = format!(
            "!snap msg={} t={} ct={} origin={} vel={} ground={} view={} \
             frac={} da={} pm_flags={} step={} leanf={} weapon={} weaponstate={} \
             eflags={} vh={} pdir={} pdirpitch={} ptorso={} torso={} mdir={} ev={}\
             {vehicle}{impacts} wire={} ammo={} clip={}",
            snap.message_num,
            snap.server_time,
            i(PsField::CommandTime),
            csv(snap.ps.origin(p)),
            csv(PsField::VELOCITY.map(f)),
            i(PsField::GroundEntityNum),
            csv(snap.ps.viewangles(p)),
            f(PsField::FWeaponPosFrac),
            csv(PsField::DELTA_ANGLES.map(i)),
            i(PsField::PmFlags),
            csv(steps),
            f(PsField::Leanf),
            i(PsField::Weapon),
            i(PsField::Weaponstate),
            i(PsField::EFlags),
            f(PsField::ViewHeightCurrent),
            f(PsField::ProneDirection),
            f(PsField::ProneDirectionPitch),
            f(PsField::ProneTorsoPitch),
            csv([
                PsField::FTorsoHeight,
                PsField::FTorsoPitch,
                PsField::FWaistPitch
            ]
            .map(f)),
            i(PsField::MovementDir),
            csv(events),
            fields(p.player_fields, &snap.ps.fields),
            slots(&snap.ps.arrays.ammo),
            slots(&snap.ps.arrays.ammoclip)
        );
        if self.snaps.is_empty() {
            self.cmds.extend(self.before.drain(..));
        }
        self.snaps.push((self.cmds.len(), line));
    }
}

/// Which walk a slope capture recorded: `--probe-moves`, `--probe-vehicle` or
/// `--probe-uo-weapon`.
#[derive(Clone, Copy)]
pub(super) enum SlopeWalk {
    Moves,
    Vehicle,
    OnFoot,
}

/// `!cmd` and `!snap` lines in the order the probe saw them. The header's
/// server settings, `<probe>`, `<script>` and `<type>` are a template the
/// committer fills in, not what the run used.
pub(super) fn write_slope_fixture(
    configstrings: &[String],
    join: &JoinProbe,
    capture: &SlopeCapture,
    cmd_ms: u64,
    walk: SlopeWalk,
    protocol: &net::protocol::Cod1Wire,
    save: &Save,
) -> anyhow::Result<()> {
    let key = |k: &str| serverinfo_key(configstrings, k);
    let map = key("mapname");
    // A client-probe gametype runs `dm::main` under its own name; the replay
    // needs the gametype whose rules the map was loaded under.
    let gametype = match key("g_gametype") {
        // `probe_vehicle` runs tdm's.
        "probe_vehicle" => "tdm",
        g if g.starts_with("probe_") => "dm",
        g => g,
    };
    let env = match protocol.transport.version {
        6 => "COD_VERSION=1.5 ",
        22 => "COD_VERSION=uo ",
        _ => "",
    };
    let recipe = match walk {
        SlopeWalk::Moves => format!(
            "client-probes/probe_prone {map} +set probe_teleport 1\n\
             # +set probe_spot street and --net-probe --save-slope --probe-moves --probe-cmd-ms {cmd_ms}:\n\
             # moves_script() from the placement, facing world yaw 0. !cmd is a\n"
        ),
        SlopeWalk::Vehicle => format!(
            "client-probes/probe_vehicle {map}\n\
             # +set probe_vehicletype <type> and --net-probe --probe-team axis --probe-vehicle\n\
             # seats|drive|gun --save-slope --probe-cmd-ms {cmd_ms}: vehicle_probe.rs SEATS (one\n\
             # player through every seat), DRIVE (one driver) or GUN (one gunner, the gun swept\n\
             # past its spans). vang is the seat's vehicle's angles as the\n\
             # snapshot sent them, veh its every non-zero entity field. !cmd is a\n"
        ),
        SlopeWalk::OnFoot => format!(
            "client-probes/<probe> {map} and --net-probe\n\
             # --save-slope --probe-uo-weapon <script> --probe-cmd-ms {cmd_ms}. !cmd is a\n"
        ),
    };
    let mut out = format!(
        "# Retail CoD {} dedicated server playerstate along a walked route, per usercmd.\n\
         # map {map}, g_gametype {gametype}, joined {}, weapon {}, dedicated 1,\n\
         # sv_maxclients 8, sv_pure 0, stock scr_* defaults, one client on the server.\n\
         # Captured with {env}tools/run_probe.sh {recipe}\
         # usercmd as it went on the wire (angles already rebased on delta_angles),\n\
         # !snap the playerstate the next snapshot carried, with ct its commandTime.\n\
         # Floats are printed exactly; step lists the EV_STEP_VIEW parms the snapshot\n\
         # brought, minus the 128 bias, and ev every event:parm it brought; wire is\n\
         # every non-zero netfield as decoded (pm_flags in 1.1's layout), ammo and clip\n\
         # the non-zero slots. The cmds ahead of the first !snap went out before it.\n\
         # imp, where present, is every bullet-impact temp entity the snapshot carried\n\
         # as entnum:x,y,z, ;-separated; one impact rides several snapshots.\n\
         # cmd_ms {cmd_ms}\n",
        retail_build(),
        join.team,
        join.weapon
    );
    // The weapon list a replay loads its defs by, where it is not 1.1's.
    if protocol.is_uo() {
        let cs7 = configstrings.get(7).map(String::as_str).unwrap_or("");
        out.push_str(&format!("# cs7 {cs7}\n"));
    }
    let mut next_snap = capture.snaps.iter().peekable();
    for (i, c) in capture.cmds.iter().enumerate() {
        while let Some((at, line)) = next_snap.peek() {
            if *at > i {
                break;
            }
            out.push_str(line);
            out.push('\n');
            next_snap.next();
        }
        out.push_str(&format!("!cmd {}\n", cmd_fields(c)));
    }
    for (_, line) in next_snap {
        out.push_str(line);
        out.push('\n');
    }
    let path = write_fixture_file(
        &PLAYERSTATE_FIXTURE_DIR,
        &tagged_name(&format!("{map}-{gametype}-slope-{cmd_ms}ms"), save.tag),
        &out,
        save,
    )?;
    println!(
        "slope: {} cmds, {} snapshots -> {path}",
        capture.cmds.len(),
        capture.snaps.len()
    );
    Ok(())
}
