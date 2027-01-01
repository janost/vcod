//! `Phase::Live`'s frame: the snapshots posed, predicted, viewed, heard
//! and drawn.

use super::*;
use crate::frontend::connect::map_picture;
use crate::play::third_person;
use crate::redraw::Tick;
use vcod_common::fguard;
use vcod_common::net::flags::PM_DEAD;
use vcod_common::net::msg::{EsField, PsField};
use vcod_common::weapon_table;

impl App {
    /// `Phase::Live`'s frame between two gamestates: the snapshots drawn.
    pub(crate) fn live_frame(
        &mut self,
        tick: &Tick,
        prof: &mut frame_prof::Span,
        vm: &mut Option<renderer::VmDraw>,
        hud_quads: &mut Vec<hud::HudQuad>,
    ) -> renderer::Frame {
        let Tick {
            time, cull, aspect, ..
        } = *tick;
        let Some(r) = &mut self.renderer else {
            unreachable!()
        };
        let Mode::Online {
            net,
            cam,
            input,
            ring,
            predictor,
            view,
            phase,
            join,
            ..
        } = &mut self.mode
        else {
            unreachable!()
        };
        let Phase::Live(live) = phase else {
            unreachable!()
        };
        let LivePhase {
            world,
            weapons,
            scene,
            walk,
            events,
            predicted_events,
            clock,
            last_loop_snap,
            model_bounds,
            looped_fx,
            missile_trails,
            vehicle_trails,
            drawn_pos,
            drawn_vehicle_angles,
            seat_turn,
            gunner_sway,
            turret_sway,
            seat_frac,
            seat_fade,
            server_loads,
        } = &mut **live;
        let viewer = Viewer::of(net, clock);
        let Viewer { p, drawn, .. } = viewer;
        let render_time = drawn.map(|d| d.now);
        let newest = net.snapshots().newest();
        let walked = walk.frame(net.snapshots(), drawn.map(|d| (d.a, d.b)));
        // The newest snapshot's movers, which the prediction and the cgame's entity clip meet.
        let movers = newest.map(|s| {
            let movers = pmove::movers::SnapshotMovers::from_entities(p, &s.entities);
            (movers, s.server_time.raw())
        });
        let mut cx = LiveCx {
            fs: &self.fs,
            shell: &self.shell,
            audio: &mut self.audio,
            fx: &mut self.fx,
            flame: &mut self.flame,
            client_bullets: &mut self.client_bullets,
            hud: &mut self.hud,
            foreign_events: &mut self.foreign_events,
            build_ms: &mut self.build_ms,
            viewmodel: &mut self.viewmodel,
            look_zoom: &mut self.look_zoom,
            fx_ms: &mut self.fx_ms,
            quick_chat: &self.quick_chat,
        };
        let Posed {
            mut built,
            shadow_marks,
            mut view_lean,
            mut feet,
            lerped,
            intermission_roll,
            death,
        } = cx.pose(
            prof, r, net, cam, input, world, weapons, scene, drawn_pos, seat_frac, viewer, &walked,
        );

        let (seat_now, predicted, view_ps, evs) = cx.predict(
            tick,
            viewer,
            prof,
            r,
            net,
            cam,
            input,
            ring,
            predictor,
            view,
            join,
            world,
            weapons,
            &walked,
            events,
            predicted_events,
            drawn_pos,
            drawn_vehicle_angles,
            movers.as_ref(),
            lerped.as_ref(),
            &built.entity_pos,
            &built.vehicle_angles,
            &mut feet,
            &mut view_lean,
        );

        let (view_roll, in_water, shock) = cx.view(
            tick,
            viewer,
            prof,
            r,
            net,
            cam,
            input,
            view,
            join,
            world,
            weapons,
            scene,
            seat_turn,
            gunner_sway,
            turret_sway,
            seat_frac,
            &built.entity_pos,
            &built.vehicle_angles,
            built.turret_eye,
            view_lean,
            feet,
            lerped.as_ref(),
            intermission_roll,
            death,
            seat_now,
            &predicted,
            &view_ps,
        );

        let (local_player, fov) = cx.gun(
            tick,
            viewer,
            vm,
            net,
            cam,
            view,
            weapons,
            lerped.as_ref(),
            &predicted,
            &view_ps,
            view_roll,
            shock,
        );
        let (fov_x, aspect) = match render_time.filter(|_| in_water) {
            Some(now) => camera::water_sway(fov, aspect, now),
            None => (fov, aspect),
        };
        if let Some(d) = vm {
            d.fov_x = fov_x;
        }
        let view_proj =
            camera::view_proj_from(cam.pos, cam.yaw, cam.pitch, view_roll, fov_x, aspect);
        if let (Some(newest), Some(drawn)) = (newest, drawn) {
            let needed = cx.tagged_bodies(p, newest, weapons, &evs);
            // `vc_shadows` casts what stands out of view, too.
            let frustum = (!self.shell.cvar_bool("vc_shadows"))
                .then(|| vcod_common::vis::Frustum::from_view_proj(view_proj));
            scene.finish_bodies(
                &self.fs,
                p,
                (drawn.b, viewer.skip_num),
                frustum.as_ref(),
                &needed,
                &mut built,
            );
        }

        let (cam_forward, cam_right, cam_up, fx_t0) = cx.tagged_fx(
            tick,
            viewer,
            prof,
            net,
            cam,
            view,
            world,
            weapons,
            scene,
            looped_fx,
            missile_trails,
            vehicle_trails,
            &walked,
            &mut built,
            view_roll,
        );
        // Where the newest snapshot has them, for the names under the crosshair, the events and
        // the sounds.
        if let Some((movers, at)) = &movers {
            movers.place(world, *at);
        }

        prof.next(frame_prof::Stage::Events);
        let (screen_w, screen_h) = r.screen_size();

        let no_clients = BTreeMap::new();
        let no_entities = vcod_common::net::snapshot::EntityMap::new();
        let entity_origin = |num: i32| {
            let num = u32::try_from(num).ok()?;
            built.entity_pos.get(&num).map(|v| v.to_array())
        };
        // Retail reads `cg_entities[n].currentState`;
        // the newest snapshot stands in.
        let turret_weapon = newest.and_then(|s| {
            let int = |n: PsField| s.ps.get(p, n);
            let num = turret::ridden(
                int(PsField::EFlags),
                int(PsField::Viewlocked),
                int(PsField::ViewlockedEntNum),
                p.is_uo(),
            )?;
            let w = s.entities.get(&num)?.get(p, EsField::Weapon);
            usize::try_from(w).ok()
        });
        // uo cgame 0x30031e20.
        let vehicle_turret_yaw = newest
            .filter(|s| s.ps.get(p, PsField::EFlags) & net::flags::EF_IN_VEHICLE_V22 != 0)
            .and_then(|s| {
                let num = u32::try_from(s.ps.get(p, PsField::ViewlockedEntNum)).ok()?;
                let f = scene.tag_pose(&self.fs, num, "tag_turret")?.axis[0];
                Some(f.y.atan2(f.x).to_degrees())
            });
        let client_cvar = |c: &str| join.cvars.get(c, net.configstrings(), &self.shell);
        let server_address = net.transport().peer().map(|a| a.to_string());
        let interrupted = !viewer.demo
            && drawn.is_some_and(|d| {
                // `CMD_BACKUP`
                let kept = if p.is_v1() { 64 } else { 128 };
                ring.interrupted(kept, d.a.ps.get(p, PsField::CommandTime), d.now)
            });
        let draw = hud::DrawToggles::read(&self.shell);
        let crosshair_client = newest.filter(|_| draw.names).and_then(|s| {
            let own = u32::try_from(viewer.ps_client).ok()?;
            let view = (cam.pos, cam_forward);
            hud::crosshair_names::scan(p, &s.entities, own, &built.entity_pos, world, view)
        });
        let hud_frame = hud::HudFrame {
            now: time,
            screen_w,
            screen_h,
            configstrings: net.configstrings(),
            clients: newest.map_or(&no_clients, |s| &s.clients),
            protocol: p,
            // The render clock, so hudelem tweens and
            // timers move between snapshots.
            server_time: render_time.unwrap_or(0),
            snap_time: drawn.map_or(0, |d| d.a.server_time.raw()),
            ps: (lerped.as_ref())
                .filter(|_| predicted.is_none())
                .or(newest.map(|s| &s.ps)),
            snap_ps: drawn.map(|d| d.snap_ps).or(newest.map(|s| &s.ps)),
            entities: newest.map_or(&no_entities, |s| &s.entities),
            predicted: predicted.as_ref().filter(|_| local_player).map(|v| &v.pred),
            weapons,
            localized: &self.localized,
            view_yaw: cam.yaw.to_degrees(),
            eye: cam.pos.to_array(),
            fov,
            entity_origin: &entity_origin,
            turret_weapon,
            vehicle_turret_yaw,
            cvar: &client_cvar,
            bound_key: &|cmd| bound_key(&self.shell, &self.localized, p, cmd),
            draw,
            weapon_select: input.drawn_select(),
            own_client: net
                .gamestate()
                .and_then(|g| u32::try_from(g.client_num).ok()),
            crosshair_client,
            server_address: server_address.as_deref(),
            interrupted,
        };

        cx.events(
            tick,
            viewer,
            vm,
            net,
            cam,
            input,
            world,
            weapons,
            scene,
            &built,
            &predicted,
            evs,
            local_player,
            newest,
            &hud_frame,
        );

        cx.sound(
            tick,
            viewer,
            prof,
            r,
            net,
            view,
            world,
            weapons,
            scene,
            last_loop_snap,
            &mut built.instances,
            &built.muzzles,
            &built.entity_pos,
            &built.entity_angles,
            model_bounds,
        );

        let fdc = cx.flame(
            tick,
            viewer,
            r,
            net,
            cam,
            input,
            world,
            weapons,
            &built,
            &shadow_marks,
            cam_forward,
            cam_right,
            cam_up,
            feet,
            fx_t0,
            newest,
        );

        prof.next(frame_prof::Stage::Hud);
        if let Some(hud) = &mut self.hud {
            let hud_t0 = Instant::now();
            hud.set_message_widths(
                self.shell.cvar_i32("cg_gameMessageWidth"),
                self.shell.cvar_i32("cg_gameBoldMessageWidth"),
                screen_w as u32,
            );
            hud.set_chat_rules(hud::chat::Rules::read(&self.shell, p.is_uo()));
            *hud_quads = hud.build(&hud_frame);
            self.hud_ms = hud_t0.elapsed().as_secs_f32() * 1000.0;
            // The vote draw's `player_talk` on a
            // changed time or count.
            if std::mem::take(&mut hud.vote_sound) {
                self.audio.play_local(&self.fs, "player_talk");
            }
        }
        // Over the whole 2D pass, which an intermission leaves early (uo cgame 0x3001c0f1).
        if let Some(now) = render_time.filter(|_| viewer.pm_type != net::flags::PM_INTERMISSION) {
            let black = seat_fade.step(seat_now.map(|s| s.0), *seat_frac != 0.0, now);
            if black > 0.0 {
                let screen = [0.0, 0.0, screen_w, screen_h];
                hud_quads.push(hud::HudQuad::rect(screen, [0.0, 0.0, 0.0, black], "white"));
            }
        }
        // `CG_DrawActiveFrame` (cgame 0x30033980) draws this alone from the first silent frame on
        if interrupted && let Some(new) = server_loads {
            if !std::mem::replace(&mut new.shown, true) {
                let closes = play::join::RestartCloses {
                    popups: true,
                    escapes: 1,
                    skip_on_main: p.is_v1(),
                };
                self.ui_pending
                    .extend(self.ui.map_restart(closes, &self.shell));
            }
            let picture = map_picture(&self.fs, &new.map);
            let titles = [picture.as_str(), &new.gametype, &new.map];
            let (size, ms) = ((screen_w, screen_h), tick.local_ms as i32);
            *hud_quads = (self.ui).server_loads_screen(size, titles, ms, &self.localized);
        }
        // After the HUD, which borrows the snapshot ring.
        if let Some(n) = fdc {
            net.send_reliable(&format!("fdc {n}"));
        }

        renderer::Frame {
            view_proj,
            eye: cam.pos,
            fwd: cam_forward,
            up: Vec3::Z,
            time: shader_clock(net, render_time, time),
            fov_x,
            aspect,
            cull,
            hud_lines: Vec::new(),
        }
    }
}

