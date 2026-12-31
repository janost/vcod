//! CoD4's live draw path as a joined session hands it over, the view weapon and
//! a body through `Renderer::set_viewmodel` and `set_dynamic_models`. Needs
//! `COD4_DIR` and an adapter with BC textures.

use super::frame_rig::diff;
use super::*;
use crate::cod4_viewmodel::{Cod4View, ViewPs};
use glam::Vec3;

const SIZE: (u32, u32) = (640, 384);
/// 4x MSAA, `r_aaSamples` 2-16's path (its CoD4 default is 1), so the
/// tests cover the resolve and the multisampled copies.
const SAMPLES: u32 = 4;
/// A sunny spot on mp_crash.
const SUNNY: Vec3 = Vec3::new(246.0, -224.0, 192.0);
/// A spot the light grid puts out of the sun (its blocks' alpha 0).
const SHADE: Vec3 = Vec3::new(768.0, 0.0, 192.0);

struct Live {
    _slot: std::sync::MutexGuard<'static, ()>,
    r: Renderer,
    errors: pipeline_check::Errors,
    fs: Pk3Fs,
    map: crate::cod4_fly::Cod4Map,
}

fn live(map: &str, weapons: &[&str], models: &[&str]) -> Option<Live> {
    live_with(map, weapons, models, TextureSettings::default())
}

/// [`live`] with the images loaded under `textures`, as after a `vid_restart`
/// or `r_applyPicmip`.
fn live_with(
    map: &str,
    weapons: &[&str],
    models: &[&str],
    textures: TextureSettings,
) -> Option<Live> {
    let install = vcod_cod4::testing::cod4_install()?;
    let _slot = pipeline_check::live_session_slot()?;
    let dir = install.root().to_path_buf();
    let fs = crate::cod4_fly::open_fs(&(&dir).into(), None, None).unwrap();
    let (mut r, errors) = Renderer::headless_sized(&fs, false, SAMPLES, SIZE)?;
    r.textures = textures;
    r.set_texture_filter(textures.filter);
    r.set_gamma(1.0, crate::gamma::overbright_bits(fs.game(), false, true));
    let ents = crate::cod4_fly::EntityAssets {
        models: models.iter().map(|s| s.to_string()).collect(),
        weapons: weapons.iter().map(|s| s.to_string()).collect(),
    };
    let map = crate::cod4_fly::load(&(&dir).into(), None, map, &ents).unwrap();
    r.set_material_lib(map.materials.clone());
    r.load_world(&map.bsp, &fs).unwrap();
    // the map's vision set, as `cod4_client::look_frame` hands it over
    r.set_level_look(Some(map.level.look.at(1000, false, Default::default())));
    Some(Live {
        _slot,
        r,
        errors,
        fs,
        map,
    })
}

/// One frame from `eye` along `yaw` and `pitch` (degrees, pitch up
/// positive), at `time` seconds;
/// the frame's BGRA bytes, written as `<name>.tga` under `VCOD_C4_SHOTS`.
fn shot(
    l: &mut Live,
    (eye, yaw, pitch): (Vec3, f32, f32),
    time: f32,
    vm: Option<VmDraw>,
    name: &str,
) -> Vec<u8> {
    let fov = 80.0;
    let (yaw, pitch) = (yaw.to_radians(), pitch.to_radians());
    let frame = Frame::new(eye, (yaw, pitch), fov, l.r.aspect(), f64::from(time));
    l.r.render(frame, vm.map(|v| VmDraw { fov_x: fov, ..v }));
    let bgra = l.r.shot(name);
    let errors = l.errors.lock().unwrap();
    assert!(errors.is_empty(), "{name}: {errors:?}");
    bgra
}

/// The MP5 in the hands, idle, as `cod4_client::view_weapon` hands it
/// over (its models set on the renderer), lit from `light_origin`.
fn view_weapon(l: &mut Live, light_origin: Vec3) -> VmDraw {
    let list = vec!["mp5_mp".to_string()];
    let ps = ViewPs {
        pm_type: 0,
        weapon: 1,
        ammoclip: [30; 128],
        ..Default::default()
    };
    let out = Cod4View::default().frame(
        &ps,
        &list,
        None,
        &l.map.level.weapons,
        &l.map.level.models,
        0,
    );
    let frame = out.frame.expect("the MP5 draws");
    let models = frame.models.expect("its models, on the first frame");
    l.r.set_viewmodel(&l.fs, &models);
    VmDraw {
        light_origin,
        ..frame.draw
    }
}

