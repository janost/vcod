//! CoD1's `r_zfar`, a linear fog's end, `r_flares` 2, the sun's flare and spots of retail's
//! pictures on the live draw path.

use glam::Vec3;
use vcod_common::game::Game;
use vcod_common::static_light::SceneLight;

use super::*;

const SIZE: (u32, u32) = (320, 192);

fn draw(r: &mut Renderer, eye: Vec3, yaw: f32, time: f64) {
    draw_culled(r, eye, yaw, time, CullMode::On);
}

fn draw_culled(r: &mut Renderer, eye: Vec3, yaw: f32, time: f64, cull: CullMode) {
    r.render(
        Frame {
            cull,
            ..Frame::new(eye, (yaw, 0.0), 80.0, r.aspect(), time)
        },
        None,
    );
    r.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the frame finishes");
}

/// The live slot, asked for only with a `COD_DIR`: without the game these
/// tests pass whatever the machine's adapter.
fn cod1_slot() -> Option<std::sync::MutexGuard<'static, ()>> {
    vcod_common::testing::install_root("COD_DIR", "cod1", "main")?;
    super::pipeline_check::live_session_slot()
}

/// A stock map's renderer and its first spawn's eye and yaw in radians.
fn stock_map(name: &str, samples: u32, size: (u32, u32)) -> Option<(Renderer, Vec3, f32)> {
    let fs = vcod_common::testing::game_fs()?;
    let Some((mut r, errors)) = Renderer::headless_sized(&fs, false, samples, size) else {
        eprintln!("no adapter with BC textures; skipped");
        return None;
    };
    r.set_gamma(1.0, crate::gamma::overbright_bits(Game::Cod1, false, true));
    let data = fs.read(&format!("maps/mp/{name}.bsp")).expect(name);
    let bsp = vcod_common::bsp::parse(&data).unwrap();
    r.load_world(&bsp, &fs).unwrap();
    super::frame_rig::assert_clean(&errors, name);
    let (o, yaw) = vcod_common::bsp::find_spawn(&bsp.entities).expect("a spawn");
    Some((r, Vec3::from(o) + Vec3::Z * 60.0, yaw.to_radians()))
}

fn carentan() -> Option<(Renderer, Vec3, f32)> {
    stock_map("mp_carentan", 1, SIZE)
}

#[test]
fn cod1_r_zfar_culls_the_world_walk() {
    let Some(_slot) = cod1_slot() else {
        return;
    };
    let Some((mut r, eye, yaw)) = carentan() else {
        return;
    };
    draw(&mut r, eye, yaw, 1.0);
    let all = r.vis_counts().soups.0;
    r.zfar = 64.0;
    draw(&mut r, eye, yaw, 1.0);
    let near = r.vis_counts().soups.0;
    assert!(near < all, "r_zfar 64 drew {near} of {all} soups");
    r.zfar = 0.0;
    draw(&mut r, eye, yaw, 1.0);
    assert_eq!(
        r.vis_counts().soups.0,
        all,
        "r_zfar 0 walks to the end again"
    );
}

/// `setCullFog(0, 6000, 0.8, 0.8, 0.8, 0)` (cod11-shader-scripts.md 8.4.1): the
/// fog matches the sky's horizon, so the dropped ruins move one byte at most.
#[test]
fn cod1_linear_fog_end_culls_the_world_walk() {
    let Some(_slot) = cod1_slot() else {
        return;
    };
    let Some((mut r, _, _)) = stock_map("mp_pavlov", 1, SIZE) else {
        return;
    };
    let (eye, yaw) = (Vec3::new(-7024.0, 10201.0, 1448.0), std::f32::consts::PI);
    let fog = vcod_common::net::protocol::FogParams {
        near: 0.0,
        far: 6000.0,
        density: 1.0,
        color: [0.8; 3],
        fade_ms: 0,
        start: 0.0,
    };
    let shot = |r: &mut Renderer, cull| {
        draw_culled(r, eye, yaw, 1.0, cull);
        (r.vis_counts().soups.0, r.read_offscreen().unwrap().2)
    };
    let (walked, _) = shot(&mut r, CullMode::On);
    r.set_fog(Some(fog), 0.0);
    let (fogged, frame) = shot(&mut r, CullMode::On);
    assert!(
        fogged < walked,
        "the fog's end drew {fogged} of {walked} soups"
    );
    super::pipeline_check::write_shot("mp_pavlov_fog_end.tga", SIZE.0, SIZE.1, &frame);
    // every soup, the fully fogged ruins past the end among them
    let (_, unculled) = shot(&mut r, CullMode::Off);
    r.zfar = 6000.0;
    let (zfar, zfar_frame) = shot(&mut r, CullMode::On);
    assert_eq!(fogged, zfar, "the fog's end culls as r_zfar does");
    assert!(frame == zfar_frame, "the fog's end draws as r_zfar does");
    // a far plane 1 unit out: the sky and next to no world
    r.zfar = 1.0;
    let (_, sky) = shot(&mut r, CullMode::On);
    fn rgb(f: &[u8], i: usize) -> &[u8] {
        &f[i * 4..i * 4 + 3]
    }
    let culled: Vec<usize> = (0..frame.len() / 4)
        .filter(|&i| rgb(&frame, i) != rgb(&unculled, i))
        .collect();
    assert!(culled.len() > 1000, "{} pixels lost a ruin", culled.len());
    let not_sky = culled
        .iter()
        .filter(|&&i| rgb(&frame, i) != rgb(&sky, i))
        .count();
    assert_eq!(not_sky, 0, "of {} culled pixels, not sky", culled.len());
}

