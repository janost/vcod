//! The CoD2 1.3 soak on the CoD4 soak's harness (`super::cod4_sweep`;
//! docs/dev/testing.md, "Soaks"), `client_tools`' `cod2_soak`, a map a process
//! through `tools/cod2_soak.sh`.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::Instant;

use anyhow::Context;
use vcod_common::pk3::Pk3Fs;
use vcod_server::cod2::{Cod2Config, Cod2Game, Cod2Server};

use super::cod4_sweep::{BOTS, Game, SOAK, Sample, rotation, soak};
use crate::play::rig::{Rig, SIZE};

const GAMETYPES: [&str; 5] = ["dm", "tdm", "sd", "ctf", "hq"];

/// See the module doc.
pub fn cod2_soak() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        return;
    };
    soak(&Cod2 { fs }, &GAMETYPES, SOAK, "cod2-soak");
}

/// CoD2 1.3 under the run.
pub(super) struct Cod2 {
    pub(super) fs: Pk3Fs,
}

/// vcod-server on `map` under `gametypes[0]`, the rest in its rotation, each for `minutes`.
pub(super) fn server(map: &str, gametypes: &[String], minutes: f32) -> anyhow::Result<Cod2Server> {
    let fs = Rc::new(vcod_common::testing::cod2_fs().context("COD2_DIR")?);
    let mut sv = Cod2Server::new(
        Cod2Config {
            map: map.into(),
            gametype: gametypes[0].clone(),
            hostname: "soak".into(),
            max_clients: 12,
            gametype_script: None,
        },
        7,
        Instant::now(),
    );
    sv.exec_default_cfg(&*fs);
    let minutes = minutes.to_string();
    let mut sets: Vec<(String, String)> = vec![("sv_pure".into(), "0".into())];
    for g in GAMETYPES {
        sets.push((format!("scr_{g}_timelimit"), minutes.clone()));
    }
    // One round of sd, as long as the level.
    sets.push(("scr_sd_roundlimit".into(), "1".into()));
    sets.push(("scr_sd_roundlength".into(), minutes));
    sets.push(("sv_mapRotation".into(), rotation(map, gametypes)));
    for (k, v) in &sets {
        sv.set_cvar(k, v);
    }
    sv.load(Some(fs))?;
    Ok(sv)
}

impl Game for Cod2 {
    type Module = Cod2Game;

    /// Every `maps/mp/mp_*.d3dbsp` the stock iwds hold.
    fn stock_maps(&self) -> Vec<String> {
        let mut maps: Vec<String> = self
            .fs
            .find_maps()
            .into_iter()
            .filter(|m| m.starts_with("mp_"))
            .collect();
        maps.sort();
        maps
    }

    fn start(
        &self,
        map: &str,
        gametypes: &[String],
        minutes: f32,
    ) -> anyhow::Result<(Cod2Server, Vec<usize>)> {
        let mut sv = server(map, gametypes, minutes)?;
        let slots = sv.add_bots(BOTS);
        if let Some(b) = sv.bots_mut() {
            b.wait_for_graph();
        }
        Ok((sv, slots))
    }

    fn join(&self, map: &str, addr: SocketAddr) -> anyhow::Result<Rig> {
        Rig::cod2(map, addr, SIZE)
    }

    fn server_id(sv: &Cod2Server) -> i32 {
        sv.server_id()
    }

    fn sample(
        sv: &mut Cod2Server,
        slots: &[usize],
        holds: &HashMap<usize, bool>,
    ) -> Option<Sample> {
        use vcod_cod2::pmove::{ef, pm_type, pmf};
        let level = sv.level()?;
        // `endMap` puts every player in the intermission.
        let ended = level
            .players
            .iter()
            .flatten()
            .any(|p| p.ps.pm_type == pm_type::INTERMISSION);
        let bodies = slots
            .iter()
            .filter_map(|&slot| {
                let p = level.players.get(slot)?.as_ref()?;
                let live = p.ps.pm_type == pm_type::NORMAL && !ended;
                let at = live.then_some(p.ps.origin);
                // Frozen by the script or on a mounted gun: still on purpose.
                let stays = p.ps.pm_flags & pmf::FROZEN != 0 || p.ps.e_flags & ef::TURRET != 0;
                Some((
                    slot,
                    at,
                    stays || holds.get(&slot).copied().unwrap_or(false),
                ))
            })
            .collect();
        Some(Sample {
            state: if ended { "intermission" } else { "playing" }.into(),
            ended,
            errors: level.rt.aborts(),
            bodies,
        })
    }
}
