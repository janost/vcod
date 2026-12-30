//! Fixture writers the modes share. Every write goes through
//! [`write_fixture_file`] or [`write_capture`], which refuse to replace a
//! fixture.

use super::join::SPAWN_SETTLE;
use super::*;
use vcod_common::net::msg::PsField;

/// How the run's captures are written.
pub(super) struct Save<'a> {
    /// `--capture-tag`.
    pub(super) tag: Option<&'a str>,
    /// `--overwrite-fixture`.
    pub(super) overwrite: bool,
    /// Why the server's drop cut the run short: such a capture says so and
    /// replaces no fixture, whatever `overwrite` says.
    pub(super) dropped: Option<String>,
    /// Where a capture goes that must not replace a fixture.
    pub(super) keep: &'a std::path::Path,
}

/// Disconnects and writes the binary pair, if the run captured one.
/// `save_snapshots` alone replaces snapshots.bin only and sends the gamestate
/// to tmp/; a `--capture-tag` names a pair of its own.
pub(super) fn finish_probe(
    client: &mut NetClient<UdpTransport>,
    save_fixture: bool,
    save: &Save,
) -> anyhow::Result<()> {
    client.disconnect();
    let Some(cap): Option<SnapshotCapture> = client.take_capture() else {
        return Ok(());
    };
    println!(
        "captured {} snapshot message(s); serverTime {:?}..{:?}",
        cap.count,
        cap.times.first(),
        cap.times.last()
    );
    let tagged = |path: &str| match path.strip_suffix(".bin") {
        Some(stem) => format!("{stem}{}.bin", tag_suffix(save.tag)),
        None => path.to_string(),
    };
    let mut gamestate = Ok(());
    if let Some(gs_bytes) = client.captured_gamestate() {
        // A refused gamestate must not cost the snapshots.
        gamestate = if save_fixture || save.tag.is_some() {
            write_capture(&tagged(&FIXTURE_PATH), gs_bytes, save)
        } else {
            std::fs::create_dir_all("tmp")
                .and_then(|()| std::fs::write(SCRATCH_PATH, gs_bytes))
                .map(|()| SCRATCH_PATH.to_string())
                .map_err(Into::into)
        }
        .map(|path| println!("gamestate: {} bytes -> {path}", gs_bytes.len()));
    }
    if cap.count == 0 {
        println!("no snapshots captured");
        return gamestate;
    }
    let path = write_capture(&tagged(&SNAP_FIXTURE_PATH), &cap.triples, save)?;
    println!(
        "snapshots: {} message(s), {} bytes -> {path}",
        cap.count,
        cap.triples.len()
    );
    gamestate
}

/// Directory `crates/server/tests/configstrings_ab.rs` reads its fixtures
/// from.
static CONFIGSTRINGS_FIXTURE_DIR: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../server/tests/fixtures/configstrings");

/// The map, gametype, client count and pureness come out of cs 0 (serverinfo)
/// itself.
pub(super) fn write_configstrings_fixture(
    configstrings: &[String],
    save: &Save,
) -> anyhow::Result<()> {
    let key = |k: &str| serverinfo_key(configstrings, k);
    let (out, written) = configstrings_text(configstrings);
    let path = write_fixture_file(
        &CONFIGSTRINGS_FIXTURE_DIR,
        &tagged_name(
            &format!("{}-{}", key("mapname"), key("g_gametype")),
            save.tag,
        ),
        &out,
        save,
    )?;
    println!("configstrings: {written} non-empty slots -> {path}");
    Ok(())
}

/// [`write_configstrings_fixture`]'s text and how many slots it holds.
fn configstrings_text(configstrings: &[String]) -> (String, usize) {
    let key = |k: &str| serverinfo_key(configstrings, k);
    let map = key("mapname");
    let gametype = key("g_gametype");
    let max_clients = key("sv_maxclients");
    let pure = key("sv_pure");

    let mut out = format!(
        "# Retail CoD {} dedicated server configstring table at gamestate.\n\
         # map {map}, g_gametype {gametype}, sv_maxclients {max_clients}, sv_pure {pure}, dedicated 1;\n\
         # cs 0 below holds the rest of the serverinfo cvars.\n\
         # Captured with tools/run_server.sh and --net-probe at debug level.\n\
         # One '<index> <value>' line per non-empty slot, ascending. Values are raw;\n\
         # a configstring cannot contain a newline, so no escaping is needed.\n\
         # 0 (serverinfo) and 1 (systeminfo) are recorded for provenance and excluded\n\
         # from the diff: they carry pak checksums and server config, not script output.\n",
        retail_build()
    );
    let mut written = 0;
    for (i, cs) in configstrings.iter().enumerate() {
        if !cs.is_empty() {
            out.push_str(&format!("{i} {cs}\n"));
            written += 1;
        }
    }
    (out, written)
}

