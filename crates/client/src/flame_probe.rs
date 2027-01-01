//! `--probe-flame`: a United Offensive flamethrower victim
//! (docs/research/coduo-diff.md 19.3). Runs the play client's flame chunks and
//! report (`fx::flame`) off every snapshot, each nozzle at its weapon's
//! `tag_flash`, posed on a windowless renderer, or at the body's eye without an
//! adapter.

use std::collections::HashMap;
use std::time::Instant;

use glam::Vec3;
use vcod_common::collision::CollisionWorld;
use vcod_common::net::msg::{NULL_USERCMD, PsField, UserCmd, WBUTTON_IN_FLAME_V22};
use vcod_common::net::protocol::Cod1Wire;
use vcod_common::net::snapshot::Snapshot;
use vcod_common::weapon::WeaponDef;

use crate::entities::{EntityScene, SnapView, build_instances};
use crate::fx::flame::{ChunkWorld, FlameSystem, Victim, nozzles};
use crate::fx::sim::TagPose;
use crate::renderer::Renderer;

/// A standing body's view height: the victim's eye, and with no renderer the
/// firing body's nozzle.
const EYE: f32 = 60.0;
/// With no renderer, how far ahead of the eye the nozzle sits.
const NOZZLE: f32 = 16.0;

#[derive(Default)]
pub struct FlameProbe {
    flame: FlameSystem,
    world: Option<Box<CollisionWorld>>,
    weapons: Vec<Option<WeaponDef>>,
    in_flame: bool,
    t0: Option<Instant>,
    last_ms: f64,
    health: Option<i32>,
    fdcs: u32,
    /// `sv_maxclients`, which the chunks' residue test reads.
    max_clients: u32,
    /// The draw path's scene build, which poses the bodies' `tag_flash`.
    scene: Option<(Renderer, EntityScene)>,
}

impl FlameProbe {
    /// The map's collision, `sv_maxclients` and configstring 7's weapons,
    /// at a gamestate.
    pub fn load(&mut self, fs: Option<&vcod_common::pk3::Pk3Fs>, serverinfo: &str, cs7: &str) {
        self.max_clients = crate::fx::flame::max_clients(serverinfo);
        let map = vcod_common::net::info_value_for_key(serverinfo, "mapname").unwrap_or_default();
        let Some(fs) = fs else {
            println!("FLAME: no game data, no weapons or collision");
            return;
        };
        self.weapons = vcod_common::weapon_table::from_configstring(fs, cs7);
        if self.scene.is_none() {
            self.scene = Renderer::headless_sized(fs, false, 1, (64, 64))
                .map(|(r, _)| (r, EntityScene::new()));
        }
        if let Ok(bsp) = vcod_common::mapworld::find(fs, map) {
            let statics = vcod_common::props::static_models(fs, &bsp.entities);
            let p = vcod_common::net::protocol::install_protocol(fs);
            let build = vcod_common::patch::TraceBuild::client(p);
            let world = CollisionWorld::with_statics(&bsp, &statics, build);
            self.world = Some(Box::new(world));
        }
        println!(
            "FLAME: {} weapons, collision {}, nozzles {}",
            self.weapons.len(),
            self.world.is_some(),
            if self.scene.is_some() {
                "at the posed tag_flash"
            } else {
                "at the eye (no adapter)"
            }
        );
    }