/// cod4-world.md 3.3, cod4-front-end.md 9.2.
#[test]
fn cod4_live_gun_and_body_take_the_light_grid() {
    let body = "body_mp_usmc_assault";
    let Some(mut l) = live("mp_crash", &["mp5_mp"], &[body]) else {
        return;
    };
    let view = (SUNNY, 57.0, 0.0);
    let handle =
        l.r.upload_dynamic_model(&l.fs, &l.map.level.models[body])
            .expect("the body uploads");
    let (fwd, _, _) = crate::camera::basis(57f32.to_radians(), 0.0);
    let feet = SUNNY + fwd * 90.0 - Vec3::Z * 60.0;
    let place = |light_origin: Vec3| DynamicModelInstance {
        model: handle,
        transform: glam::Mat4::from_translation(feet)
            * glam::Mat4::from_rotation_z((57f32 + 180.0).to_radians()),
        bones: None,
        light_origin,
        shader_time: None,
        lod_scale: 0.0,
        white: false,
    };
    let mut frames = Vec::new();
    let on = Cod4Options::default();
    let dull = Cod4Options {
        specular: false,
        ..on
    };
    let unlit = Cod4Options {
        fullbright: true,
        ..on
    };
    let flat = Cod4Options {
        normal_maps: false,
        ..on
    };
    let white = Cod4Options {
        white_specular: true,
        ..on
    };
    let no_sun = Cod4Options {
        sun_light: Some(0.0),
        ..on
    };
    for (name, o, options) in [
        ("sun", SUNNY, on),
        ("shade", SHADE, on),
        ("no_specular", SUNNY, dull),
        ("fullbright", SUNNY, unlit),
        ("fullbright_shade", SHADE, unlit),
        ("no_sun", SUNNY, no_sun),
        ("flat", SUNNY, flat),
        ("white_specular", SUNNY, white),
    ] {
        l.r.cod4_options = options;
        // a film under one of the two unlit frames, which must not show
        let mut shell = crate::console::shell::Shell::cod4();
        let film = if name == "fullbright" { "1" } else { "0" };
        shell.server_set("r_filmUseTweaks", film);
        shell.server_set("r_filmTweakEnable", film);
        let tweaks = crate::cod4_look::Tweaks::read(&shell);
        let look = l.map.level.look.at(1000, false, tweaks);
        l.r.set_level_look(Some(look));
        l.r.set_dynamic_models(&[place(o)]);
        let vm = view_weapon(&mut l, o);
        frames.push(shot(
            &mut l,
            view,
            1.0,
            Some(vm),
            &format!("crash_lit_{name}"),
        ));
    }
    let (n, sum) = diff(&frames[0], &frames[1], 0);
    let (w, h) = SIZE;
    eprintln!(
        "sun against shade: {n} of {} pixels differ, by {sum}",
        w * h
    );
    // the gun and the body cover a few percent of the frame each
    assert!(n > (w * h / 50) as usize, "{n} pixels differ");
    let brightness = |f: &[u8]| -> u64 {
        f.chunks(4)
            .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
            .sum()
    };
    assert!(
        brightness(&frames[0]) > brightness(&frames[1]),
        "the sunny frame is brighter"
    );
    assert!(
        frames[3] == frames[4],
        "r_fullbright reads no light and no film"
    );
    assert!(frames[3] != frames[2], "r_fullbright draws unlit");
    // the light origin moves the gun and the body alone, so what differs
    // between the first two frames is theirs: the gun's right of 400
    let px = |f: usize| frames[f].chunks(4);
    // by part, its pixels and how many each option moves
    let options = [
        ("r_specular 0", 2, 2),
        ("no sun", 5, 4),
        // most of the MP5 has no normal map
        ("r_normalMap Flat", 6, 100),
        ("r_specularMap White", 7, 4),
    ];
    let mut theirs = [(0, [0; 4]); 2];
    for (i, (sun, shade)) in px(0).zip(px(1)).enumerate() {
        if sun != shade {
            let (all, moved) = &mut theirs[usize::from(i as u32 % w >= 400)];
            *all += 1;
            for (m, (_, f, _)) in moved.iter_mut().zip(options) {
                *m += usize::from(sun != &frames[f][4 * i..4 * i + 4]);
            }
        }
    }
    eprintln!("(pixels, moved) of body and gun: {theirs:?}");
    for ((all, moved), what) in theirs.into_iter().zip(["body", "gun"]) {
        for (n, (option, _, part)) in moved.into_iter().zip(options) {
            assert!(n > all / part, "{option} moves {n} of the {what}'s {all}");
        }
    }
    assert!(brightness(&frames[5]) < brightness(&frames[0]), "no sun");
    assert!(brightness(&frames[7]) > brightness(&frames[0]), "shiny");

    // cod4-world.md 3.7: an effect's light at the eye lights the ground, the body and the gun, one
    // that reaches nothing in view lights nothing
    l.r.cod4_options = Cod4Options::default();
    l.r.set_dynamic_models(&[place(SUNNY)]);
    let [near, far] = [("near", 0.0), ("far", 2000.0)].map(|(name, up)| {
        let at = SUNNY + Vec3::Z * up;
        l.r.set_fx_lights(&[crate::fx::sim::FxLight {
            pos: at.to_array(),
            radius: 400.0,
            rgb: [0.6, 0.3, 0.1],
        }]);
        let vm = view_weapon(&mut l, SUNNY);
        let name = format!("crash_light_{name}");
        shot(&mut l, view, 1.0, Some(vm), &name)
    });
    l.r.set_fx_lights(&[]);
    assert!(far == frames[0], "a light out of reach");
    let mut warmed = [(0, 0); 3];
    let by_pixel = px(0).zip(px(1)).zip(near.chunks(4)).enumerate();
    for (i, ((sun, shade), near)) in by_pixel {
        let (x, y) = (i as u32 % w, i as u32 / w);
        let what = match sun != shade {
            true => usize::from(x >= 400),
            false if y > h * 3 / 4 => 2,
            false => continue,
        };
        let red = |p: &[u8]| i32::from(p[2]) - i32::from(p[0]);
        warmed[what].0 += 1;
        warmed[what].1 += usize::from(red(near) > red(sun) + 4);
    }
    eprintln!("under a warm light, (pixels, warmed) of body, gun and ground: {warmed:?}");
    for ((all, warm), what) in warmed.into_iter().zip(["body", "gun", "ground"]) {
        assert!(warm > all / 2, "{warm} of the {what}'s {all} pixels");
    }

    // cod4-world.md 3.6: the gun in a shadow that its light origin does not know of
    l.r.set_dynamic_models(&[]);
    let mut gun = [0u64; 2];
    for (lit, on) in gun.iter_mut().zip([true, false]) {
        l.r.sun_shadow_set.0 = on;
        let at = (SHADE, 57.0, 0.0);
        let bare = shot(&mut l, at, 1.0, None, "crash_shade");
        let vm = view_weapon(&mut l, SUNNY);
        let held = shot(&mut l, at, 1.0, Some(vm), &format!("crash_shade_gun_{on}"));
        let pixels = held.chunks(4).zip(bare.chunks(4));
        *lit = brightness(
            &pixels
                .filter(|(a, b)| a != b)
                .flat_map(|(a, _)| a.to_vec())
                .collect::<Vec<_>>(),
        );
    }
    // cod4-client-view.md 12: a wall 4.02 units off does not cover the gun
    let world = l.map.level.world.clone().unwrap();
    let (fwd, _, _) = crate::camera::basis(0.0, 0.0);
    let to = SUNNY + fwd * 4000.0;
    let hit = world.clip.trace(SUNNY, to, Vec3::ZERO, Vec3::ZERO, 1);
    let eye = SUNNY + (to - SUNNY) * hit.fraction - fwd * 4.02;
    let seen = [SUNNY, eye].map(|eye| {
        let bare = shot(&mut l, (eye, 0.0, 0.0), 1.0, None, "crash_wall");
        let vm = view_weapon(&mut l, SUNNY);
        let held = shot(&mut l, (eye, 0.0, 0.0), 1.0, Some(vm), "crash_wall_gun");
        diff(&bare, &held, 0).0
    });
    assert!(
        seen[1] * 10 > seen[0] * 9,
        "gun pixels in the open and at a wall: {seen:?}"
    );
    eprintln!("the gun in the shade, sm_enable 1 and 0: {gun:?}, at a wall {seen:?}");
    assert!(gun[0] * 10 < gun[1] * 9, "sm_enable 1 and 0: {gun:?}");

    // cod4-effects.md 21: a hole in metal, silver in its image, on a wall in the shade and on
    // an electric box, a static model
    let (fwd, _, _) = crate::camera::basis(57f32.to_radians(), 0.0);
    let to = SHADE + fwd * 4000.0;
    let hit = world.clip.trace(SHADE, to, Vec3::ZERO, Vec3::ZERO, 1);
    let wall = (SHADE + (to - SHADE) * hit.fraction, hit.normal);
    let on_box = (Vec3::new(784.47, 1420.0, 190.0), Vec3::X);
    for (what, at, (origin, dir)) in [
        ("wall", (SHADE, 57.0, 0.0), wall),
        ("box", (on_box.0 + Vec3::X * 24.0, 180.0, 0.0), on_box),
    ] {
        let bare = shot(&mut l, at, 1.0, None, &format!("crash_{what}_bare"));
        let hole = crate::marks::MarkRequest {
            entity: None,
            shader: "wc/gfx_impact_metal02".into(),
            origin,
            dir,
            orientation: 0.0,
            rgba: [1.0; 4],
            fade: crate::marks::Fade::Alpha,
            radius: 8.0,
            life_ms: None,
        };
        l.r.set_marks(&l.fs, &[hole], &[], 1.0, true);
        let marked = shot(&mut l, at, 1.0, None, &format!("crash_{what}_mark"));
        let (n, _) = diff(&bare, &marked, 0);
        let of = |f: &[u8]| -> u64 {
            let under = f.chunks(4).zip(bare.chunks(4).zip(marked.chunks(4)));
            let under = under.filter(|(_, (a, b))| a != b);
            brightness(&under.flat_map(|(p, _)| p.to_vec()).collect::<Vec<_>>())
        };
        let (under, mark) = (of(&bare), of(&marked));
        eprintln!("a hole in the {what}: {n} pixels, {under} before and {mark} after");
        assert!(
            n > 50 && mark < under,
            "{what}: {n} pixels, {under} to {mark}"
        );
    }
}