/// Directory `crates/server/tests/playerstate_ab.rs` reads its fixtures from.
pub(super) static PLAYERSTATE_FIXTURE_DIR: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../server/tests/fixtures/playerstate");

/// Writes a text fixture as `dir/name`, refused when `name` leaves `dir`. A
/// dropped run's opens with why. Returns the path for the mode's summary line.
pub(super) fn write_fixture_file(
    dir: &str,
    name: &str,
    body: &str,
    save: &Save,
) -> anyhow::Result<String> {
    let path = fixture_path(dir, name)?;
    match &save.dropped {
        Some(why) => write_capture(&path, format!("# BROKEN {why}\n{body}"), save),
        None => write_capture(&path, body, save),
    }
}

/// `<stem>[-<tag>].txt`, the name every text fixture takes.
pub(crate) fn tagged_name(stem: &str, tag: Option<&str>) -> String {
    format!("{stem}{}.txt", tag_suffix(tag))
}

/// A cs 0 (serverinfo) value, `?` when cs 0 or the key is missing.
pub(super) fn serverinfo_key<'a>(configstrings: &'a [String], key: &str) -> &'a str {
    let serverinfo = configstrings.first().map(String::as_str).unwrap_or("");
    net::info_value_for_key(serverinfo, key).unwrap_or("?")
}

/// Refuses to land on a file that is there without `--overwrite-fixture`: the
/// directories hold retail's evidence. A refused capture is kept, and so is a
/// dropped run's, which is no refusal. Returns where the capture is.
fn write_capture(path: &str, out: impl AsRef<[u8]>, save: &Save) -> anyhow::Result<String> {
    let p = std::path::Path::new(path);
    if !p.exists() || (save.overwrite && save.dropped.is_none()) {
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(p, out)?;
        return Ok(path.to_string());
    }
    let kept = refused_copy(path, save.keep);
    let saved = kept
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&kept, out));
    if save.dropped.is_some() {
        saved?;
        return Ok(kept.display().to_string());
    }
    let kept = match saved {
        Ok(()) => format!("this capture is in {}", kept.display()),
        Err(e) => format!("keeping it in {} failed too: {e}", kept.display()),
    };
    anyhow::bail!(
        "{path} already exists; pass --overwrite-fixture to replace it, or \
         --capture-tag for a new name ({kept})"
    )
}

/// Where [`write_capture`] keeps a capture it would not write: `keep` and
/// the fixture's file name.
fn refused_copy(path: &str, keep: &std::path::Path) -> std::path::PathBuf {
    let name = std::path::Path::new(path)
        .file_name()
        .map_or_else(|| "capture.txt".into(), |n| n.to_os_string());
    keep.join(name)
}

/// `-<tag>` for a `--capture-tag`, empty without one.
fn tag_suffix(tag: Option<&str>) -> String {
    tag.map(|t| format!("-{t}")).unwrap_or_default()
}

/// The non-zero entries of a playerstate ammo array, as `index:value` pairs.
pub(super) fn nonzero_pairs(a: &[i16]) -> Vec<(usize, i16)> {
    a.iter()
        .enumerate()
        .filter(|&(_, &v)| v != 0)
        .map(|(i, &v)| (i, v))
        .collect()
}

pub(super) fn pairs_str(pairs: &[(usize, i16)]) -> String {
    if pairs.is_empty() {
        return "-".to_string();
    }
    csv(pairs.iter().map(|(i, v)| format!("{i}:{v}")))
}

/// Comma separated, each as `Display` prints it: a float reads back exactly.
pub(super) fn csv<T: ToString>(items: impl IntoIterator<Item = T>) -> String {
    let items: Vec<String> = items.into_iter().map(|i| i.to_string()).collect();
    items.join(",")
}

