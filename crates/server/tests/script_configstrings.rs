//! The map script's own body writes configstrings 3 and 12, and they match
//! what retail writes for the same map. This is also where the production
//! wiring that hands the mounted paks to `GameHost` is exercised: nothing
//! else notices when it goes away.

fn cfg(map: &str) -> vcod_server::ServerConfig {
    vcod_server::ServerConfig {
        max_clients: 4,
        ..crate::common::cfg(map, "dm")
    }
}

#[test]
fn the_map_script_writes_the_fog_and_ambient_configstrings() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    let mut sv = vcod_server::server::Server::new(cfg("mp_pavlov"), std::time::Instant::now());
    sv.load_scripts(std::rc::Rc::new(fs)).unwrap();

    // Slot 12 has seven fields for setCullFog's six arguments: the engine puts
    // a 1 after the far distance.
    assert_eq!(sv.configstring(12), "0 6000 1 0.8 0.8 0.8 0");
    assert_eq!(sv.configstring(3), "n\\ambient_mp_pavlov\\t\\0");
}

/// `ScriptRuntime::load` is the only place that sets `GameHost.fs`, which `RegisterItem`
/// reads weapon files through; nothing else on this map names these two models.
#[test]
fn the_model_block_carries_the_models_that_come_from_weapon_files() {
    let Some(fs) = vcod_common::testing::game_fs_11() else {
        return;
    };
    let mut sv = vcod_server::server::Server::new(cfg("mp_pavlov"), std::time::Instant::now());
    sv.load_scripts(std::rc::Rc::new(fs)).unwrap();

    let models: Vec<&str> = (269..=523).map(|i| sv.configstring(i)).collect();
    for name in ["xmodel/weapon_MP40", "xmodel/projectile_GermanGrenade"] {
        assert!(
            models.contains(&name),
            "{name} is not in the model configstring block"
        );
    }
}
