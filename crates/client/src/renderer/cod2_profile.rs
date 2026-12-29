//! The CoD2 map load's profile, a `client_tools` run (`COD2_DIR`, a headless
//! adapter with BC textures; maps from `VCOD_PROFILE_MAPS`, space separated).

use super::*;

/// Times CoD2 map loads, each map twice, as the second reuses what the first
/// cached, with a digest of every texture uploaded. Stage lines log at info.
pub fn cod2_load_profile() {
    let _ = env_logger::builder()
        .is_test(true)
        .filter_level(log::LevelFilter::Info)
        .try_init();
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    let t = std::time::Instant::now();
    let Some((mut r, _errors)) = Renderer::headless_sized(&fs, false, 1, (320, 240)) else {
        eprintln!("no adapter with BC textures; skipped");
        return;
    };
    eprintln!(
        "PROFILE renderer build {:.0} ms",
        t.elapsed().as_secs_f64() * 1000.0
    );
    vcod_cod2::model::register();
    let maps = std::env::var("VCOD_PROFILE_MAPS")
        .unwrap_or_else(|_| "mp_toujane mp_carentan mp_burgundy".into());
    let view = crate::cod2_scene::fixture::replay();
    let f = crate::cod2_scene::fixture::mid(&view);
    let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1000.0;
    let weapons = crate::play::cod2_weapons::LevelWeapons::read(&fs, &view.configstrings);
    let mut draw = crate::cod2_scene::Cod2Draw::new();
    let mut audio = crate::audio::AudioSystem::new(
        &fs,
        crate::audio::AudioOpts {
            enabled: false,
            volume: 1.0,
            rate: 0,
        },
    );
    for round in 0..2 {
        for map in maps.split_whitespace() {
            let total = std::time::Instant::now();
            let t = std::time::Instant::now();
            let data = fs.read(&format!("maps/mp/{map}.d3dbsp")).expect(map);
            let file = vcod_cod2::map::MapFile::parse(&data).unwrap();
            let bsp = file.world(&data).unwrap();
            let parse = ms(t);
            // as `load_cod2_map` loads: the prediction's collision beside
            let t = std::time::Instant::now();
            super::upload_digest::start();
            fs.clear_references();
            let collision = std::thread::scope(|sc| {
                let cw = sc.spawn(|| {
                    let t = std::time::Instant::now();
                    crate::play::cod2::prediction_world(&bsp, bsp.clip.clone().unwrap());
                    ms(t)
                });
                r.load_world(&bsp, &fs).unwrap();
                vcod_common::laps::joined(cw)
            });
            let (digest, textures) = super::upload_digest::take().unwrap();
            let paks: Vec<String> = fs
                .referenced_paks()
                .iter()
                .map(|p| p.name.clone())
                .collect();
            let world = ms(t);
            let t = std::time::Instant::now();
            // one draw across maps, as `load_cod2_map` carries it
            draw.next_map();
            draw.draw(&f, &weapons, &fs, &mut r);
            let scene = ms(t);
            let t = std::time::Instant::now();
            audio.on_gamestate(map);
            let sounds = ms(t);
            let t = std::time::Instant::now();
            let kar98k = &weapons.named("kar98k_mp").unwrap().def;
            let rig = crate::cod2_viewmodel::load_rig(&mut Default::default(), &fs, kar98k, None)
                .unwrap();
            r.set_viewmodel(&fs, &rig.models);
            let gun = ms(t);
            eprintln!(
                "PROFILE round {round} {map}: total {:.0} ms: read+parse {parse:.0}, \
                 renderer with collision {world:.0} (collision {collision:.0}), first scene {scene:.0}, \
                 view weapon {gun:.0}, sound aliases {sounds:.0}; {textures} textures digest {digest:016x}, paks {}",
                ms(total),
                paks.join(" ")
            );
        }
    }
}