/// cod4-hud.md 17.3.
#[test]
fn cod4_live_signs_draw_in_the_scene() {
    use crate::cod2_world_hud::{Size, WorldView};
    let Some(mut l) = live("mp_crash", &[], &[]) else {
        return;
    };
    let yaw = 57f32.to_radians();
    let (fwd, right, up) = crate::camera::rolled_basis(yaw, 0.0, 0.0);
    let view = WorldView {
        view_proj: crate::camera::view_proj_from(SHADE, yaw, 0.0, 0.0, 80.0, l.r.aspect()),
        right,
        up,
        size: (SIZE.0 as f32, SIZE.1 as f32),
    };
    let install = vcod_cod4::testing::cod4_install().unwrap();
    let world = crate::cod4_fly::load_world(install.home(), "mp_crash").unwrap();
    let to = SHADE + fwd * 4000.0;
    let hit = world.clip.trace(SHADE, to, Vec3::ZERO, Vec3::ZERO, 1);
    // the pixels a sign changes and their mean green, `off` units past the wall
    let mut sign = |material: &str, off: f32, film: bool| {
        l.r.cod4_options = Cod4Options {
            film,
            ..Cod4Options::default()
        };
        let at = SHADE + fwd * (4000.0 * hit.fraction + off);
        let quad = view.scene_sprite(at, Size::Constant(0.05), [1.0; 4], material);
        let [bare, drawn] = [None, quad].map(|quad| {
            let quads = quad.into_iter().collect();
            l.r.set_fx_quads(&l.fs, quads, 1.0);
            shot(&mut l, (SHADE, 57.0, 0.0), 1.0, None, "crash_sign")
        });
        let changed = drawn.chunks(4).zip(bare.chunks(4)).filter(|(a, b)| a != b);
        let green: Vec<u64> = changed.map(|(a, _)| u64::from(a[1])).collect();
        let n = green.len() as u64;
        (n, green.iter().sum::<u64>() / n.max(1))
    };
    let (you, balloon) = ("headiconyouinkillcam", "headicontalkballoon");
    let seen = [(you, 8.0), (balloon, -8.0), (balloon, 8.0)].map(|(m, off)| sign(m, off, true));
    let plain = sign(you, 8.0, false);
    eprintln!("YOU behind the wall, a balloon before and behind it: {seen:?}, no film {plain:?}");
    assert!(seen[0].0 > 500 && seen[1].0 > 100, "{seen:?}");
    assert_eq!(seen[2].0, 0, "a talk balloon shows through the wall");
    assert!(seen[0].1 > plain.1 + 10, "the vision set leaves YOU alone");
}