    /// One frame at `now`: steps the chunks, runs the report and returns
    /// the `fdc` command to send, if any.
    pub fn frame(
        &mut self,
        now: Instant,
        p: &Cod1Wire,
        snap: &Snapshot,
        flood_open: bool,
        (fs, configstrings): (Option<&vcod_common::pk3::Pk3Fs>, &[String]),
    ) -> Option<String> {
        let ms = now
            .duration_since(*self.t0.get_or_insert(now))
            .as_secs_f64()
            * 1000.0;
        let dt = (ms - self.last_ms).max(0.0) as f32;
        self.last_ms = ms;
        let own = snap.ps.get(p, PsField::ClientNum);
        let muzzles = match (&mut self.scene, fs) {
            (Some((r, scene)), Some(fs)) => {
                let view = || SnapView { snap, own: None };
                let t = snap.server_time.raw();
                let mut built = build_instances(
                    scene,
                    (view(), view(), 1.0),
                    (&[snap], &[view()]),
                    t,
                    t,
                    own,
                    configstrings,
                    &self.weapons,
                    fs,
                    None,
                    r,
                    p,
                );
                let needed = std::collections::HashSet::new();
                scene.finish_bodies(fs, p, (snap, own), None, &needed, &mut built);
                built.muzzles
            }
            _ => eye_muzzles(p, snap),
        };
        let (places, angles) = (snap.entities.iter())
            .map(|(&num, ent)| {
                let (at, angles) = (ent.origin(p), ent.angles(p));
                ((num, Vec3::from(at)), (num, Vec3::from(angles)))
            })
            .unzip();
        let [forward, _, up] =
            vcod_common::x87::angle_vectors_msvc(Vec3::from(snap.ps.viewangles(p)));
        let origin = Vec3::from(snap.ps.origin(p));
        let view = [origin + Vec3::Z * EYE, forward, up];
        let bodies = (&places, &angles);
        let firing = nozzles(p, snap, own, &self.weapons, &muzzles, bodies, view);
        let world = self.world.as_deref();
        let v = |f: [PsField; 3]| Vec3::from_array(f.map(|f| snap.ps.get_f32(p, f)));
        let victim = u32::try_from(own).ok().map(|client| Victim {
            client,
            origin,
            mins: v(PsField::MINS),
            maxs: v(PsField::MAXS),
        });
        let bodies = victim
            .map(|v| {
                crate::play::predict::solid_bodies(p, &snap.entities, v.client, &HashMap::new())
            })
            .unwrap_or_default();
        let chunk_world = world.map(|world| ChunkWorld {
            world,
            bodies: &bodies,
            local: victim,
            max_clients: self.max_clients,
        });
        self.flame.step(
            ms,
            dt,
            &firing,
            origin + Vec3::Z * EYE,
            chunk_world.as_ref(),
        );
        let trace = world.map(|w| {
            move |s: Vec3, e: Vec3| {
                let mw = vcod_common::movetrace::MoveWorld::new(w, &bodies, u32::MAX);
                let t = mw.cg_trace(
                    s,
                    e,
                    Vec3::ZERO,
                    Vec3::ZERO,
                    vcod_common::contents::cod1::MASK_SHOT,
                );
                (t.fraction, mw.entity_num(&t))
            }
        });
        let report = self.flame.report(
            ms,
            victim,
            flood_open,
            trace.as_ref().map(|t| t as crate::fx::flame::ShotTrace),
        );
        if report.in_flame != self.in_flame {
            println!(
                "FLAME t={} in_flame={} firing={}",
                snap.server_time,
                report.in_flame,
                firing.len()
            );
        }
        self.in_flame = report.in_flame;
        let health = snap.ps.arrays.stats[0];
        if self.health != Some(health) {
            println!("FLAME t={} health={health}", snap.server_time);
            self.health = Some(health);
        }
        report.fdc.map(|n| {
            self.fdcs += 1;
            println!(
                "FLAME t={} ms={ms:.0} fdc {n} (#{})",
                snap.server_time, self.fdcs
            );
            format!("fdc {n}")
        })
    }

    /// The cmd: still, with the flag the report holds.
    pub fn cmd(&self) -> UserCmd {
        let mut cmd = NULL_USERCMD;
        if self.in_flame {
            cmd.wbuttons |= WBUTTON_IN_FLAME_V22;
        }
        cmd
    }
}

/// Every entity's nozzle at its eye along its view, for a run with no
/// adapter to pose `tag_flash` on.
fn eye_muzzles(p: &Cod1Wire, snap: &Snapshot) -> HashMap<u32, TagPose> {
    let mut muzzles = HashMap::new();
    for (&num, ent) in &snap.entities {
        let [pitch, yaw, _] = ent.angles(p).map(f32::to_radians);
        let dir = Vec3::new(
            pitch.cos() * yaw.cos(),
            pitch.cos() * yaw.sin(),
            -pitch.sin(),
        );
        let eye = Vec3::from(ent.origin(p)) + Vec3::Z * EYE;
        muzzles.insert(num, TagPose::along(eye + dir * NOZZLE, dir));
    }
    muzzles
}