pub(super) fn vec_str(v: [f32; 3]) -> String {
    format!("{:.1},{:.1},{:.1}", v[0], v[1], v[2])
}

/// A sent usercmd as the `!cmd` lines carry it. The caller puts the line's head
/// before it and its extras after.
pub(crate) fn cmd_fields(c: &net::msg::UserCmd) -> String {
    format!(
        "st={} buttons={} wbuttons={} weapon={} up={} forward={} right={} angles={}",
        c.server_time,
        c.buttons,
        c.wbuttons,
        c.weapon,
        c.up,
        c.forward,
        c.right,
        csv(c.angles)
    )
}

/// Where `--save-scripted` writes.
static GAMETYPES_FIXTURE_DIR: vcod_common::manifest::ManifestPath =
    vcod_common::manifest_const!("/../server/tests/fixtures/gametypes");

/// The gametype is the stock name the gsc probe wraps.
pub(super) fn write_scripted_fixture(
    role: &str,
    configstrings: &[String],
    join: &JoinProbe,
    capture: &net::capture::ScriptedCapture,
    map: &str,
    save: &Save,
) -> anyhow::Result<()> {
    let probe_gt = serverinfo_key(configstrings, "g_gametype");
    let gametype = probe_gt.strip_prefix("probe_").unwrap_or(probe_gt);
    // Only a probe named after a stock gametype wraps that gametype's script.
    const STOCK: [&str; 9] = ["dm", "tdm", "sd", "re", "bel", "hq", "ctf", "dom", "bas"];
    let running = if STOCK.contains(&gametype) {
        format!("stock {gametype}.gsc under the gsc probe")
    } else {
        "the gsc probe".to_string()
    };
    let recipe = match gametype {
        "re" | "bel" => {
            "docs/research/cod11-gametypes-re-bel.md sections 7 (re) and 8 (bel) have the teams, roles and times."
        }
        _ => "The gsc probe's header has the teams, roles and times.",
    };
    let mut out = format!(
        "# Retail CoD {} dedicated server running {running}\n\
         # client-probes/{probe_gt}.gsc on {map}; this probe joined {}, weapon {}, role {role}.\n\
         # Three shells, the server first, then the two probes, the order the roles join in:\n\
         #   COD_LNXDED_HOME=<absolute, no '+'> PORT=<p> SECS=<s> \\\n\
         #       tools/run_probe.sh client-probes/<probe> <map>\n\
         #   cargo run -p vcod -- --net-probe 127.0.0.1:<p> --probe-team <team> \\\n\
         #       --save-scripted <role> --probe-secs <s>\n\
         # {recipe}\n\
         # One !gamestate per gamestate, one !cmd per serverCommand verbatim, a !sound after\n\
         # each `s` (and UO's announcer `S`) with the alias it names, and one !trace per snapshot whose rendering\n\
         # moved plus one a second (vcod_common::net::capture::trace_body has the format).\n\
         # ms is since the probe started. The probe sends `score` every 2 s, so every `b`\n\
         # here was asked for.\n",
        retail_build(),
        join.team,
        join.weapon
    );
    for l in &capture.lines {
        out.push_str(l);
        out.push('\n');
    }
    let path = write_fixture_file(
        &GAMETYPES_FIXTURE_DIR,
        &tagged_name(&format!("{map}-{gametype}-{role}"), save.tag),
        &out,
        save,
    )?;
    println!("scripted: {} lines -> {path}", capture.lines.len());
    Ok(())
}