/// Summed absolute differences between neighbouring pixels' brightness,
/// across and down: how much fine detail a frame shows.
fn detail(f: &[u8]) -> u64 {
    let (w, h) = (SIZE.0 as usize, SIZE.1 as usize);
    let lum = |x: usize, y: usize| -> i64 {
        let p = &f[4 * (y * w + x)..];
        i64::from(p[0]) + i64::from(p[1]) + i64::from(p[2])
    };
    let mut sum = 0;
    for y in 0..h - 1 {
        for x in 0..w - 1 {
            sum += lum(x, y).abs_diff(lum(x + 1, y)) + lum(x, y).abs_diff(lum(x, y + 1));
        }
    }
    sum
}

/// The normal map must show under the vision set.
#[test]
fn cod4_live_cinderblock_wall_shows_relief() {
    let Some(mut l) = live("mp_crash", &[], &[]) else {
        return;
    };
    let (o, yaw) = l.map.spawn;
    let view = (Vec3::from(o) + Vec3::Z * 60.0, yaw + 90.0, 0.0);
    let relief = shot(&mut l, view, 1.0, None, "crash_wall_relief");
    let flat = vcod_common::material::MaterialLib::from_materials(
        l.map.bsp.materials.iter().filter_map(|m| {
            let mut sh = l.map.materials.get(&m.name)?.clone();
            if let Some(c) = sh.phong.as_mut().and_then(|p| p.cod4.as_mut()) {
                c.normal_map = false;
            }
            Some((sh, l.map.materials.image(&m.name).map(str::to_string)))
        }),
        0,
    );
    l.r.set_material_lib(flat);
    let Live { r, map, fs, .. } = &mut l;
    r.load_world(&map.bsp, fs).unwrap();
    let flat = shot(&mut l, view, 1.0, None, "crash_wall_flat");
    let (n, _) = diff(&relief, &flat, 0);
    let (a, b) = (detail(&relief), detail(&flat));
    eprintln!("relief against flat: {n} pixels differ; detail {a} against {b}");
    assert!(n > (SIZE.0 * SIZE.1 / 2) as usize, "{n} pixels differ");
    assert!(a > b + b / 5, "detail {a} against {b}");
}