/// The seconds the frame's shaders and fog run at: a demo's `cg.time`, which a freeze holds, else
/// the wall's `time`.
fn shader_clock(
    net: &net::NetClient<net::UdpTransport>,
    render_time: Option<i32>,
    time: f64,
) -> f64 {
    match render_time.filter(|_| net.is_demo()) {
        Some(t) => f64::from(t) / 1000.0,
        None => time,
    }
}

/// The two snapshots the frame lies between.
#[derive(Clone, Copy)]
struct Drawn<'a> {
    /// `cg.time`, and whether a held demo stands on it.
    now: i32,
    held: bool,
    /// `cg.snap`.
    a: &'a net::snapshot::Snapshot,
    b: &'a net::snapshot::Snapshot,
    /// `cg.snap`'s playerstate, `b`'s once another player's or life's arrived in it.
    snap_ps: &'a net::msg::PlayerState,
    /// How far `now` is from `a` to `b`, 0 to 1.
    f: f32,
}

impl<'a> Drawn<'a> {
    /// `None` until a snapshot has set the clock.
    fn at(
        net: &'a net::NetClient<net::UdpTransport>,
        clock: &play::clock::ServerClock,
    ) -> Option<Drawn<'a>> {
        clock.delta()?;
        let now = clock.server_time();
        let (a, b) = net.snapshots().two_for_time(now)?;
        let f = fguard::clamp(
            (Msec::from_raw(now) - a.server_time) as f32
                / (b.server_time - a.server_time).max(1) as f32,
            0.0,
            1.0,
        );
        let snap_ps = play::view::snap_ps(net.protocol(), a, b);
        Some(Drawn {
            now,
            held: clock.held(),
            a,
            b,
            snap_ps,
            f,
        })
    }
}

/// The viewer's values every step of the live frame reads.
#[derive(Clone, Copy)]
struct Viewer<'a> {
    drawn: Option<Drawn<'a>>,
    p: &'static net::protocol::Cod1Wire,
    client_num: i32,
    ps_client: i32,
    demo: bool,
    pm_type: i32,
    snapshot_view: bool,
    skip_num: i32,
}

impl<'a> Viewer<'a> {
    /// Off the newest snapshot: who the camera is and how it views.
    fn of(
        net: &'a net::NetClient<net::UdpTransport>,
        clock: &play::clock::ServerClock,
    ) -> Viewer<'a> {
        let p = net.protocol();
        let client_num = net.gamestate().map_or(-1, |g| g.client_num);
        // A follower's camera sits in the followed body (docs/research/cod11-events-and-fx.md,
        // section 7): skip that one.
        let ps_client = net
            .snapshots()
            .newest()
            .map_or(-1, |s| s.ps.get(p, PsField::ClientNum));
        // A demo draws its recorder as a followed player (`CG_InterpolatePlayerState` under
        // `cg.demoPlayback`).
        let demo = net.is_demo();
        let following = ps_client >= 0 && (ps_client != client_num || demo);
        // Intermission (5) and dead (6, 7) take no view from the cmd (Q3 `PM_UpdateViewAngles`), so
        // those draw the snapshot's.
        let pm_type = net
            .snapshots()
            .newest()
            .map_or(0, |s| s.ps.get(p, PsField::PmType));
        let snapshot_view = following || (5..=7).contains(&pm_type);
        let skip_num = if following { ps_client } else { client_num };
        Viewer {
            drawn: Drawn::at(net, clock),
            p,
            client_num,
            ps_client,
            demo,
            pm_type,
            snapshot_view,
            skip_num,
        }
    }
}

/// A UO seat off the newest snapshot: the seat, the vehicle, its angles.
type Seated = (play::seat::Seat, u32, [f32; 3]);

/// What the steps after `LiveCx::pose` read of it.
#[derive(Default)]
struct Posed {
    built: entities::BuiltScene,
    shadow_marks: Vec<crate::marks::MarkRequest>,
    /// The drawn `leanf`; the intermission view takes none (cgame 0x30033413).
    view_lean: f32,
    /// The drawn origin, whose height the eye never goes under (cgame 0x30032de5).
    feet: Option<Vec3>,
    /// The drawn pair's playerstate, which a follower and a demo view through.
    lerped: Option<net::msg::PlayerState>,
    /// The snapshots' `viewangles[2]`, radians.
    intermission_roll: f32,
    /// A dead player's `viewangles` and the yaw to his killer.
    death: Option<([f32; 3], f32)>,
}

/// The App fields the live frame's steps use, borrowed apart from the mode and the renderer.
struct LiveCx<'a> {
    fs: &'a Pk3Fs,
    shell: &'a console::shell::Shell,
    audio: &'a mut audio::AudioSystem,
    fx: &'a mut fx::sim::FxSystem,
    flame: &'a mut fx::flame::FlameSystem,
    client_bullets: &'a mut fx::client_bullet::ClientBullets,
    hud: &'a mut Option<hud::Hud>,
    foreign_events: &'a mut HashSet<i32>,
    build_ms: &'a mut f32,
    viewmodel: &'a mut viewmodel::ViewModels,
    look_zoom: &'a mut (f32, bool),
    fx_ms: &'a mut f32,
    quick_chat: &'a crate::quick_chat::QuickChat,
}