/// The summed bytes of a square `half` pixels either side of the centre.
fn centre_sum(r: &Renderer, half: u32) -> u64 {
    let (w, h, bgra) = r.read_offscreen().expect("offscreen target");
    let (cx, cy) = (w / 2, h / 2);
    let mut sum = 0u64;
    for y in cy - half..cy + half {
        for x in cx - half..cx + half {
            let p = ((y * w + x) * 4) as usize;
            sum += bgra[p..p + 3].iter().map(|&b| u64::from(b)).sum::<u64>();
        }
    }
    sum
}

#[test]
fn cod1_r_flares_2_draws_a_flare_on_an_unoccluded_dlight() {
    let Some(_slot) = cod1_slot() else {
        return;
    };
    let Some((mut r, eye, yaw)) = carentan() else {
        return;
    };
    let (fwd, _, _) = crate::camera::basis(yaw, 0.0);
    r.set_entity_lights(vec![SceneLight {
        origin: eye + fwd * 48.0,
        color: Vec3::ONE,
        intensity: 100.0,
    }]);
    // fades of 0 jump, so every frame can share one time: the flare
    // reads its probe once the query lands, a frame or two late
    let params = crate::light_flare::Params::from_cvars(96.0, 0.0, 0.0);
    r.flares = 2;
    r.light_flare_params = params;
    for _ in 0..4 {
        draw(&mut r, eye, yaw, 1.0);
    }
    let flared = centre_sum(&r, 4);
    let (_, _, flared_frame) = r.read_offscreen().unwrap();
    // r_flares 1: the light adds no flare and the old one jumps to 0
    r.flares = 1;
    r.light_flare_params = params;
    draw(&mut r, eye, yaw, 1.0);
    let plain = centre_sum(&r, 4);
    let (_, _, plain_frame) = r.read_offscreen().unwrap();
    assert!(
        flared > plain + 8 * 8 * 3 * 16,
        "the flare adds light: {flared} against {plain}"
    );
    // a 96-pixel flare on a 640-wide screen is 48 pixels either side here
    let corner = |f: &[u8]| f[..4 * 16].to_vec();
    assert_eq!(
        corner(&flared_frame),
        corner(&plain_frame),
        "nothing else moved"
    );
}

/// cod11-shader-scripts.md 8.4.
#[test]
fn cod1_sun_flare_stands_behind_the_gun_and_fogs() {
    let Some(_slot) = cod1_slot() else {
        return;
    };
    let Some((mut r, _, _)) = carentan() else {
        return;
    };
    let fs = vcod_common::testing::game_fs().expect("carentan() read it");
    let (gun, _) = crate::viewmodel::load_view_weapon(&fs, "kar98k_mp", None).unwrap();
    r.set_viewmodel(&fs, &gun);
    let flare = r.level.sky.as_ref().and_then(|s| s.flare.as_ref());
    let ang = crate::fx::vectoangles(flare.expect("mp_carentan.sun").dir());
    let view = (ang.y.to_radians(), -ang.x.to_radians());
    let eye = Vec3::new(-300.0, 1250.0, 400.0);
    // every shot ends at one time, as the clouds move; 8 s end the fades
    let fog = vcod_common::net::protocol::FogParams {
        near: 0.0,
        far: 500.0,
        density: 1.0,
        color: [0.8; 3],
        fade_ms: 0,
        start: 0.0,
    };
    let mut shot = |held: bool, flares: i32, fog| {
        r.flares = flares;
        r.set_fog(fog, 0.0);
        for time in [1.0, 1.0, 1.0, 9.0] {
            let vm = held.then(|| VmDraw {
                // its barrel off the sun's own window
                transform: glam::Mat4::from_translation(Vec3::X * 2.0),
                light_origin: eye,
                fov_x: 80.0,
                bone_sets: (gun.iter())
                    .map(|m| vec![glam::Mat4::IDENTITY; m.bones.len().max(1)])
                    .collect(),
            });
            r.render(Frame::new(eye, view, 80.0, r.aspect(), time), vm);
            r.device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("the frame finishes");
        }
        r.read_offscreen().unwrap().2
    };
    let (sky, held, flared) = (
        shot(false, 0, None),
        shot(true, 0, None),
        shot(true, 1, None),
    );
    // the washes alone: 0.3 darker and 0.1 lighter
    let washed = |c: u8| f32::from(c) * 0.7 + 25.5;
    let (mut on_gun, mut on_sky) = (0, 0);
    for (i, px) in flared.chunks(4).enumerate() {
        let p = i * 4..i * 4 + 3;
        let over = px[1] as f32 - washed(held[p.start + 1]);
        if sky[p.clone()] == held[p] {
            on_sky += usize::from(over > 20.0);
        } else {
            assert!(
                over.abs() < 2.0,
                "pixel {i}: the flare adds {over} to the gun"
            );
            on_gun += 1;
        }
    }
    assert!(on_gun > 500 && on_sky > 500, "{on_gun} gun, {on_sky} sky");
    // the quad's corners are 153 pixels off the middle, so on its diagonal, 30
    // pixels up and right, GL's eye distance is 262 window pixels
    let fogged = shot(true, 1, Some(fog));
    let at = ((95 - 30) * SIZE.0 as usize + 190) * 4;
    let light = |f: &[u8]| f32::from(f[at + 1]) - washed(held[at + 1]);
    let (clear, fogged) = (light(&flared), light(&fogged));
    let want = clear * (1.0 - 262.0 / 500.0);
    assert!(clear > 40.0, "the flare adds {clear}");
    assert!(
        (fogged - want).abs() < 2.0,
        "{fogged} for {want} of {clear}"
    );
}

