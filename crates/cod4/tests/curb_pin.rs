//! mp_citystreets' curb pin at (4735.39, 612.63, -3.63) under 1.7 pmove,
//! against retail's own runs from the same placed origin
//! (bot-navigation.md 3.13.75): a body at rest off the ground that no move
//! key frees, and the mantle a jump takes out. `COD4_DIR` unset passes
//! vacuously.

use glam::Vec3;
use vcod_cod4::collision::ClipMap;
use vcod_cod4::map::Map;
use vcod_cod4::pmove::{self, Cmd, ENTITYNUM_NONE, PlayerState, Pmove, Rules, button};
use vcod_cod4::testing::cod4_install;
use vcod_cod4::walk::{WalkOptions, walk};
use vcod_cod4::zone::Zone;

/// The pin's origin, as the census bot came to rest there.
const PIN: [u32; 3] = [0x4593fb1f, 0x44192808, 0xc0685b7c];

fn bits(v: [u32; 3]) -> Vec3 {
    Vec3::new(
        f32::from_bits(v[0]),
        f32::from_bits(v[1]),
        f32::from_bits(v[2]),
    )
}

/// One no-key frame from the pin, then 8 frames of 50 ms with `buttons`
/// and `forward` at `yaw`, as the probe ran them: the body's origin.
fn run(clip: &ClipMap, yaw: f32, forward: i8, buttons: u32) -> Vec3 {
    let mut ps = PlayerState::spawn(bits(PIN), 0.0, 1000);
    let cmd = |t: i32, forward: i8, buttons: u32| Cmd {
        server_time: t,
        buttons,
        angles: [0, (yaw * 65536.0 / 360.0) as i32 as u16, 0],
        forward_move: forward,
        ..Cmd::default()
    };
    let mut old = cmd(1000, 0, 0);
    for i in 1..=9 {
        let c = if i == 1 {
            cmd(1050, 0, 0)
        } else {
            cmd(1000 + 50 * i, forward, buttons)
        };
        pmove::pmove(&mut Pmove::new(&mut ps, c, old, clip, Rules::default()));
        old = c;
    }
    assert_eq!(ps.ground_entity_num, ENTITYNUM_NONE, "off the ground");
    ps.origin
}

#[test]
fn citystreets_curb_pin_holds_and_mantles_as_retail() {
    let Some(install) = cod4_install() else {
        return;
    };
    let (_, walked) = Map::load(&install, "english", "mp_citystreets").unwrap();
    let clip = ClipMap::from_assets(&walked.assets).unwrap();
    let common = walk(
        Zone::open_path(&install.zone("english", "common_mp")).unwrap(),
        WalkOptions { keep_bulk: false },
    )
    .unwrap()
    .assets;
    pmove::mantle::install(&[&common]).expect("the mantle clips");
    // Retail's ends, its playerstate's origin bits read under gdb.
    let slid = bits([0x4593ff77, 0x44192ea2, 0xc06b9d3e]);
    let mantled = bits([0x4593d60e, 0x441f2855, 0x41a6606a]);
    for k in 0..16 {
        let yaw = k as f32 * 22.5;
        let held = if k == 1 { slid } else { bits(PIN) };
        assert_eq!(run(&clip, yaw, 127, 0), held, "forward at {yaw}");
        let jumped = if (4..=7).contains(&k) {
            mantled
        } else {
            bits(PIN)
        };
        assert_eq!(run(&clip, yaw, 0, button::JUMP), jumped, "jump at {yaw}");
    }
    assert_eq!(
        run(&clip, 90.0, 127, button::JUMP),
        bits([0x4593d60e, 0x441f81ee, 0x41a6606a])
    );
    assert_eq!(
        run(&clip, 135.0, 127, button::JUMP),
        bits([0x4593cde1, 0x441f69b9, 0x41a6606a])
    );
}