/// The height map is stepped at the frame's time (cod4-world.md 9.8), a hole in a brush model is
/// drawn where that stands (cod4-effects.md 21.1).
#[test]
fn cod4_live_bog_water_ripples_and_a_brush_model_carries_its_hole() {
    let Some(mut l) = live("mp_bog", &[], &[]) else {
        return;
    };
    let bsp = &l.map.bsp;
    let water = bsp
        .materials
        .iter()
        .position(|m| m.name == "wc/aftermath_water")
        .expect("mp_bog's water");
    let world = crate::cod4_fly::load_world(
        &vcod_cod4::testing::cod4_install().unwrap().root().into(),
        "mp_bog",
    )
    .unwrap();
    // a water vertex with ground under it, so the water shows
    let open = bsp
        .soups
        .iter()
        .filter(|s| usize::from(s.material) == water)
        .flat_map(|s| &bsp.verts[s.first_vertex as usize..][..usize::from(s.vertex_count)])
        .map(|v| Vec3::from(v.pos))
        .find(|p| {
            let z = Vec3::ZERO;
            let (from, to) = (*p + Vec3::Z * 200.0, *p - Vec3::Z * 200.0);
            let t = world
                .clip
                .trace(from, to, z, z, vcod_cod4::lightgrid::SIGHT_MASK);
            t.fraction < 1.0 && 200.0 - 400.0 * t.fraction < -4.0
        })
        .expect("open water");
    // standing in it, looking along it
    let view = (open + Vec3::Z * 60.0, 180.0, -30.0);
    let a = shot(&mut l, view, 1.0, None, "bog_water_a");
    let b = shot(&mut l, view, 1.5, None, "bog_water_b");
    let (n, sum) = diff(&a, &b, 0);
    eprintln!("water at {open}: {n} pixels differ, by {sum}");
    assert!(n > (SIZE.0 * SIZE.1 / 4) as usize, "{n} pixels differ");

    // `*18`, one surface, its largest triangle ahead of the eye above the water, then higher
    let bsp = &l.map.bsp;
    let m = &bsp.models[18];
    let soups = &bsp.soups[m.first_soup as usize..][..m.num_soups as usize];
    let tris = soups.iter().flat_map(|s| {
        let of = &bsp.indices[s.first_index as usize..][..s.index_count as usize];
        let at = |i: u16| Vec3::from(bsp.verts[s.first_vertex as usize + usize::from(i)].pos);
        (of.as_chunks::<3>().0.iter()).map(move |t| t.map(at))
    });
    let area = |t: &[Vec3; 3]| (t[0] - t[1]).cross(t[2] - t[1]);
    let tri = tris.max_by(|a, b| area(a).length().total_cmp(&area(b).length()));
    let tri = tri.expect("its triangles");
    let turned = glam::Quat::from_rotation_arc(area(&tri).normalize(), Vec3::X);
    let (eye, mid) = (view.0, view.0 + Vec3::new(-60.0, 0.0, 10.0));
    let stands = [0.0, 15.0].map(|up| {
        let to = mid + Vec3::Z * up - turned * (tri.iter().sum::<Vec3>() / 3.0);
        (18, glam::Mat4::from_rotation_translation(turned, to))
    });
    let hole = crate::marks::MarkRequest {
        entity: Some(70),
        shader: "wc/gfx_impact_metal02".into(),
        origin: mid,
        dir: Vec3::X,
        orientation: 0.0,
        rgba: [1.0; 4],
        fade: crate::marks::Fade::Alpha,
        radius: 8.0,
        life_ms: None,
    };
    let mut frame = |(model, pose), requests: &[crate::marks::MarkRequest], name: &str| {
        let state = |_| {
            Some(crate::marks::MarkEntity {
                body: crate::marks::MarkBody::Brush { model, pose },
                hidden: [0; 4],
            })
        };
        l.r.set_submodels(&[(model, pose)]);
        l.r.mark_entities(&l.fs, requests, 1.0, std::iter::empty(), &state);
        l.r.set_marks(&l.fs, requests, &[], 1.0, true);
        shot(&mut l, (eye, 180.0, 0.0), 1.0, None, name)
    };
    let bare = stands.map(|s| frame(s, &[], "bog_brush"));
    let holed = [
        frame(stands[0], &[hole], "bog_brush_hole"),
        frame(stands[1], &[], "bog_brush_hole_higher"),
    ];
    // the rows of the picture the hole is on
    let rows = [0, 1].map(|i| {
        let px = bare[i].chunks(4).zip(holed[i].chunks(4)).enumerate();
        let differ = px.filter(|(_, (a, b))| a != b);
        let of: Vec<usize> = differ.map(|(i, _)| i / SIZE.0 as usize).collect();
        assert!(of.len() > 50, "the hole at stand {i}: {} pixels", of.len());
        of.iter().sum::<usize>() / of.len()
    });
    eprintln!("the hole's rows: {rows:?}");
    assert!(rows[0] > rows[1] + 40, "it goes up with the wall: {rows:?}");
}