/// Patches of retail 1.1's 800 x 600 pictures: corner, side and mean colour.
#[test]
fn cod1_spots_show_retails_colours() {
    let Some(_slot) = cod1_slot() else {
        return;
    };
    type Patch = ((usize, usize, usize), [f32; 3]);
    let shot = |map: &str, samples, eye: [f32; 3], (pitch, yaw): (f32, f32)| {
        let (mut r, ..) = stock_map(map, samples, (800, 600))?;
        let view = (yaw.to_radians(), -pitch.to_radians());
        r.render(Frame::new(eye.into(), view, 80.0, r.aspect(), 1.0), None);
        Some(r.read_offscreen().expect("offscreen target").2)
    };
    let spots: [(&str, _, _, _, [Patch; 2]); 3] = [
        (
            "two lit windows in one plane",
            "mp_powcamp",
            [1072.0, -272.0, 89.0],
            (3.0, 315.0),
            [
                ((595, 175, 30), [214.2, 184.5, 163.1]),
                ((735, 220, 30), [166.1, 146.7, 130.2]),
            ],
        ),
        (
            "the staff car's mudguard and roof, a sheet each way",
            "mp_chateau",
            [-140.0, 1180.0, 180.0],
            (8.0, 210.0),
            [
                ((590, 372, 20), [64.6, 63.0, 59.1]),
                ((330, 226, 8), [51.8, 47.5, 42.3]),
            ],
        ),
        (
            "a suit of armour in a cone light, too many vertices for the surface cache",
            "mp_chateau",
            [304.0, 704.0, 265.0],
            (3.0, 60.0),
            [
                ((770, 540, 20), [83.3, 88.8, 85.4]),
                ((640, 470, 30), [35.3, 37.0, 35.4]),
            ],
        ),
    ];
    for (what, map, eye, view, patches) in spots {
        let Some(bgra) = shot(map, 1, eye, view) else {
            return;
        };
        for ((x0, y0, side), want) in patches {
            let mut got = [0.0; 3];
            for y in y0..y0 + side {
                for [b, g, r, _] in bgra[(y * 800 + x0) * 4..][..side * 4].as_chunks().0 {
                    for (sum, &c) in got.iter_mut().zip([r, g, b]) {
                        *sum += f32::from(c) / (side * side) as f32;
                    }
                }
            }
            let off = got.iter().zip(want).map(|(g, w)| (g - w).abs());
            let off = off.fold(0.0, f32::max);
            assert!(off < 6.0, "{what}: {got:?}, retail {want:?}");
        }
    }
    // mp_depot's flag stores alpha 238 and is cut at 128: every sample inside it is cloth
    let flag = |samples| shot("mp_depot", samples, [-2660.0, 800.0, 85.0], (3.0, 270.0));
    let (Some(one), Some(four)) = (flag(1), flag(4)) else {
        return;
    };
    let cloth = (322..342).flat_map(|y| (y * 800 + 390) * 4..(y * 800 + 410) * 4);
    let dots = cloth.map(|i| one[i].abs_diff(four[i])).max();
    assert!(dots <= Some(2), "the flag at 4 samples is off by {dots:?}");
}
