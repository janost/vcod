//! CoD1's far plane and cheat render cvars on the live draw path
//! (`COD_DIR`): `r_zfar` and a linear fog's end culling the walk, and
//! `r_flares` 2's dlight flares. Skips without a non-GL adapter with BC
//! textures.

use glam::Vec3;
use vcod_common::game::Game;
use vcod_common::static_light::SceneLight;

use super::*;

const SIZE: (u32, u32) = (320, 192);

fn draw(r: &mut Renderer, eye: Vec3, yaw: f32, time: f64) {
    draw_culled(r, eye, yaw, time, CullMode::On);
}

fn draw_culled(r: &mut Renderer, eye: Vec3, yaw: f32, time: f64, cull: CullMode) {
    let fov = 80.0;
    let (fwd, _, up) = crate::camera::basis(yaw, 0.0);
    r.render(
        Frame {
            view_proj: crate::camera::view_proj_from(eye, yaw, 0.0, 0.0, fov, r.aspect()),
            eye,
            fwd,
            up,
            time,
            fov_x: fov,
            cull,
            hud_lines: Vec::new(),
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
fn stock_map(name: &str) -> Option<(Renderer, Vec3, f32)> {
    let fs = vcod_common::testing::game_fs()?;
    let Some((mut r, errors)) = Renderer::headless_sized(&fs, false, 1, SIZE) else {
        eprintln!("no adapter with BC textures; skipped");
        return None;
    };
    r.set_gamma(1.0, crate::gamma::overbright_bits(Game::Cod1, false, true));
    let data = fs.read(&format!("maps/mp/{name}.bsp")).expect(name);
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    r.load_world(&bsp, &fs).unwrap();
    super::frame_rig::assert_clean(&errors, name);
    let (o, yaw) = vcod_common::bsp::find_spawn(&bsp.entities).expect("a spawn");
    Some((r, Vec3::from(o) + Vec3::Z * 60.0, yaw.to_radians()))
}

fn carentan() -> Option<(Renderer, Vec3, f32)> {
    stock_map("mp_carentan")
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
    r.set_zfar(64.0);
    draw(&mut r, eye, yaw, 1.0);
    let near = r.vis_counts().soups.0;
    assert!(near < all, "r_zfar 64 drew {near} of {all} soups");
    r.set_zfar(0.0);
    draw(&mut r, eye, yaw, 1.0);
    assert_eq!(
        r.vis_counts().soups.0,
        all,
        "r_zfar 0 walks to the end again"
    );
}

/// mp_pavlov under its own fog, `setCullFog(0, 6000, 0.8, 0.8, 0.8, 0)`,
/// 1200 units above a north-west spawn looking west over the city: the
/// fog's end is the far plane (cod11-shader-scripts.md 8.4.1), so the
/// walk drops the ruins past it, exactly as `r_zfar` 6000 does, and the
/// sky shows where they stood. The map's fog matches its sky's horizon:
/// those pixels move one byte at most. With `VCOD_C1_SHOTS=<dir>` the frame
/// is written there as `mp_pavlov_fog_end.tga`.
#[test]
fn cod1_linear_fog_end_culls_the_world_walk() {
    let Some(_slot) = cod1_slot() else {
        return;
    };
    let Some((mut r, _, _)) = stock_map("mp_pavlov") else {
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
    r.set_zfar(6000.0);
    let (zfar, zfar_frame) = shot(&mut r, CullMode::On);
    assert_eq!(fogged, zfar, "the fog's end culls as r_zfar does");
    assert!(frame == zfar_frame, "the fog's end draws as r_zfar does");
    // a far plane 1 unit out: the sky and next to no world
    r.set_zfar(1.0);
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
    r.set_flares(2, params);
    for _ in 0..4 {
        draw(&mut r, eye, yaw, 1.0);
    }
    let flared = centre_sum(&r, 4);
    let (_, _, flared_frame) = r.read_offscreen().unwrap();
    // r_flares 1: the light adds no flare and the old one jumps to 0
    r.set_flares(1, params);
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