/// cod4-front-end.md 9.3.
#[test]
fn cod4_live_picmip_blurs_and_anisotropy_sharpens() {
    let Some(mut l) = live("mp_crash", &[], &[]) else {
        return;
    };
    let (o, yaw) = l.map.spawn;
    let wall = (Vec3::from(o) + Vec3::Z * 60.0, yaw + 90.0, 0.0);
    let floor = (SUNNY, 57.0, -12.0);
    let full = detail(&shot(&mut l, wall, 1.0, None, "crash_picmip0"));
    let filters = crate::texture_settings::Filters::cod4;
    l.r.set_texture_filter(filters(None, 1, 1));
    let flat = detail(&shot(&mut l, floor, 1.0, None, "crash_aniso1"));
    l.r.set_texture_filter(filters(None, 16, 16));
    let aniso = detail(&shot(&mut l, floor, 1.0, None, "crash_aniso16"));
    eprintln!("floor detail: aniso 1 {flat}, aniso 16 {aniso}");
    assert!(aniso > flat + flat / 20, "aniso 1 {flat}, aniso 16 {aniso}");
    let mut t = TextureSettings::default();
    t.set_cod4_picmip([2.0; 3]);
    // the first session gives up its slot
    drop(l);
    let Some(mut l) = live_with("mp_crash", &[], &[], t) else {
        return;
    };
    let blurred = detail(&shot(&mut l, wall, 1.0, None, "crash_picmip2"));
    eprintln!("wall detail: picmip 0 {full}, picmip 2 {blurred}");
    assert!(
        blurred < full - full / 10,
        "picmip 0 {full}, picmip 2 {blurred}"
    );
}

