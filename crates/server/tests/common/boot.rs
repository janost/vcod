use std::rc::Rc;
use std::time::Instant;
use vcod_common::collision::CollisionWorld;
use vcod_common::patch::{Arith, TraceBuild};
use vcod_server::Server;

/// The paks of each CoD1 game at `COD_DIR`: 1.1's at a 1.1 install, 1.5's and UO's at a UO one.
pub fn each_game() -> impl Iterator<Item = vcod_common::pk3::Pk3Fs> {
    let pickers = [vcod_common::testing::game_fs, vcod_common::testing::uo_fs];
    pickers.into_iter().filter_map(|open| open())
}

pub fn cfg(map: &str, gametype: &str) -> vcod_server::ServerConfig {
    vcod_server::ServerConfig {
        map: map.into(),
        hostname: "vcod test".into(),
        max_clients: 8,
        gametype: gametype.into(),
        test_entities: 0,
        trace: false,
        bots: 0,
        bots_shoot: false,
    }
}

/// A gate's server: [`Boot::new`]'s map and gametype, the parts a gate
/// changes by struct update, then [`Boot::start`]. Every A/B gate boots the
/// same way, so a new step between the world and the scripts goes here.
pub struct Boot<'a> {
    pub cfg: vcod_server::ServerConfig,
    /// A gsc source loaded as the gametype's script, a probe's.
    pub script: Option<&'a str>,
    /// Cvars set ahead of the scripts.
    pub cvars: &'a [(&'a str, &'a str)],
    /// The wire; the install's ([`vcod_server::server::install_protocol`])
    /// when `None`.
    pub proto: Option<&'static vcod_common::net::protocol::Cod1Wire>,
    /// What a gate pins before the world loads: spawns, a seed, a clock.
    pub prep: Option<&'a dyn Fn(&mut Server)>,
    /// [`Server::with_seed`].
    pub seed: Option<u64>,
}

impl<'a> Boot<'a> {
    pub fn new(map: &str, gametype: &str) -> Boot<'a> {
        Boot::on(cfg(map, gametype))
    }

    /// A gate's own config; the map it names is the one loaded.
    pub fn on(cfg: vcod_server::ServerConfig) -> Boot<'a> {
        Boot {
            cfg,
            script: None,
            cvars: &[],
            proto: None,
            prep: None,
            seed: None,
        }
    }

    /// The server on the map's world with the scripts loaded, and its clock.
    /// A gate that reads the paks after takes `fs` as an `Rc` and passes a
    /// clone.
    pub fn start(self, fs: impl Into<Rc<vcod_common::pk3::Pk3Fs>>) -> (Server, Instant) {
        let fs: Rc<vcod_common::pk3::Pk3Fs> = fs.into();
        let map = self.cfg.map.clone();
        let bsp_path = fs.resolve_map(&map).expect("map in the mounted paks");
        let bsp = vcod_common::bsp::parse(&fs.read(&bsp_path).unwrap()).unwrap();
        let proto = self
            .proto
            .unwrap_or_else(|| vcod_server::server::install_protocol(&fs));
        let gametype = self.cfg.gametype.clone();
        let now = Instant::now();
        let mut sv = match self.seed {
            Some(seed) => Server::with_seed(self.cfg, now, seed),
            None => Server::new(self.cfg, now),
        };
        sv.set_protocol(proto);
        for (k, v) in self.cvars {
            sv.set_cvar(k, v);
        }
        if let Some(src) = self.script {
            sv.overlay_script(&format!("maps/mp/gametypes/{gametype}"), src);
        }
        if let Some(prep) = self.prep {
            prep(&mut sv);
        }
        sv.load_world(kept_world(&fs, &map, &bsp, proto));
        sv.load_scripts(fs).expect("load the scripts");
        (sv, now)
    }
}

/// `map`'s collision with its props as 1.1d clips it, then as 1.5b and UO do, without what
/// `gametype` unlinks. `usize::from(rules.v15())` picks one.
pub fn both_builds(fs: &vcod_common::pk3::Pk3Fs, map: &str, gametype: &str) -> [CollisionWorld; 2] {
    let path = fs.resolve_map(map).expect("map in the mounted paks");
    let bsp = vcod_common::bsp::parse(&fs.read(&path).unwrap()).unwrap();
    let props = vcod_common::props::static_models(fs, &bsp.entities);
    [Arith::Kept, Arith::Stored].map(|arith| {
        let world = CollisionWorld::with_statics(&bsp, &props, TraceBuild::server(arith));
        world.unlink_script_brushes(&bsp.entities, gametype);
        world
    })
}

/// `map`'s world for a server with bots: it names the map file, so the
/// graph is kept for the next run (`nav::testing::keep_graphs`).
pub fn kept_world(
    fs: &vcod_common::pk3::Pk3Fs,
    map: &str,
    bsp: &vcod_common::mapworld::MapWorld,
    p: &vcod_common::net::protocol::Cod1Wire,
) -> vcod_server::world::World {
    vcod_server::nav::testing::keep_graphs();
    let mut world = vcod_server::world::World::try_from_bsp(bsp, Some(fs), p).unwrap();
    world
        .collision
        .set_source(fs.map_checksum(map).unwrap_or(0));
    world
}

/// A capture recipe's `+set name value` pairs, in order, from the
/// fixture's `#` header lines: the cvars retail's server ran with.
pub fn recipe_sets(fixture: &str) -> Vec<(&str, &str)> {
    let mut sets = Vec::new();
    for l in fixture.lines().filter(|l| l.starts_with('#')) {
        let mut t = l.split_whitespace();
        while let Some(w) = t.next() {
            if w == "+set"
                && let (Some(name), Some(value)) = (t.next(), t.next())
            {
                sets.push((name, value));
            }
        }
    }
    sets
}