impl LiveCx<'_> {
    /// Poses the drawn pair's entities and puts the camera on it.
    #[expect(clippy::too_many_arguments)]
    fn pose(
        &mut self,
        prof: &mut frame_prof::Span,
        r: &mut Renderer,
        net: &net::NetClient<net::UdpTransport>,
        cam: &mut FlyCamera,
        input: &mut Box<play::input::PlayInput>,
        world: &mut collision::CollisionWorld,
        weapons: &[Option<weapon::WeaponDef>],
        scene: &mut entities::EntityScene,
        drawn_pos: &mut HashMap<u32, Vec3>,
        seat_frac: &mut f32,
        viewer: Viewer,
        walked: &play::walk::Walked,
    ) -> Posed {
        let Viewer {
            drawn,
            p,
            client_num,
            pm_type,
            snapshot_view,
            skip_num,
            ..
        } = viewer;
        let mut posed = Posed::default();
        if let Some(Drawn { now, a, b, f, .. }) = drawn {
            let ps = play::view::interpolated_ps(p, a, b, now);
            let view_angles = ps.viewangles(p).map(camera::wrap180);
            // `cg.renderingThirdPerson` (cgame 0x30033d39) reads `cg.nextSnap`; the newest snapshot
            // may have him alive again, and the predicted eye is that one's.
            if ps.get(p, PsField::PmType) >= PM_DEAD && pm_type >= PM_DEAD {
                posed.death = Some((view_angles, ps.arrays.stats[1] as f32));
            }
            let t0 = Instant::now();
            prof.next(frame_prof::Stage::Pose);
            // Last frame's, for the gunner's trace down.
            let bodies = play::predict::solid_bodies(p, &b.entities, client_num as u32, drawn_pos);
            scene.swing_speed = self.shell.cvar_f32("bg_swingSpeed");
            // Ours off the cmd, a followed one's off the snapshots.
            scene.view = Some(if snapshot_view {
                view_angles
            } else {
                let delta = PsField::DELTA_ANGLES.map(|f| b.ps.get(p, f));
                let (y, pt, r) = own_view(input.cmd_angles(), delta);
                [-pt.to_degrees(), y.to_degrees(), r.to_degrees()]
            });
            // `cg.predictedPlayerEntity` (1.1 0x3001bd00): undrawn in first person, for its tags;
            // drawn once the view leaves its UO seat (cgame 0x3003392b).
            let seat_body = b.ps.get(p, PsField::PmType) != 5
                && play::seat::of_snapshot(p, b)
                    .is_some_and(|(seat, ..)| play::seat::own_body_drawn(seat, *seat_frac));
            let view_body = |s: &net::snapshot::Snapshot| {
                s.ps.get(p, PsField::PmFlags) & net::flags::PMF_VIEW_BODY != 0
            };
            let own_pair = view_body(b).then(|| {
                (
                    play::seat::own_body(p, &a.ps),
                    play::seat::own_body(p, &b.ps),
                )
            });
            let view = |s, own| entities::SnapView { snap: s, own };
            let own_bodies: Vec<_> = (walked.next.iter())
                .map(|s| view_body(s).then(|| play::seat::own_body(p, &s.ps)))
                .collect();
            let next: Vec<_> = (walked.next.iter().zip(&own_bodies))
                .map(|(s, own)| view(s, own.as_ref()))
                .collect();
            let mut built = entities::build_instances(
                scene,
                (
                    view(a, own_pair.as_ref().map(|o| &o.0)),
                    view(b, own_pair.as_ref().map(|o| &o.1)),
                    f,
                ),
                (&walked.current, &next),
                now,
                net.snapshots()
                    .newest()
                    .map_or(b.server_time, |s| s.server_time)
                    .raw(),
                if seat_body { -1 } else { skip_num },
                net.configstrings(),
                weapons,
                self.fs,
                Some(MoveWorld::new(world, &bodies, u32::MAX)),
                r,
                p,
            );
            *self.build_ms = t0.elapsed().as_secs_f32() * 1000.0;
            prof.next(frame_prof::Stage::Net);
            frame_digest::submodels(&built.submodels);
            r.set_submodels(&built.submodels);
            r.set_entity_lights(std::mem::take(&mut built.scene_lights));
            // `cg_shadows` 2 is the renderer's
            // stencil path; only 1 places blobs.
            if self.shell.cvar_i32("cg_shadows") == 1 {
                let snap_origin = Vec3::from(a.ps.origin(p));
                posed.shadow_marks = built
                    .shadow_casters
                    .iter()
                    .filter_map(|&o| blob_shadow::player_shadow(&*world, snap_origin, o))
                    .collect();
            }
            let pos = Vec3::from(ps.origin(p));
            let vh = ps.get_f32(p, PsField::ViewHeightCurrent);
            cam.pos = pos + Vec3::Z * play::view::eye_height(pm_type, vh);
            posed.feet = Some(pos);
            if pm_type != 5 {
                posed.view_lean = ps.get_f32(p, PsField::Leanf);
            }
            if snapshot_view {
                let [pitch, yaw, roll] = view_angles.map(f32::to_radians);
                cam.yaw = yaw;
                cam.pitch = -pitch;
                if pm_type == 5 {
                    posed.intermission_roll = roll;
                }
            }
            posed.built = built;
            posed.lerped = Some(ps);
        }
        posed
    }

    /// The seat, the prediction, the view's playerstate and the snapshot's events.
    #[expect(clippy::too_many_arguments)]
    fn predict(
        &mut self,
        tick: &Tick,
        viewer: Viewer,
        prof: &mut frame_prof::Span,
        r: &mut Renderer,
        net: &net::NetClient<net::UdpTransport>,
        cam: &mut FlyCamera,
        input: &mut Box<play::input::PlayInput>,
        ring: &mut play::cmds::CmdRing,
        predictor: &mut Box<play::predict::Predictor>,
        view: &mut Box<play::view::OnlineView>,
        join: &mut Box<play::join::Join>,
        world: &mut collision::CollisionWorld,
        weapons: &[Option<weapon::WeaponDef>],
        walked: &play::walk::Walked,
        events: &mut play::events::SnapshotEvents,
        predicted_events: &mut play::events::PredictedEvents,
        drawn_pos: &mut HashMap<u32, Vec3>,
        drawn_vehicle_angles: &mut HashMap<u32, [f32; 3]>,
        movers: Option<&(pmove::movers::SnapshotMovers, i32)>,
        lerped: Option<&net::msg::PlayerState>,
        entity_pos: &HashMap<u32, Vec3>,
        vehicle_angles: &HashMap<u32, [f32; 3]>,
        feet: &mut Option<Vec3>,
        view_lean: &mut f32,
    ) -> (
        Option<Seated>,
        Option<play::predict::PredictedView>,
        Option<play::view::ViewPs>,
        Vec<net::events::GameEvent>,
    ) {
        let Tick { local_ms, .. } = *tick;
        let Viewer {
            drawn,
            p,
            client_num,
            ps_client,
            demo,
            pm_type,
            ..
        } = viewer;
        // A UO vehicle seat (docs/research/coduo-vehicles.md).
        let seat_now = net
            .snapshots()
            .newest()
            .and_then(|s| play::seat::of_snapshot(p, s));
        predictor.seat_angles = seat_now.map_or([0.0; 3], |(_, num, vang)| {
            drawn_vehicle_angles.get(&num).copied().unwrap_or(vang)
        });
        predictor.vehicles.clear();
        if let Some(s) = net.snapshots().newest().filter(|_| p.is_uo()) {
            predictor.vehicles.extend(
                s.entities
                    .iter()
                    .filter(|(_, e)| e.get(p, EsField::EType) == net::flags::ET_VEHICLE_V22)
                    .map(|(&n, e)| {
                        let at = drawn_pos.get(&n).copied();
                        (n, at.unwrap_or_else(|| Vec3::from(e.origin(p))))
                    }),
            );
        }
        // The cgame's `bg_*` cvars, off the 140/204 mirror.
        // UO's cgame never registers `bg_nofatigue`.
        predictor.bg = pmove::BgCvars {
            nofatigue: false,
            ..pmove::BgCvars::from_cvars(|c| join.cvars.get(c, net.configstrings(), self.shell))
        };
        if let Some(d) = drawn {
            predictor.set_time(d.now);
        }
        let predicted = if ps_client == client_num && !demo {
            net.snapshots()
                .newest()
                .zip(movers)
                .and_then(|(s, movers)| {
                    let bodies =
                        play::predict::solid_bodies(p, &s.entities, client_num as u32, drawn_pos);
                    predictor.predict(p, &s.ps, ring, world, &bodies, movers, weapons, local_ms)
                })
        } else {
            predictor.reset();
            None
        };
        drawn_pos.clone_from(entity_pos);
        drawn_vehicle_angles.clone_from(vehicle_angles);
        if let Some(v) = &predicted {
            cam.pos = v.origin + Vec3::Z * play::view::eye_height(pm_type, v.view_height);
            *feet = Some(v.origin);
            *view_lean = v.pred.ps.lean;
        }
        if let Some(s) = net.snapshots().newest() {
            let spawn = (s.ps.get(p, PsField::ClientNum), s.ps.arrays.stats[5]);
            view.track_spawn(spawn);
            if let Some(hud) = &mut self.hud {
                hud.track_spawn(spawn);
            }
            let mut held = play::input::Held::from_ps(&s.ps, p, weapons);
            if let Some(d) = drawn {
                held.cg_snap(&s.ps, &d.a.ps, p);
            }
            input.sync(&held);
        }
        // A followed player's view weapon, zoom and scope
        // come off the snapshot, as retail draws them.
        let view_ps = net.snapshots().newest().and_then(|s| {
            pmove::predict::on_foot(pm_type).then(|| {
                let mut v = match &predicted {
                    Some(v) => play::view::ViewPs::from_predicted(
                        &v.pred,
                        s.ps.get(p, PsField::ViewmodelIndex),
                    ),
                    None => play::view::ViewPs::from_snapshot(p, lerped.unwrap_or(&s.ps)),
                };
                v.seat = seat_now.map(|s| s.0);
                v
            })
        });
        if let Some(ps) = &view_ps
            && let Some(models) = view.sync_rig(self.fs, net.configstrings(), ps)
        {
            r.set_viewmodel(self.fs, &models);
            *self.viewmodel = models;
        }
        // Ahead of the events and the view (`CG_TransitionPlayerState`), stamped with `cg.snap`'s
        // time (hud doc "Damage direction").
        if let (Some(hud), Some(newest)) = (&mut self.hud, net.snapshots().newest()) {
            let own = pmove::predict::on_foot(pm_type) && predicted.is_some();
            let cg_snap = drawn.map_or(newest, |d| d.a);
            let now = drawn.map_or(0, |d| d.now);
            let spawn = |s: &net::snapshot::Snapshot| {
                (s.ps.get(p, PsField::ClientNum), s.ps.arrays.stats[5])
            };
            // Of a followed player each snapshot's hit, but for those his spawn cleared.
            for s in (walked.current.iter()).filter(|s| !own && spawn(s) == spawn(newest)) {
                hud.feed_damage(p, &s.ps, now, s.server_time.raw());
            }
            let fed = if own { newest } else { cg_snap };
            hud.feed_damage(p, &fed.ps, now, cg_snap.server_time.raw());
        }
        // Before the view: a quake or a landing moves the frame it arrives on (cgame 0x30033c14,
        // 0x30033d9b).
        prof.next(frame_prof::Stage::Events);
        let mut evs = Vec::new();
        if net.snapshots().newest().is_some() {
            let own = ps_client == client_num && !demo;
            evs = play::events::frame_events(
                predicted_events,
                events,
                walked,
                p,
                (!demo).then_some(client_num),
                own && pmove::predict::predictable(pm_type),
                predicted.as_ref().map(|v| &v.pred),
                ps_client,
            );
            if let Some(ps) = &view_ps {
                for _ in 0..play::events::view_kicks(&evs, ps_client) {
                    view.fire(weapons, ps);
                }
            }
            let fall = predictor.fall_heights;
            for ev in &evs {
                let Some(now) = drawn.map(|d| d.now) else {
                    break;
                };
                // At the event body's drawn origin; ours
                // is never in `entity_pos`.
                let body = entity_pos
                    .get(&ev.entity_num)
                    .copied()
                    .unwrap_or(Vec3::from(ev.pos));
                if let Some(q) = play::quake::from_event(p, ev, body) {
                    view.start_quake(q, now);
                }
                if ev.client_num == ps_client
                    && let Some(c) = play::view::land_change(ev.event, ev.parm, fall)
                {
                    view.land(c, now);
                }
            }
        }
        (seat_now, predicted, view_ps, evs)
    }

    /// `CG_CalcViewValues`' angles and eye: the kicks, the seat, the gun, the quake and the shellshock.
    #[expect(clippy::too_many_arguments)]
    fn view(
        &mut self,
        tick: &Tick,
        viewer: Viewer,
        prof: &mut frame_prof::Span,
        r: &mut Renderer,
        net: &net::NetClient<net::UdpTransport>,
        cam: &mut FlyCamera,
        input: &mut Box<play::input::PlayInput>,
        view: &mut Box<play::view::OnlineView>,
        join: &mut Box<play::join::Join>,
        world: &mut collision::CollisionWorld,
        weapons: &[Option<weapon::WeaponDef>],
        scene: &mut entities::EntityScene,
        seat_turn: &mut play::seat::FourWheelTurn,
        gunner_sway: &mut play::seat::GunnerSway,
        turret_sway: &mut play::seat::GunnerSway,
        seat_frac: &mut f32,
        entity_pos: &HashMap<u32, Vec3>,
        vehicle_angles: &HashMap<u32, [f32; 3]>,
        turret_eye: Option<crate::turret::TurretEye>,
        view_lean: f32,
        feet: Option<Vec3>,
        lerped: Option<&net::msg::PlayerState>,
        intermission_roll: f32,
        death: Option<([f32; 3], f32)>,
        seat_now: Option<Seated>,
        predicted: &Option<play::predict::PredictedView>,
        view_ps: &Option<play::view::ViewPs>,
    ) -> (f32, bool, play::shock::ShockFrame) {
        let Tick { dt, .. } = *tick;
        let Viewer {
            drawn,
            p,
            pm_type,
            snapshot_view,
            ..
        } = viewer;
        let render_time = drawn.map(|d| d.now);
        let newest = net.snapshots().newest();
        let delta = match &predicted {
            Some(v) => v.delta_angles,
            None => newest.map_or([0; 3], |s| PsField::DELTA_ANGLES.map(|f| s.ps.get(p, f))),
        };
        // The mounted gunner sways as this gun does.
        let thompson = || {
            let index = weapon_table::index_of(net.configstring(7), "thompson_mp")?;
            weapons.get(index)?.as_ref()
        };
        prof.next(frame_prof::Stage::Vm);
        let ps_eye = cam.pos;
        view.step_recoil(weapons, view_ps.as_ref(), render_time);
        // Next frame's cmds carry this kick, as
        // `CL_FinishMove` reads last frame's syscall 0x56.
        input.kick = view.view_kick();
        // The kick's roll is in the predicted `viewangles[2]`. The intermission arm takes the
        // snapshot's and returns before the seat and the gun (uo cgame 0x30041a75).
        let intermission = pm_type == 5;
        let mut view_roll = intermission_roll;
        if !snapshot_view {
            (cam.yaw, cam.pitch, view_roll) = own_view(input.cmd_angles(), delta);
        }
        let first_person = view_ps.as_ref().filter(|_| pm_type != 5);
        if let Some(ps) = first_person {
            cam.pos = ps.bipod_eye(weapons, cam.pos, world);
        }
        if let Some(hud) = &mut self.hud {
            // A 1.5 server sets the bob's amplitudes (cod15-movement.md 6).
            hud.bob = if pmove::MoveRules::for_protocol(p).v15() {
                pmove::BobCvars::from_cvars(|c| join.cvars.get(c, net.configstrings(), self.shell))
            } else {
                pmove::BobCvars::default()
            };
        }
        // `CG_OffsetFirstPersonView` (cgame 0x30032b58) first adds the damage kick, the sight's bob
        // and the walk's. A UO seat's view skips it (0x30041cb8).
        let mut damage_kick = [0.0; 3];
        if pm_type != 5
            && seat_now.is_none()
            && let (Some(hud), Some(s)) = (&mut self.hud, newest)
        {
            let own = pmove::predict::on_foot(pm_type);
            let replay = predicted.as_ref().filter(|_| own).map(|v| &v.pred);
            let ps = lerped.filter(|_| replay.is_none()).unwrap_or(&s.ps);
            let [kp, ky, kr] = hud.view_kick(p, ps, replay, render_time.unwrap_or(0), weapons);
            damage_kick = [kp, ky, kr];
            cam.pitch -= kp.to_radians();
            cam.yaw += ky.to_radians();
            view_roll += kr.to_radians();
            let kicked = [
                -cam.pitch.to_degrees(),
                cam.yaw.to_degrees(),
                view_roll.to_degrees(),
            ];
            cam.pos += hud.eye_bob(p, ps, replay, render_time.unwrap_or(0), kicked);
        }
        // The landing's dip (0x30032ca1), then `AddLeanToPosition` (cgame 0x30032dda): a lean moves
        // the eye and rolls nothing.
        if pm_type != 5
            && let Some(now) = render_time
        {
            cam.pos.z += view.land_dip(now);
        }
        cam.pos =
            pmove::aim::add_lean(cam.pos, cam.yaw, view_lean, vcod_common::patch::Arith::Msvc);
        if pm_type != 5
            && let Some(at) = feet
        {
            cam.pos.z = cam.pos.z.max(at.z + 8.0);
        }
        // In a vehicle seat `CG_VehicleView` (uo cgame
        // 0x30040810) replaces the first-person offsets.
        if let Some((seat, num, vang)) = seat_now.filter(|_| !intermission) {
            let newest_ps = &newest.expect("seated").ps;
            let frac = predicted.as_ref().map_or_else(
                || newest_ps.get_f32(p, PsField::FWeaponPosFrac),
                |v| v.pred.ps.weapon_pos_frac,
            );
            *seat_frac = frac;
            // A followed rider's view is the snapshot's.
            let wire_view = |input: &play::input::PlayInput| {
                let (y, pt) = if snapshot_view {
                    (cam.yaw, cam.pitch)
                } else {
                    let (y, pt, _) = own_view_at(input.cmd_angles(), delta, SEAT_PITCH_CLAMP);
                    (y, pt)
                };
                [-pt.to_degrees(), y.to_degrees(), 0.0]
            };
            let mut tag = |name: &str| scene.tag_pose(self.fs, num, name);
            // 0x30040580: a four-wheel turns its riders by
            // the vehicle's `lerpAngles` (0x3004060f).
            let drawn_angles = vehicle_angles.get(&num).copied().unwrap_or(vang);
            let mut seat_roll = 0.0;
            if seat.class == play::seat::CLASS_FOUR_WHEEL
                && seat.pos != 2
                && !seat.own_weapon()
                && newest_ps.get(p, PsField::Weapon) != 0
            {
                seat_roll = play::seat::seat_roll(wire_view(input), drawn_angles);
                if snapshot_view {
                    seat_turn.reset();
                } else if let Some(v) = seat_turn.step(
                    wire_view(input),
                    drawn_angles,
                    frac != 0.0,
                    newest_ps.get(p, PsField::EFlags) & net::flags::EF_HULL_VIEW_V22 != 0,
                ) {
                    input.set_view(v, delta);
                }
            } else {
                seat_turn.reset();
            }
            let origin = entity_pos.get(&num).copied().unwrap_or(cam.pos);
            // coduo-vehicles.md 5.
            let mut gunner = play::seat::GunnerEye::default();
            if seat.pos == 2
                && let Some(Drawn { now, a, .. }) = drawn
            {
                gunner.time_ms = now;
                if let Some(def) = thompson() {
                    gunner.sway = gunner_sway.step(frac, def, wire_view(input), now);
                }
                let movetype =
                    (a.entities.get(&num)).map_or(0, |e| e.get(p, EsField::AnimMovetype));
                if play::seat::gunner_shakes(a.ps.get(p, PsField::EFlags), movetype) {
                    gunner.shake = Some(play::seat::shake_phase(now));
                }
            }
            if let Some(sc) =
                play::seat::camera(seat, wire_view(input), frac, origin, gunner, &mut tag)
            {
                if !snapshot_view {
                    if let Some(v) = sc.snap {
                        input.set_view(v, delta);
                    }
                    (cam.yaw, cam.pitch, _) =
                        own_view_at(input.cmd_angles(), delta, SEAT_PITCH_CLAMP);
                }
                // A four-wheel's first person (`fWeaponPosFrac` 0) draws the
                // predicted roll; its chase camera zeroes it (0x30040dc0).
                view_roll = if frac == 0.0 {
                    seat_roll.to_radians()
                } else {
                    0.0
                };
                if let Some([pitch, roll]) = sc.gun_pitch_roll {
                    cam.pitch = -pitch.to_radians();
                    view_roll = roll.to_radians();
                }
                cam.yaw += sc.yaw_shake.to_radians();
                let half = Vec3::splat(8.0);
                cam.pos = play::seat::clip(&sc, &mut |a, b, mask| {
                    let t = world.move_trace(a, b, -half, half, mask);
                    (t.fraction, t.endpos, t.startsolid)
                });
            }
        } else {
            seat_turn.reset();
        }
        // On a mounted gun the view rides its `tag_player` and barrel, not the cmd's angles
        // (cod11-turrets.md section 14; 1.5 cgame 0x300348c0, uo 0x30041550).
        if let Some(eye) = turret_eye
            .filter(|_| !intermission)
            .map(|e| e.kicked(damage_kick))
        {
            cam.pos = eye.pos;
            (cam.yaw, cam.pitch) = eye.view();
            view_roll = eye.angles[2].to_radians();
            if !snapshot_view && let Some([pt, y]) = eye.snap {
                // The cmd adds the kick back on.
                input.set_view([pt - input.kick[0], y - input.kick[1]], delta);
            }
            if let (Some(axis), Some(v), Some(now)) = (eye.axis, &view_ps, render_time)
                && let Some(def) = thompson()
            {
                let o = turret_sway.step(v.ads_frac, def, scene.view.unwrap_or(eye.angles), now);
                cam.pos += turret::sway_offset(axis, o);
            }
        }
        if let Some((angles, yaw)) = death {
            let (mins, maxs) = third_person::BOX;
            let mask = collision::CONTENTS_SOLID | collision::CONTENTS_GLASS;
            let trace = |a, b| world.move_trace(a, b, mins, maxs, mask).fraction;
            let (view, range) = (Vec3::from(angles), third_person::RANGE);
            let (at, angles) = third_person::camera(ps_eye, view, Some(yaw), range, 0.0, &trace);
            let [pitch, yaw, roll] = angles.to_array().map(f32::to_radians);
            cam.pos = at;
            (cam.pitch, cam.yaw, view_roll) = (-pitch, yaw, roll);
        }
        let above_water = play::view::above_water(p, pm_type, cam.pos, world);
        cam.pos = above_water.unwrap_or(cam.pos);
        let in_water = world.point_contents(cam.pos) & collision::CONTENTS_WATER != 0;
        // uo cgame 0x30042620; 1.1 (0x30033dff) and 1.5 draw the gun there too.
        view.submerged = p.is_uo() && (above_water.is_some() || in_water);
        // The quake shakes whatever view that left
        // (cgame 0x30033da9, after `CG_CalcViewValues`).
        if let Some(now) = render_time {
            let ([sp, sy, sr], jitter) = view.shake(now, cam.pos, p.is_uo());
            cam.pos += jitter;
            cam.pitch -= sp.to_radians();
            cam.yaw += sy.to_radians();
            view_roll += sr.to_radians();
        }
        // The shellshock off `cg.snap`'s playerstate (cgame 0x3002f7d0, 0x3002e900); its kick turns
        // the view after the quake (0x30033dbd).
        let shock = match drawn {
            Some(Drawn { now, snap_ps, .. }) => {
                if let Some(args) = view.shock_command.take() {
                    let args: Vec<&str> = args.iter().map(String::as_str).collect();
                    if let Err(e) = view.shock.command(self.fs, &args, now) {
                        console::log::print(&e);
                    }
                }
                let f = |n: PsField| snap_ps.get(p, n);
                let fields = (
                    f(PsField::ShellshockIndex),
                    f(PsField::ShellshockTime),
                    f(PsField::ShellshockDuration),
                );
                let cs = net.configstrings();
                view.shock.frame(
                    self.fs,
                    |i| {
                        p.cs.slot(net::protocol::CsRange::ShellShock, i)
                            .and_then(|k| cs.get(k))
                            .map(String::as_str)
                    },
                    fields,
                    now,
                )
            }
            None => play::shock::ShockFrame::rest(),
        };
        if shock.kick != [0.0; 2] {
            let pitch;
            [pitch, cam.yaw, view_roll] = play::shock::kicked_angles(
                [
                    -cam.pitch.to_degrees(),
                    cam.yaw.to_degrees(),
                    view_roll.to_degrees(),
                ],
                shock.kick,
            )
            .map(f32::to_radians);
            cam.pitch = -pitch;
        }
        // After the water's test, as the gun's draw does it.
        if let Some(ps) = first_person.filter(|_| death.is_none()) {
            cam.pos -= camera::basis(cam.yaw, cam.pitch).0 * ps.bipod_back(weapons);
        }
        input.shellshock = shock.slowed;
        if let Some(hud) = &mut self.hud {
            hud.drawn_view = Some([
                -cam.pitch.to_degrees(),
                cam.yaw.to_degrees(),
                view_roll.to_degrees(),
            ]);
        }
        input
            .turn_cap
            .set(dt * 1000.0, [shock.mouse.max_pitch, shock.mouse.max_yaw]);
        self.audio.set_shellshock(self.fs, &shock.sound);
        let now = tick.local_ms as i32;
        let trail = |decay_ms| crate::screen_blend::Trail { decay_ms, now };
        r.set_screen_blend(shock.blend_ms.map(trail));
        (view_roll, in_water, shock)
    }

    /// The view weapon and the frame's fov.
    #[expect(clippy::too_many_arguments)]
    fn gun(
        &mut self,
        tick: &Tick,
        viewer: Viewer,
        vm: &mut Option<renderer::VmDraw>,
        net: &net::NetClient<net::UdpTransport>,
        cam: &mut FlyCamera,
        view: &mut Box<play::view::OnlineView>,
        weapons: &[Option<weapon::WeaponDef>],
        lerped: Option<&net::msg::PlayerState>,
        predicted: &Option<play::predict::PredictedView>,
        view_ps: &Option<play::view::ViewPs>,
        view_roll: f32,
        shock: play::shock::ShockFrame,
    ) -> (bool, f32) {
        let Tick {
            dt,
            aspect,
            widescreen,
            ..
        } = *tick;
        let Viewer {
            drawn,
            p,
            client_num,
            ps_client,
            pm_type,
            ..
        } = viewer;
        // `0x300371f0` poses the view weapon off the finished view; the gun's aim steps once for it
        // and the scope (combat doc 17.4).
        let local_player = ps_client == client_num && pmove::predict::on_foot(pm_type);
        if let Some(hud) = &mut self.hud {
            hud.set_shock(&shock);
        }
        let gun = match (&mut self.hud, net.snapshots().newest()) {
            (Some(hud), Some(s)) => {
                let replay = predicted.as_ref().filter(|_| local_player).map(|v| &v.pred);
                // A follower's gun sways off the target's lerped view.
                let ps = lerped.filter(|_| replay.is_none()).unwrap_or(&s.ps);
                let time = drawn.map_or((0, false), |d| (d.now, d.held));
                hud.step_gun(p, ps, replay, time, weapons, view.gun_kick())
            }
            _ => None,
        };
        let world_up = {
            let [f, l, u] = pmove::aim::angles_to_axis_msvc([
                -cam.pitch.to_degrees(),
                cam.yaw.to_degrees(),
                view_roll.to_degrees(),
            ]);
            Vec3::new(f[2], l[2], u[2])
        };
        let cg_fov = cg_fov(self.shell);
        view.draw_gun = play::view::DrawGun::from_cvar(self.shell.cvar_i32("cg_drawGun"));
        view.intermission = pm_type == net::flags::PM_INTERMISSION;
        let (mut vm_draw, fov) = view.frame(
            cg_fov,
            weapons,
            view_ps.as_ref(),
            f64::from(dt) * 1000.0,
            gun,
            shock.kick,
            world_up,
        );
        // `0x30033e97`: the shellshock's sensitivity
        // scale rides the zoom's, on the 4:3 fovs.
        *self.look_zoom = (
            fov / cg_fov * shock.mouse.sensitivity,
            view_ps.as_ref().is_some_and(|v| v.mounted),
        );
        let fov = camera::view_fov_x(fov, aspect, widescreen);
        if let Some(d) = &mut vm_draw {
            d.fov_x = fov;
        }
        *vm = vm_draw;
        (local_player, fov)
    }

    /// The bodies whose tags this frame reads in view or not: those its events start on, a live
    /// flash rides, a fire loop sounds from or a flame leaves.
    fn tagged_bodies(
        &self,
        p: &net::protocol::Cod1Wire,
        newest: &net::snapshot::Snapshot,
        weapons: &[Option<weapon::WeaponDef>],
        evs: &[net::events::GameEvent],
    ) -> HashSet<u32> {
        (evs.iter())
            .flat_map(|ev| [ev.entity_num, ev.other_entity_num])
            .chain(self.fx.muzzle_bolts())
            .chain(self.audio.fire_loop_bodies())
            .chain(fx::flame::burning(p, newest, weapons))
            .collect()
    }

    /// The listener and the muzzles, then the effects that ride a tag or an entity.
    #[expect(clippy::too_many_arguments)]
    fn tagged_fx(
        &mut self,
        tick: &Tick,
        viewer: Viewer,
        prof: &mut frame_prof::Span,
        net: &net::NetClient<net::UdpTransport>,
        cam: &mut FlyCamera,
        view: &mut Box<play::view::OnlineView>,
        world: &mut collision::CollisionWorld,
        weapons: &[Option<weapon::WeaponDef>],
        scene: &mut entities::EntityScene,
        looped_fx: &mut fx::looped::LoopedFx,
        missile_trails: &mut fx::missile_trails::MissileTrails,
        vehicle_trails: &mut fx::vehicle_trails::VehicleTrails,
        walked: &play::walk::Walked,
        built: &mut entities::BuiltScene,
        view_roll: f32,
    ) -> (Vec3, Vec3, Vec3, Instant) {
        let time = tick.time;
        let Viewer {
            drawn,
            p,
            ps_client,
            skip_num,
            ..
        } = viewer;
        let (cam_forward, cam_right, cam_up) = camera::basis(cam.yaw, cam.pitch);
        // The ridden body is `skip_num`, never in `entity_pos`,
        // so the listener is told which entity rides the camera.
        self.audio.set_listener(
            cam.pos,
            cam_forward,
            cam_right,
            cam_up,
            audio::cues::ps_entity(ps_client),
        );

        // The view weapon's tags turn with the whole view, its roll too:
        // the viewmodel refEntity's axis (cgame 0x3020cbb8) poses them.
        let gun_basis = {
            let [f, l, u] = pmove::aim::angles_to_axis_msvc([
                -cam.pitch.to_degrees(),
                cam.yaw.to_degrees(),
                view_roll.to_degrees(),
            ]);
            (Vec3::from(f), -Vec3::from(l), Vec3::from(u))
        };
        let muzzle = view
            .muzzle(cam.pos, gun_basis)
            .unwrap_or_else(|| view_muzzle(cam.pos, cam_forward, cam_right, cam_up));
        // Under a scope and in water our own shots draw no flash: with
        // no muzzle the fire event resolves to nothing.
        if !view.scoped() && !view.submerged {
            built.muzzles.insert(u32::MAX, muzzle);
        }
        // Bullet hits name the shooter in `other_entity_num`, and the ridden body is not in the
        // muzzle map: it needs a muzzle too, for the whizby.
        if let Ok(num) = u32::try_from(skip_num) {
            built.muzzles.insert(num, muzzle);
        }
        // The ridden body's cases leave the viewmodel's
        // `tag_brass` (`CG_EjectBrass`, cgame 0x30038a30).
        if let Some(tag) = view.brass(cam.pos, gun_basis) {
            self.fx.set_view_brass(tag.0);
            built.brass.insert(u32::MAX, tag);
            if let Ok(num) = u32::try_from(skip_num) {
                built.brass.insert(num, tag);
            }
        }

        let fx_t0 = Instant::now();
        prof.next(frame_prof::Stage::Fx);
        self.fx.set_view(cam.pos);
        self.fx.set_bolts(&built.muzzles);
        // The `playFxOnTag` tags a live effect rides, as drawn (CoDMP.exe 0x49e8d0).
        let tag_poses = self
            .fx
            .tag_bolts()
            .into_iter()
            .filter_map(|b| {
                let tag = fx::registry::bolt_tag(net.configstrings(), &p.cs, b.slot)?;
                Some((b, scene.tag_pose(self.fs, b.entity, tag)?))
            })
            .collect();
        self.fx.set_tag_bolts(&tag_poses);
        // UO's wheel dust (uo cgame 0x30020540): the world under each wheel, then every other
        // vehicle's collmap where drawn.
        fx::vehicle_trails::place_collmaps(world, &built.vehicle_wheels);
        let trails = vehicle_trails.frame(
            self.shell.cvar_bool("cg_vehicletrails"),
            &built.vehicle_wheels,
            |n, a, b| {
                let t = fx::vehicle_trails::wheel_trace(world, n, a, b);
                (t.fraction < 1.0).then_some(t.surface_flags)
            },
        );
        for play in trails {
            let sounds = self.fx.spawn(self.fs, play.path, play.at, time);
            self.audio.play_fx(self.fs, sounds);
        }
        // `ET_FX` (`CG_FX`, cgame 0x3001cf20) and the missiles off the snapshot whose
        // entities are drawn, `cg.nextSnap`, on the drawn server time.
        if let Some(Drawn { now, b, .. }) = drawn {
            for play in looped_fx.frame(b, p, now, cam.pos, net.configstrings()) {
                let sounds = self
                    .fx
                    .spawn_marked(self.fs, &play.path, play.at, None, time, true);
                self.audio.play_fx(self.fs, sounds);
            }
            let slot = fx::registry::BOLT_MISSILE;
            let tag = fx::registry::bolt_tag(&[], &p.cs, slot).expect("a fixed tag");
            let trails = missile_trails.frame(b, &walked.next, p, weapons, |n| {
                scene.tag_pose(self.fs, n, tag)
            });
            for (entity, path, pose) in trails {
                let bolt = fx::sim::TagBolt { entity, slot };
                let from = scene.drawn_origin(entity);
                let sounds = self.fx.spawn_on_tag_from(
                    self.fs,
                    &path,
                    bolt,
                    pose,
                    time,
                    from,
                    fx::sim::Parent::default(),
                );
                self.audio.play_fx(self.fs, sounds);
            }
        }
        (cam_forward, cam_right, cam_up, fx_t0)
    }

    #[expect(clippy::too_many_arguments)]
    fn events(
        &mut self,
        tick: &Tick,
        viewer: Viewer,
        vm: &Option<renderer::VmDraw>,
        net: &net::NetClient<net::UdpTransport>,
        cam: &mut FlyCamera,
        input: &mut Box<play::input::PlayInput>,
        world: &mut collision::CollisionWorld,
        weapons: &Vec<Option<weapon::WeaponDef>>,
        scene: &mut entities::EntityScene,
        built: &entities::BuiltScene,
        predicted: &Option<play::predict::PredictedView>,
        evs: Vec<net::events::GameEvent>,
        local_player: bool,
        newest: Option<&net::snapshot::Snapshot>,
        hud_frame: &hud::HudFrame,
    ) {
        let Tick {
            dt,
            time,
            blood,
            eject_brass,
            ..
        } = *tick;
        let Viewer {
            p,
            client_num,
            ps_client,
            ..
        } = viewer;
        let uo = p.is_uo();
        self.fx.set_uo_rules(fx::sim::UoRules {
            peaks: uo,
            min_length: uo,
            night: uo
                && net::info_value_for_key(net.configstring(1), "sv_night")
                    .is_some_and(|v| vcod_common::text::atoi(v) != 0),
            late_fade: uo,
            even_from_min: uo,
            brakes: uo,
        });
        // The events run before the effects' clock takes the frame's time (trap 0xea).
        let last_time = time - f64::from(dt);
        if let Some(newest) = newest.filter(|_| !evs.is_empty()) {
            let ctx = fx::registry::ResolveCtx {
                brass: &built.brass,
                weapons: weapons.as_slice(),
                eject_brass,
                configstrings: net.configstrings(),
                cs: &p.cs,
                blood,
                muzzles: &built.muzzles,
                shot_fallbacks: &built.shot_fallbacks,
                view_flash: fx::registry::view_flash(p, newest, vm.is_some()),
                view_body: fx::registry::view_body(newest.ps.get(p, PsField::PmFlags), ps_client),
            };
            // A client-traced round's hit joins the queue after its fire event, with the tracer's
            // tag as its muzzle.
            let mut evs: std::collections::VecDeque<_> =
                evs.into_iter().map(|e| (e, None)).collect();
            let bodies = play::predict::solid_bodies(
                p,
                &newest.entities,
                client_num as u32,
                &built.entity_pos,
            );
            let round_trace = |s: Vec3, e: Vec3, skip: u32| {
                let w = MoveWorld::new(world, &bodies, skip);
                let t = w.cg_trace(
                    s,
                    e,
                    Vec3::ZERO,
                    Vec3::ZERO,
                    vcod_common::contents::cod1::MASK_SHOT,
                );
                fx::client_bullet::RoundTrace {
                    fraction: t.fraction,
                    endpos: t.endpos,
                    normal: t.normal,
                    surface_flags: t.surface_flags,
                    entity: w.entity_num(&t),
                }
            };
            // The second trace stops only on a
            // vehicle; the coaxial's passes its own.
            let vehicle_trace = |s: Vec3, e: Vec3, skip: Option<u32>| {
                let own = skip.map(collision::Pusher::Copy);
                let t = world.point_trace_except(
                    s,
                    e,
                    fx::client_bullet::MASK_VEHICLE_SHOT,
                    false,
                    own,
                );
                let entity = world.entity_num(&t);
                newest
                    .entities
                    .get(&entity)
                    .is_some_and(|v| v.get(p, EsField::EType) == net::flags::ET_VEHICLE_V22)
                    .then_some(fx::client_bullet::RoundTrace {
                        fraction: t.fraction,
                        endpos: t.endpos,
                        normal: t.normal,
                        surface_flags: t.surface_flags,
                        entity,
                    })
            };
            let view = fx::client_bullet::View {
                origin: cam.pos,
                angles: [0, 1, 2].map(|i| newest.ps.get_f32(p, PsField::VIEWANGLES[i])),
            };
            while let Some((ev, round_muzzle)) = evs.pop_front() {
                let ctx = match &round_muzzle {
                    Some(m) => fx::registry::ResolveCtx { muzzles: m, ..ctx },
                    None => fx::registry::ResolveCtx { ..ctx },
                };
                let muzzles = ctx.muzzles;
                if let Some(round) = fx::registry::client_round(&ev, &ctx)
                    && let Some(pose) = scene.tag_pose(self.fs, round.entity, round.tag)
                {
                    let def = fx::registry::weapon_at(weapons, round.weapon);
                    match self.client_bullets.fire(
                        time.to_bits(),
                        &round,
                        def,
                        &pose,
                        Some(view),
                        &round_trace,
                        &vehicle_trace,
                    ) {
                        Some(fx::client_bullet::Outcome::Hit {
                            pos,
                            normal,
                            reflect,
                            surf_type,
                        }) => {
                            // No tag, no tracer (0x30048b60).
                            let tracer: HashMap<u32, fx::sim::TagPose> = scene
                                .tag_pose(self.fs, round.entity, round.tracer_tag)
                                .map(|t| (round.entity, t))
                                .into_iter()
                                .collect();
                            evs.push_front((
                                fx::client_bullet::hit_event(
                                    &round, pos, normal, reflect, surf_type,
                                ),
                                Some(tracer),
                            ));
                        }
                        Some(fx::client_bullet::Outcome::Miss { start, end }) => {
                            let heavy = def.is_some_and(fx::registry::heavy_round);
                            self.fx
                                .spawn_tracer((start, end), false, (heavy, true), time, dt);
                        }
                        None => {}
                    }
                }
                if let Some(hud) = &mut self.hud {
                    hud.on_game_event(&ev, hud_frame);
                }
                if let Some(s) = play::events::forced_stance(
                    &ev,
                    client_num,
                    // Retail's `+prone` / `+movedown`
                    // set it 1 while held (0x40aa60).
                    self.shell.cvar_bool("cl_stanceTemp") || input.stance_held(),
                ) {
                    input.force_stance(s);
                }
                if let Some(w) = play::events::picked_up_weapon(&ev, ctx.view_body, net.protocol())
                    && input.selected() == 0
                {
                    input.picked_up(w);
                    if let Some(hud) = &mut self.hud {
                        hud.weapon_selected();
                    }
                }
                if play::events::runs_out_of_ammo(&ev, ctx.view_body) {
                    // Off the predicted playerstate, as
                    // 0x300381b0 reads it.
                    if let Some(v) = predicted.as_ref().filter(|_| local_player) {
                        input.predict_held(&v.pred.ps, weapons);
                    }
                    if input.out_of_ammo()
                        && let Some(hud) = &mut self.hud
                    {
                        hud.weapon_selected();
                    }
                }
                self.audio.on_game_event(
                    self.fs,
                    &ev,
                    (net.configstrings(), weapons),
                    muzzles,
                    ctx.shot_fallbacks,
                );
                for r in fx::registry::resolve(&ev, &ctx) {
                    match r {
                        fx::registry::Resolved::Spawn {
                            path,
                            at,
                            nomarks,
                            bolt,
                            brass,
                            with_draw,
                        } => {
                            // `cullrange` counts from the case's last `tag_brass` or the shooter's
                            // `lerpOrigin` (syscall 0xe5).
                            let cull_from = if brass {
                                Some(self.fx.view_brass())
                            } else {
                                bolt.filter(|&n| n != u32::MAX)
                                    .and_then(|n| scene.drawn_origin(n))
                            };
                            let start = if with_draw { time } else { last_time };
                            let sounds = self.fx.spawn_marked_from(
                                self.fs,
                                &path,
                                at,
                                bolt,
                                start,
                                !nomarks,
                                cull_from,
                                fx::sim::Parent::default(),
                            );
                            self.audio.play_fx(self.fs, sounds);
                        }
                        fx::registry::Resolved::OnTag {
                            path,
                            entity,
                            tag,
                            slot,
                        } => {
                            // The playerstate ring's events are the view body's, posed undrawn.
                            let entity = match entity {
                                u32::MAX => ps_client as u32,
                                n => n,
                            };
                            // `cullrange` from its `lerpOrigin`
                            // (cgame 0x3001db80).
                            let origin = scene.drawn_origin(entity);
                            if let Some(pose) = scene.tag_pose(self.fs, entity, &tag) {
                                let bolt = fx::sim::TagBolt { entity, slot };
                                let sounds = self.fx.spawn_on_tag_from(
                                    self.fs,
                                    &path,
                                    bolt,
                                    pose,
                                    last_time,
                                    origin,
                                    fx::sim::Parent::default(),
                                );
                                self.audio.play_fx(self.fs, sounds);
                            }
                        }
                        fx::registry::Resolved::Tracer {
                            muzzle,
                            impact,
                            flesh,
                            heavy,
                            roll,
                        } => {
                            self.fx
                                .spawn_tracer((muzzle, impact), flesh, (heavy, roll), time, dt);
                        }
                        fx::registry::Resolved::Known => {}
                        fx::registry::Resolved::Unknown => {
                            let foreign = ev.event & net::event_ids::EV_FOREIGN;
                            if foreign != 0 && self.foreign_events.insert(ev.event & !foreign) {
                                log::info!(
                                    "protocol {} event {} not played",
                                    p.transport.version,
                                    ev.event & !foreign
                                );
                            }
                            log::debug!("unknown event {} parm {}", ev.event, ev.parm);
                        }
                    }
                }
            }
        }
    }

    /// The effects' shakes, the loop and blend sounds, then the effects' models.
    #[expect(clippy::too_many_arguments)]
    fn sound(
        &mut self,
        tick: &Tick,
        viewer: Viewer,
        prof: &mut frame_prof::Span,
        r: &mut Renderer,
        net: &net::NetClient<net::UdpTransport>,
        view: &mut Box<play::view::OnlineView>,
        world: &mut collision::CollisionWorld,
        weapons: &[Option<weapon::WeaponDef>],
        scene: &mut entities::EntityScene,
        last_loop_snap: &mut Option<u32>,
        instances: &mut Vec<DynamicModelInstance>,
        muzzles: &HashMap<u32, fx::sim::TagPose>,
        entity_pos: &HashMap<u32, Vec3>,
        entity_angles: &HashMap<u32, Vec3>,
        model_bounds: &[(Vec3, Vec3)],
    ) {
        let Tick { dt, time, .. } = *tick;
        let Viewer { drawn, p, .. } = viewer;
        // The effects move and draw last (trap 0xe6, cgame 0x30033980), what this frame started too.
        prof.next(frame_prof::Stage::FxStep);
        self.fx.step(dt, time, Some(&*world));
        prof.next(frame_prof::Stage::Fx);
        let chained = self.fx.spawn_chained(self.fs, time);
        self.audio.play_fx(self.fs, chained);
        // A UO effect's `CameraShake` shakes as an earthquake does (uo cgame vmMain 16,
        // 0x3002b0e0).
        for sh in self.fx.take_shakes() {
            if let Some(Drawn { now, .. }) = drawn {
                view.start_quake(
                    play::quake::Quake {
                        start_ms: 0,
                        scale: sh.scale,
                        duration_ms: sh.duration_ms,
                        radius: sh.radius,
                        origin: sh.origin,
                    },
                    now,
                );
            }
        }

        prof.next(frame_prof::Stage::Sound);
        // Reconciled once a snapshot, the one being drawn: a voice keeps its first gap to its
        // entity. One that left is absent, which stops its loop (cod11-sound-system.md 8, 9).
        if let Some(Drawn { b, .. }) = drawn
            && *last_loop_snap != Some(b.message_num)
        {
            *last_loop_snap = Some(b.message_num);
            let loops = audio::loop_sounds(p, b, entity_pos, model_bounds);
            self.audio
                .set_loop_sounds(self.fs, net.configstrings(), &loops);
            let missiles = audio::missile_sounds(p, b, entity_pos);
            self.audio
                .set_projectile_sounds(self.fs, weapons, &missiles);
        }

        // UO's sound blend entities, every frame
        // off the drawn pair (uo cgame 0x30021860).
        if let Some(Drawn { a, b, f, .. }) = drawn {
            // A blend restarts when its voice ran out.
            frame_digest::unfed(|| {
                self.audio.step_sound_blends(
                    self.fs,
                    p,
                    (a, b, f),
                    (net.configstrings(), weapons),
                    entity_pos,
                )
            });
        }

        // After the drain, so new voices get this frame's positions.
        self.audio
            .step_fire_loops(self.fs, weapons, dt * 1000.0, entity_pos, muzzles);
        self.audio.step(entity_pos, entity_angles);

        prof.next(frame_prof::Stage::Pose);
        // Without the effects' models below.
        frame_digest::models(instances);
        // After the events, so a case ejected this frame
        // draws this frame.
        for m in self.fx.models(time) {
            if let Some(model) = scene.fx_model(r, self.fs, &m.model) {
                instances.push(DynamicModelInstance::of_effect(&m, model, m.origin));
            }
        }
        frame_prof::count(frame_prof::Count::Models, instances.len());
        frame_prof::count(frame_prof::Count::Particles, self.fx.counts().0);
        r.set_dynamic_models(instances);
        prof.next(frame_prof::Stage::FxDraw);
    }

    /// UO's flame and its report, then the effects' draw; the `fdc` to send.
    #[expect(clippy::too_many_arguments)]
    fn flame(
        &mut self,
        tick: &Tick,
        viewer: Viewer,
        r: &mut Renderer,
        net: &net::NetClient<net::UdpTransport>,
        cam: &mut FlyCamera,
        input: &mut Box<play::input::PlayInput>,
        world: &mut collision::CollisionWorld,
        weapons: &[Option<weapon::WeaponDef>],
        built: &entities::BuiltScene,
        shadow_marks: &[crate::marks::MarkRequest],
        cam_forward: Vec3,
        cam_right: Vec3,
        cam_up: Vec3,
        feet: Option<Vec3>,
        fx_t0: Instant,
        newest: Option<&net::snapshot::Snapshot>,
    ) -> Option<u32> {
        let Tick { dt, time, .. } = *tick;
        let Viewer {
            drawn,
            p,
            client_num,
            ps_client,
            ..
        } = viewer;
        let render_time = drawn.map(|d| d.now);
        // `cg.snap`'s player and solid bodies (coduo-diff.md 19): the chunks clip them and the
        // report tests the player.
        let (victim, bodies) = if p.is_uo() {
            let snap = drawn.map(|d| d.a).or(newest);
            let victim = snap.and_then(|s| {
                let v = |f: [PsField; 3]| Vec3::from_array(f.map(|f| s.ps.get_f32(p, f)));
                Some(fx::flame::Victim {
                    client: u32::try_from(s.ps.get(p, PsField::ClientNum)).ok()?,
                    origin: v(PsField::ORIGIN),
                    mins: v(PsField::MINS),
                    maxs: v(PsField::MAXS),
                })
            });
            let bodies = snap
                .zip(victim)
                .map(|(s, v)| {
                    play::predict::solid_bodies(p, &s.entities, v.client, &built.entity_pos)
                })
                .unwrap_or_default();
            (victim, bodies)
        } else {
            (None, Vec::new())
        };
        // UO's flamethrower streams off each firing
        // body's `tag_flash` (fx::flame).
        let nozzles = newest
            .map(|s| {
                let bodies = (&built.entity_pos, &built.entity_angles);
                // The eye without its lean (0x30024481).
                let eye = feet.map_or(cam.pos, |at| at.with_z(cam.pos.z));
                let view = [eye, cam_forward, cam_up];
                fx::flame::nozzles(p, s, ps_client, weapons, &built.muzzles, bodies, view)
            })
            .unwrap_or_default();
        if !nozzles.is_empty() || !self.flame.is_empty() {
            let sounds = self.flame.step(
                time * 1000.0,
                dt * 1000.0,
                &nozzles,
                cam.pos,
                Some(&fx::flame::ChunkWorld {
                    world,
                    bodies: &bodies,
                    local: victim,
                    max_clients: fx::flame::max_clients(net.configstring(0)),
                }),
            );
            for s in sounds {
                use audio::cues::Cue;
                use fx::flame::FlameSound;
                match s {
                    FlameSound::Start { owner, pos } => {
                        self.audio
                            .play(self.fs, Cue::on("flamethrower_start", owner, pos));
                    }
                    FlameSound::Fire { owner, pos } => {
                        self.audio.hold(self.fs, owner, "flamethrower_fire", pos)
                    }
                    FlameSound::Stop { owner, pos } => {
                        self.audio.release(owner);
                        self.audio
                            .play(self.fs, Cue::on("flamethrower_cooldown", owner, pos));
                    }
                }
            }
        }
        // UO's flame report on `cg.snap`'s player.
        let mut fdc = None;
        if p.is_uo() {
            let flame_trace = |s: Vec3, e: Vec3| {
                let w = MoveWorld::new(world, &bodies, u32::MAX);
                let t = w.cg_trace(
                    s,
                    e,
                    Vec3::ZERO,
                    Vec3::ZERO,
                    vcod_common::contents::cod1::MASK_SHOT,
                );
                (t.fraction, w.entity_num(&t))
            };
            let report = self.flame.report(
                time * 1000.0,
                victim,
                net.flood_window_open(),
                Some(&flame_trace),
            );
            input.in_flame = report.in_flame;
            fdc = report.fdc;
        }
        // The cgame halves the flame's colour under `r_fullscreen` and `r_overbrightbits`, which
        // vcod's renderer takes at retail's default 1 (coduo-diff.md 19.3.5).
        let view = fx::flame::SpriteView {
            eye: cam.pos,
            forward: cam_forward,
        };
        let halve = self.shell.cvar_bool("r_fullscreen");
        let mut fx_quads = self.flame.quads(time * 1000.0, &view, halve);
        if let Some(newest) = newest {
            fx_quads.extend(head_icon::quads(
                &head_icon::Scene {
                    protocol: p,
                    entities: &newest.entities,
                    clients: &newest.clients,
                    configstrings: net.configstrings(),
                    viewer: ps_client,
                    own: client_num,
                    eye: cam.pos,
                    heads: &built.heads,
                    entity_pos: &built.entity_pos,
                    riding: (newest.ps.get(p, PsField::EFlags) & net::flags::EF_IN_VEHICLE_V22
                        != 0)
                        .then(|| u32::try_from(newest.ps.get(p, PsField::ViewlockedEntNum)).ok())
                        .flatten(),
                    voice: &|num| self.quick_chat.sprite(num, time),
                    time: render_time.unwrap_or(0),
                },
                cam_right,
                cam_up,
            ));
        }
        fx::sim::sort_back_to_front(&mut fx_quads, cam.pos);
        fx_quads.extend(
            self.fx
                .quads_in_slot_order(cam.pos, cam_right, cam_up, time),
        );
        let shader_time = shader_clock(net, render_time, time);
        r.set_fx_quads(self.fs, fx_quads, shader_time);
        r.set_marks(
            self.fs,
            &self.fx.take_marks(time),
            shadow_marks,
            time,
            self.shell.cvar_bool("cg_marks"),
        );
        r.set_fx_lights(&self.fx.lights(cam.pos, time));
        r.set_fog(
            net::FogParams::parse(net.configstring(net.protocol().cs.fog)),
            shader_time as f32,
        );
        *self.fx_ms = fx_t0.elapsed().as_secs_f32() * 1000.0;
        fdc
    }
}
