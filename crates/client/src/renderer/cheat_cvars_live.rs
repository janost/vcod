//! CoD1's cheat render cvars on the live draw path over mp_carentan
//! (`COD_DIR`): `r_zfar`'s far plane and `r_flares` 2's dlight flares.
//! Skips without a non-GL adapter with BC textures.

use glam::Vec3;
use vcod_common::game::Game;
use vcod_common::static_light::SceneLight;

use super::*;

const SIZE: (u32, u32) = (320, 192);

fn draw(r: &mut Renderer, eye: Vec3, yaw: f32, time: f64) {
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
            cull: CullMode::On,
            hud_lines: Vec::new(),
        },
        None,
    );
    r.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the frame finishes");
}

/// mp_carentan's renderer, its first spawn's eye and yaw in radians.
fn carentan() -> Option<(Renderer, Vec3, f32)> {
    let fs = vcod_common::testing::game_fs()?;
    let Some((mut r, errors)) = Renderer::headless_sized(&fs, false, 1, SIZE) else {
        eprintln!("no adapter with BC textures; skipped");
        return None;
    };
    let data = fs.read("maps/mp/mp_carentan.bsp").expect("mp_carentan");
    let bsp = vcod_common::mapworld::load(&data).unwrap();
    r.load_world(&bsp, &fs).unwrap();
    super::frame_rig::assert_clean(&errors, "mp_carentan load");
    r.set_gamma(1.0, crate::gamma::overbright_bits(Game::Cod1, false, true));
    let (o, yaw) = vcod_common::bsp::find_spawn(&bsp.entities).expect("a spawn");
    Some((r, Vec3::from(o) + Vec3::Z * 60.0, yaw.to_radians()))
}

#[test]
fn cod1_r_zfar_culls_the_world_walk() {
    let _slot = super::pipeline_check::live_session_slot();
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
    let _slot = super::pipeline_check::live_session_slot();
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
