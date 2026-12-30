//! Every stock CoD2 MP map end to end (docs/dev/testing.md, "CoD2 map census"):
//! vcod-server loads it, the soaks' client joins a team on it, and a frame with
//! his gun and HUD is drawn from the first spawn. The table, frames and
//! warnings go to `VCOD_CENSUS_OUT` (default `tmp/cod2-map-census`).
//!
//! `COD2_DIR=... cargo run -p vcod --features testing --example client_tools --
//! cod2_map_census`, with a Vulkan adapter (lavapipe will do).
//! `VCOD_CENSUS_MAPS=mp_a,mp_b` limits the maps, `VCOD_CENSUS_SECS` sets the
//! seconds of play (6).

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Context;
use glam::Vec3;
use vcod_common::pk3::Pk3Fs;

use super::cod2_soak::{Cod2, server};
use super::cod4_sweep::{Game, LOG, SOAK, collect_log, env_list, env_num};
use crate::harness::{clk_sleep, run_held};
use crate::play::rig::Rig;
use crate::renderer::Frame;

const FRAME_SIZE: (u32, u32) = (640, 384);

/// Whether a warning names something the map asked for and did not get.
fn is_missing(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    [
        "not found",
        "missing",
        "no texture",
        "cannot",
        "can't",
        "failed",
        "no such",
    ]
    .iter()
    .any(|w| l.contains(w))
}

#[derive(Default)]
struct Row {
    map: String,
    /// Panics and hard failures, by stage.
    errors: Vec<String>,
    warn_client: usize,
    warn_server: usize,
    missing: usize,
    materials: usize,
    sky: bool,
    light_grid: bool,
    fog: bool,
    snapshots: usize,
    most_ents: usize,
    models: usize,
    particles: usize,
    frame: Option<FrameStats>,
    validation: usize,
    cell: Option<usize>,
    cells: (usize, usize),
    soups: (usize, usize),
    props: (usize, usize),
}

/// A cheap read of the frame: is anything there.
struct FrameStats {
    mean: f32,
    stddev: f32,
    /// Share of near-black pixels.
    black: f32,
    /// Share of the most common colour.
    flat: f32,
    /// Standard deviation of the lower half's luma, where the ground is.
    low_stddev: f32,
}

impl FrameStats {
    fn of(w: u32, h: u32, bgra: &[u8]) -> FrameStats {
        let luma = |p: &[u8; 4]| {
            0.114 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.299 * f32::from(p[2])
        };
        let px: Vec<f32> = bgra.as_chunks::<4>().0.iter().map(luma).collect();
        let stats = |v: &[f32]| {
            let n = v.len().max(1) as f32;
            let mean = v.iter().sum::<f32>() / n;
            let var = v.iter().map(|x| (x - mean) * (x - mean)).sum::<f32>() / n;
            (mean, var.sqrt())
        };
        let (mean, stddev) = stats(&px);
        let (_, low_stddev) = stats(&px[(w * h / 2) as usize..]);
        let mut colours: HashMap<[u8; 3], usize> = HashMap::new();
        for p in bgra.as_chunks::<4>().0 {
            *colours.entry([p[0], p[1], p[2]]).or_default() += 1;
        }
        let n = px.len().max(1) as f32;
        FrameStats {
            mean,
            stddev,
            black: px.iter().filter(|&&l| l < 8.0).count() as f32 / n,
            flat: colours.values().copied().max().unwrap_or(0) as f32 / n,
            low_stddev,
        }
    }

    /// What looks broken: all black, one colour (all sky or the clear),
    /// or nothing on the lower half.
    fn verdict(&self) -> Option<&'static str> {
        if self.black > 0.95 {
            Some("black")
        } else if self.flat > 0.9 || self.stddev < 2.0 {
            Some("flat")
        } else if self.low_stddev < 2.0 {
            Some("empty ground")
        } else {
            None
        }
    }
}