/// The source of the client probe `name`
/// (`gsc/tests/fixtures/semantics/client-probes/<name>.gsc`).
pub fn client_probe(name: &str) -> String {
    std::fs::read_to_string(format!(
        "../gsc/tests/fixtures/semantics/client-probes/{name}.gsc"
    ))
    .expect("the probe")
}

/// What the moving-shot captures' servers changed in a stock weapon file: no
/// spread and no gun kick, so a round leaves along the view from the muzzle.
/// Keys a file lacks are left out.
pub const STEADY_WEAPON: &[(&str, &str)] = &[
    ("adsSpread", "0"),
    ("adsSpreadProne", "0"),
    ("adsSpreadDucked", "0"),
    ("hipSpreadStandMin", "0"),
    ("hipSpreadDuckedMin", "0"),
    ("hipSpreadProneMin", "0"),
    ("hipSpreadMax", "0"),
    ("hipGunKickPitchMin", "0"),
    ("hipGunKickPitchMax", "0"),
    ("hipGunKickYawMin", "0"),
    ("hipGunKickYawMax", "0"),
    ("adsGunKickPitchMin", "0"),
    ("adsGunKickPitchMax", "0"),
    ("adsGunKickYawMin", "0"),
    ("adsGunKickYawMax", "0"),
];

/// Overlays `weapons/mp/<weapon>` with the stock file's
/// [`STEADY_WEAPON`] keys changed (`WEAPONFILE\key\value...`).
pub fn steady_weapon(fs: &mut vcod_common::pk3::Pk3Fs, weapon: &str) {
    let path = format!("weapons/mp/{weapon}");
    let stock = fs.read(&path).expect("the stock weapon file");
    let text = vcod_common::text::latin1(&stock);
    let mut parts: Vec<String> = text.split('\\').map(str::to_string).collect();
    let mut i = 1;
    while i + 1 < parts.len() {
        if let Some((_, v)) = STEADY_WEAPON.iter().find(|(k, _)| *k == parts[i]) {
            parts[i + 1] = v.to_string();
        }
        i += 2;
    }
    fs.overlay(&path, parts.join("\\").into_bytes());
}

/// How long a probe gate runs the server before its client connects. The probe's watcher
/// sleeps a second before it polls for a player: one who joins at once spawns before the
/// first poll, and his idle clip is that much further on (cod11-movers.md 15).
pub const PROBE_JOIN_MS: i64 = 1500;

/// A spawn as `(origin, angles)`, as `Server::pin_spawns` takes it.
pub type SpawnAt = ([f32; 3], [f32; 3]);

/// mp_carentan dm spawn points the two-client tests stand on. The stock script draws its pick off `holdrand`,
/// which retail seeds from the clock (map-cycle doc 4.8), so a test that
/// needs a given spot pins it ([`pin_spawns_at`]).
pub const CARENTAN_NORTH: SpawnAt = ([426.0, 2158.0, 160.125], [0.0, 270.0, 0.0]);

pub const CARENTAN_SOUTH: SpawnAt = ([296.0, -1280.0, 2.6540375], [0.0, 90.0, 0.0]);

pub const CARENTAN_EAST: SpawnAt = ([1872.0, 928.0, -23.54245], [0.0, 180.0, 0.0]);

/// Each slot's playing spawns in order (`Server::pin_spawns`); past them
/// the script picks.
pub fn pin_spawns_at(sv: &mut Server, slots: &[&[SpawnAt]]) {
    sv.pin_spawns(
        slots
            .iter()
            .map(|s| s.iter().copied().map(Some).collect())
            .collect(),
    );
}

/// Slot 0 north, slot 1 south, then east on his respawn.
pub fn pin_carentan_pair(sv: &mut Server) {
    pin_spawns_at(sv, &[&[CARENTAN_NORTH], &[CARENTAN_SOUTH, CARENTAN_EAST]]);
}

/// The origin and angles of the first `PROBE spawnat` row whose key holds `who`.
pub fn spawn_at(text: &str, who: &str) -> Option<SpawnAt> {
    let mut rows = text.lines().filter(|l| !l.starts_with('#'));
    rows.find_map(|l| {
        let (_, row) = l.split_once("PROBE spawnat ")?;
        let words = row.split([' ', '(', ')', ',']).filter(|w| !w.is_empty());
        let words: Vec<&str> = words.collect();
        let (key, pose) = words.split_at(words.len().checked_sub(6)?);
        let v = |i: usize| pose[i].parse::<f32>().expect("a spawnat number");
        key.contains(&who)
            .then(|| ([v(0), v(1), v(2)], [v(3), v(4), v(5)]))
    })
}

/// A map's `mp_*spawn*` entities as `(origin, angles)`.
pub fn spawn_points(fs: &vcod_common::pk3::Pk3Fs, map: &str) -> Vec<([f32; 3], [f32; 3])> {
    let path = fs.resolve_map(map).expect("map in the mounted paks");
    let bsp = vcod_common::bsp::parse(&fs.read(&path).unwrap()).unwrap();
    vcod_common::bsp::entity_blocks(&bsp.entities)
        .filter(|e| {
            e.get("classname")
                .is_some_and(|c| c.starts_with("mp_") && c.contains("spawn"))
        })
        .filter_map(|e| {
            let origin = vcod_common::bsp::parse_vec3(e.get("origin")?)?;
            let angles = match (e.get("angles"), e.get("angle")) {
                (Some(a), _) => vcod_common::bsp::parse_vec3(a)?,
                (None, Some(y)) => [0.0, y.parse().ok()?, 0.0],
                (None, None) => [0.0; 3],
            };
            Some((origin, angles))
        })
        .collect()
}