/// cod4-client-perf.md 12. Prints each frame's encode-to-readback time both
/// ways.
#[test]
fn cod4_live_depth_prepass_draws_the_same_pixels() {
    let body = "body_mp_usmc_assault";
    type View<'a> = (&'a str, &'a [&'a str], &'a [&'a str], (Vec3, f32, f32));
    let views: [View; 2] = [
        (
            "mp_crossfire",
            &[],
            &[],
            (Vec3::new(5232.0, -888.0, 240.0), 225.0, 0.0),
        ),
        ("mp_crash", &["mp5_mp"], &[body], (SUNNY, 57.0, 0.0)),
    ];
    for (map, weapons, models, view) in views {
        let Some(mut l) = live(map, weapons, models) else {
            return;
        };
        l.r.sun_shadow_set = (true, vcod_cod4::sunshadow::Settings::default());
        let mut vm = None;
        if let Some(&model) = models.first() {
            let handle =
                l.r.upload_dynamic_model(&l.fs, &l.map.level.models[model])
                    .expect("the body uploads");
            let (fwd, _, _) = crate::camera::basis(view.1.to_radians(), 0.0);
            let feet = view.0 + fwd * 90.0 - Vec3::Z * 60.0;
            l.r.set_dynamic_models(&[DynamicModelInstance {
                model: handle,
                transform: glam::Mat4::from_translation(feet)
                    * glam::Mat4::from_rotation_z((view.1 + 180.0).to_radians()),
                bones: None,
                light_origin: view.0,
                shader_time: None,
                lod_scale: 0.0,
                white: false,
            }]);
            vm = Some(view_weapon(&mut l, view.0));
        }
        let gun = |vm: &Option<VmDraw>| {
            vm.as_ref().map(|v| VmDraw {
                bone_sets: v.bone_sets.clone(),
                ..*v
            })
        };
        let frame = |l: &mut Live, on: bool| {
            l.r.depth_prepass = on;
            // the sun shadow's caches settle on the first frame
            let name = format!("{map}_prepass_{}", u8::from(on));
            let first = shot(l, view, 1.0, gun(&vm), &name);
            let t = std::time::Instant::now();
            assert_eq!(shot(l, view, 1.0, gun(&vm), &name), first);
            (first, t.elapsed().as_secs_f32() * 1000.0)
        };
        let (off, off_ms) = frame(&mut l, false);
        let (on, on_ms) = frame(&mut l, true);
        let drawn = l.r.prepass_drawn.get();
        let (off2, _) = frame(&mut l, false);
        assert_eq!(off, off2, "{map}: the frame holds still");
        let (n, sum) = diff(&off, &on, 0);
        eprintln!(
            "{map}: prepass off {off_ms:.1} ms, on {on_ms:.1} ms a frame; {} triangles, {drawn} prepass draws; {n} pixels differ by {sum}",
            l.r.vis_counts().tris.0
        );
        assert!(drawn > 0, "{map}: the prepass drew nothing");
        assert!(off == on, "{map}: {n} pixels differ by {sum}");
    }
}