/// `f`'s error or panic, as `side`'s.
fn contained<T>(side: &str, f: impl FnOnce() -> anyhow::Result<T>) -> Result<T, String> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r.map_err(|e| format!("{side}: {e:#}")),
        Err(p) => Err(format!(
            "{side} panicked: {}",
            vcod_common::contain::message(&*p)
        )),
    }
}

/// The world's own facts, and the first spawn's eye and yaw in radians.
fn world(row: &mut Row, fs: &Pk3Fs, map: &str) -> anyhow::Result<(Vec3, f32)> {
    let data = fs
        .read(&format!("maps/mp/{map}.d3dbsp"))
        .context("no .d3dbsp")?;
    let w = vcod_cod2::world::from_bytes(&data)?;
    row.materials = w.materials.len();
    row.sky = w
        .materials
        .iter()
        .any(|m| m.surface_flags & vcod_cod2::collision::SURF_SKY != 0);
    row.light_grid = w.light_grid.is_some();
    row.fog = fs
        .read(&format!("maps/mp/{map}.gsc"))
        .and_then(|g| vcod_cod2::world::script_fog(&vcod_common::text::latin1(&g)))
        .is_some();
    let (origin, yaw) = vcod_common::bsp::find_spawn(&w.entities).context("no spawn")?;
    let eye = Vec3::from(origin) + Vec3::Z * 60.0;
    row.cell = vcod_common::vis::WorldVis::build(&w).cell_for_point(eye);
    Ok((eye, yaw.to_radians()))
}

/// Plays on `addr` for `secs` and draws a frame from the first spawn.
fn play(row: &mut Row, map: &str, addr: SocketAddr, secs: f32, out: &Path) -> anyhow::Result<()> {
    let mut rig = Rig::cod2(map, addr, FRAME_SIZE)?;
    let (eye, yaw) = world(row, &rig.fs, map)?;
    let mut vm = None;
    while rig.time < f64::from(secs) {
        clk_sleep(Duration::from_millis(16));
        (_, vm) = rig.frame()?;
        row.particles = row.particles.max(rig.fx.counts().0);
        let s = rig.sess.cod2().and_then(|c| c.session.as_deref());
        let s = s.context("no session")?;
        row.snapshots = s.stats.snapshots;
        if let Some(f) = s.frame() {
            row.most_ents = row.most_ents.max(f.snap.entities.len());
        }
        let bad = s.stats.parse_errors;
        anyhow::ensure!(bad == 0, "{bad} parse errors");
    }
    anyhow::ensure!(rig.spawned(), "never spawned");
    let fov = crate::camera::DEFAULT_FOV_DEG;
    let view = Frame::new(eye, (yaw, 0.0), fov, rig.r.aspect(), rig.time);
    rig.r.render(view, vm);
    row.models = rig.r.debug_counts().1;
    let vc = rig.r.vis_counts();
    (row.cells, row.soups, row.props) = (vc.cells, vc.soups, vc.props);
    let (w, h, bgra) = rig.r.read_offscreen().context("no frame")?;
    row.frame = Some(FrameStats::of(w, h, &bgra));
    let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
    ppm.extend(
        bgra.as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[2], p[1], p[0]]),
    );
    std::fs::write(out.join(format!("{map}.ppm")), ppm)?;
    rig.sess.shutdown();
    let errors = rig.errors.lock().unwrap();
    row.validation = errors.len();
    for e in errors.iter() {
        log::error!("VALIDATION {e}");
    }
    Ok(())
}