/// The map and gametype come out of cs 0; the server settings line is fixed
/// text, not read off the server.
pub(super) fn write_playerstate_fixture(
    snap: &net::snapshot::Snapshot,
    configstrings: &[String],
    join: &JoinProbe,
    save: &Save,
) -> anyhow::Result<()> {
    let p = wire();
    let key = |k: &str| serverinfo_key(configstrings, k);
    let map = key("mapname");
    let gametype = key("g_gametype");

    let mut out = format!(
        "# Retail CoD {} dedicated server state after a stock menu join.\n\
         # map {map}, g_gametype {gametype}, joined {}, weapon {}, dedicated 1,\n\
         # sv_maxclients 8, sv_pure 0, stock scr_* defaults, one client on the server.\n\
         # Captured with tools/run_server.sh and --net-probe --save-playerstate,\n\
         # {} s after the weapon menu was answered; snapshot #{}, serverTime {}.\n\
         # Values are the raw i32 wire words, floats as their bit patterns: the gate\n\
         # compares bits and a rendered float loses them.\n\
         # [playerstate] is Protocol::player_fields order; [entity] is the probe's\n\
         # own client entity in Protocol::entity_fields order, or a comment saying so\n\
         # when retail sent none; [servercommands] is every serverCommand retail sent\n\
         # after the gamestate, verbatim and in order.\n",
        retail_build(),
        join.team,
        join.weapon,
        SPAWN_SETTLE.as_secs(),
        snap.message_num,
        snap.server_time
    );

    out.push_str("[playerstate]\n");
    for (f, v) in p.player_fields.iter().zip(&snap.ps.fields) {
        out.push_str(&format!("{} {v}\n", f.name));
    }

    out.push_str("[entity]\n");
    let self_num = snap.ps.get(p, PsField::ClientNum) as u32;
    let self_ent = snap.entities.get(&self_num);
    match self_ent {
        Some(ent) => {
            for (f, v) in p.entity_fields.iter().zip(&ent.fields) {
                out.push_str(&format!("{} {v}\n", f.name));
            }
        }
        None => out.push_str("# retail sent no self-entity\n"),
    }

    out.push_str("[servercommands]\n");
    for cmd in &join.commands {
        out.push_str(cmd);
        out.push('\n');
    }

    let path = write_fixture_file(
        &PLAYERSTATE_FIXTURE_DIR,
        &tagged_name(&format!("{map}-{gametype}"), save.tag),
        &out,
        save,
    )?;
    println!(
        "playerstate: {} fields, {}, {} serverCommands -> {path}",
        snap.ps.fields.len(),
        match self_ent {
            Some(_) => "self-entity present",
            None => "no self-entity",
        },
        join.commands.len(),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_refuses_to_replace_a_fixture() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("items/mp_carentan-tdm-ads-sniper.txt");
        let path = path.to_str().unwrap();

        let keep = dir.path().join("tmp");
        let run = |overwrite, dropped: Option<&str>| Save {
            tag: None,
            overwrite,
            dropped: dropped.map(str::to_string),
            keep: &keep,
        };
        let write = |out: &str, overwrite| write_capture(path, out, &run(overwrite, None));

        write("retail", false).expect("a name nothing holds yet");
        let err = write("ours", false).expect_err("the second write lands on the first");
        assert!(err.to_string().contains("--overwrite-fixture"), "{err}");
        assert_eq!(std::fs::read_to_string(path).unwrap(), "retail");
        let kept = keep.join("mp_carentan-tdm-ads-sniper.txt");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "ours");

        let half = |name| {
            let dir = dir.path().join("items");
            write_fixture_file(dir.to_str().unwrap(), name, "half", &run(true, Some("x")))
        };
        let at = half("mp_carentan-tdm-ads-sniper.txt").expect("a drop is no refusal");
        assert_eq!(std::path::Path::new(&at), kept, "a dropped retake");
        assert_eq!(std::fs::read_to_string(path).unwrap(), "retail");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "# BROKEN x\nhalf");
        let new = half("new.txt").unwrap();
        assert_eq!(std::fs::read_to_string(new).unwrap(), "# BROKEN x\nhalf");

        write("ours", true).expect("the flag says to");
        assert_eq!(std::fs::read_to_string(path).unwrap(), "ours");
    }

    /// The order the A/B gates read a `!cmd` line's fields in.
    #[test]
    fn a_cmd_line_carries_its_fields_in_order() {
        let c = net::msg::UserCmd {
            server_time: 1,
            buttons: 2,
            wbuttons: 3,
            weapon: 4,
            up: -5,
            forward: 6,
            right: -7,
            angles: [8, 9, 10],
            ..Default::default()
        };
        assert_eq!(
            cmd_fields(&c),
            "st=1 buttons=2 wbuttons=3 weapon=4 up=-5 forward=6 right=-7 angles=8,9,10"
        );
    }
}