/// `tools/cod4_perf.sh`'s sweep (cod4-client-perf.md 25); `r_fog` under a
/// stand-in exp fog.
#[test]
fn cod4_live_sweep_switches_change_the_frame() {
    let Some(mut l) = live("mp_crossfire", &[], &[]) else {
        return;
    };
    // `setviewpos 5232 -888 180 225 0`: the eye 60 over the origin
    let view = (Vec3::new(5232.0, -888.0, 240.0), 225.0, 0.0);
    // the session hands the level's `setExpFog` over off configstring 9;
    // an exp fog in its place, which `r_fog 0` must clear
    l.r.set_fog_now(Some(vcod_common::net::protocol::FogParams {
        near: 0.0,
        far: 0.0,
        density: 0.0005,
        color: [0.6, 0.65, 0.7],
        fade_ms: 0,
        start: 200.0,
    }));
    let frame = |l: &mut Live, options: Cod4Options, name: &str| {
        l.r.cod4_options = options;
        shot(l, view, 1.0, None, name)
    };
    let base = frame(&mut l, Cod4Options::default(), "sweep_base");
    let film = l.r.level.look.is_some_and(|k| k.film.is_some());
    let off = Cod4Options::default();
    let mut switches = vec![
        (
            "specular0",
            Cod4Options {
                specular: false,
                ..off
            },
        ),
        (
            "normalmap0",
            Cod4Options {
                normal_maps: false,
                ..off
            },
        ),
        ("fog0", Cod4Options { fog: false, ..off }),
        (
            "fullbright1",
            Cod4Options {
                fullbright: true,
                ..off
            },
        ),
        (
            "sunlight4",
            Cod4Options {
                sun_light: Some(4.0),
                ..off
            },
        ),
    ];
    if film {
        switches.push(("film0", Cod4Options { film: false, ..off }));
    }
    for (name, options) in switches {
        let f = frame(&mut l, options, &format!("sweep_{name}"));
        let (n, sum) = diff(&base, &f, 0);
        eprintln!("{name}: {n} pixels differ by {sum}");
        assert!(n > 0, "{name} moved no pixel");
    }
    let again = frame(&mut l, Cod4Options::default(), "sweep_base2");
    assert!(base == again, "the defaults draw the first frame again");
    eprintln!("film in the vision set: {film}");
}

/// cod4-world.md 3.6.1: the map leaves the shaft's own walls out of its lamp's casters.
#[test]
fn cod4_live_spot_draws_the_casters_its_map_lists() {
    let Some(mut l) = live("mp_bloc", &[], &[]) else {
        return;
    };
    let view = (Vec3::new(1021.0, -7004.0, 511.0), 270.0, -36.0);
    let px = shot(&mut l, view, 1.0, None, "bloc_shaft");
    // the wall on the right, white under the lamp in retail's shot
    let (w, h) = (SIZE.0 as usize, SIZE.1 as usize);
    let wall = (0..h).flat_map(|y| (w * 3 / 4..w).map(move |x| 4 * (y * w + x)));
    let sum: usize = wall.map(|i| usize::from(px[i + 1])).sum();
    let mean = sum / (h * w / 4);
    assert!(mean > 180, "{mean}");
}