fn census_map(map: &str, secs: f32, out: &Path) -> Row {
    LOG.lock().unwrap().clear();
    let t0 = Instant::now();
    let (name, dir) = (map.to_string(), out.to_path_buf());
    let client = move |addr| {
        let mut row = Row::default();
        let played = contained("client", || play(&mut row, &name, addr, secs, &dir));
        row.errors.extend(played.err());
        row
    };
    let run = contained("server", || {
        let mut sv = server(map, &["dm".into()], SOAK.0)?;
        Ok(run_held(&mut sv, client, |_, _, _| true))
    });
    let mut row = run.unwrap_or_else(|e| Row {
        errors: vec![e],
        ..Row::default()
    });
    row.map = map.to_string();
    let log = std::mem::take(&mut *LOG.lock().unwrap());
    // The server runs on this thread.
    let here = std::thread::current().name().unwrap_or("").to_string();
    row.warn_server = log.iter().filter(|(thread, _)| *thread == here).count();
    row.warn_client = log.len() - row.warn_server;
    row.missing = log.iter().filter(|(_, l)| is_missing(l)).count();
    // Each distinct line once, with its count.
    let mut lines: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, l) in &log {
        *lines.entry(l).or_default() += 1;
    }
    let text: String = row
        .errors
        .iter()
        .map(|e| format!("ERROR {e}\n"))
        .chain(lines.iter().map(|(l, n)| format!("{n:>4} {l}\n")))
        .collect();
    let _ = std::fs::write(out.join(format!("{map}.log")), text);
    eprintln!("census: {map} in {:.1} s", t0.elapsed().as_secs_f32());
    row
}

fn table(rows: &[Row]) -> String {
    let mut t = String::from(
        "map            | warn c/s miss | mats sky grid fog | snaps ents models parts | \
         frame (mean sd black flat) | valid | cell cells soups props | errors\n",
    );
    let pair = |(a, b): (usize, usize)| format!("{a}/{b}");
    let yn = |b: bool| if b { "y" } else { "n" };
    for r in rows {
        let frame = match &r.frame {
            Some(f) => format!(
                "{:.0} {:.0} {:.2} {:.2}{}",
                f.mean,
                f.stddev,
                f.black,
                f.flat,
                f.verdict().map(|v| format!(" {v}")).unwrap_or_default()
            ),
            None => "-".into(),
        };
        t += &format!(
            "{:<14} | {}/{} {} | {} {} {} {} | {} {} {} {} | {} | {} | {} {} {} {} | {}\n",
            r.map,
            r.warn_client,
            r.warn_server,
            r.missing,
            r.materials,
            yn(r.sky),
            yn(r.light_grid),
            yn(r.fog),
            r.snapshots,
            r.most_ents,
            r.models,
            r.particles,
            frame,
            r.validation,
            r.cell.map_or("-".into(), |c| c.to_string()),
            pair(r.cells),
            pair(r.soups),
            pair(r.props),
            r.errors.join("; "),
        );
    }
    t
}

/// See the module doc.
pub fn cod2_map_census() {
    let Some(fs) = vcod_common::testing::cod2_fs() else {
        eprintln!("no COD2_DIR; skipped");
        return;
    };
    collect_log(log::LevelFilter::Warn);
    let out = std::env::var_os("VCOD_CENSUS_OUT").map_or_else(
        || PathBuf::from(vcod_common::manifest_path!("/../../tmp/cod2-map-census")),
        PathBuf::from,
    );
    std::fs::create_dir_all(&out).unwrap();
    let maps = env_list("VCOD_CENSUS_MAPS").unwrap_or_else(|| Cod2 { fs }.stock_maps());
    let secs = env_num("VCOD_CENSUS_SECS", 6.0);
    let rows: Vec<Row> = maps.iter().map(|m| census_map(m, secs, &out)).collect();
    let t = table(&rows);
    println!("{t}");
    std::fs::write(out.join("census.txt"), &t).unwrap();
    let bad: Vec<&str> = rows
        .iter()
        .filter(|r| {
            !r.errors.is_empty()
                || r.validation > 0
                || r.frame.as_ref().is_some_and(|f| f.verdict().is_some())
        })
        .map(|r| r.map.as_str())
        .collect();
    assert!(bad.is_empty(), "maps that failed: {bad:?}\n{t}");
}
