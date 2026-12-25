# Probes outside the paired set

`tools/capture_probes.sh` runs each `../probe_*.gsc` without a client, and
`semantics_ab.rs` pairs it with its section of `retail-captures.txt`. The
probes here do not fit that: most need a connected client, a few print
different lines on each build. Their output is a fixture that a test in
`crates/server` or `crates/common` reads, or stands in the research doc that
the script's header names.

No client, but a different answer on each build:

- `probe_switch_dev0`, `probe_switch_late`, `probe_switch_scope`: `developer
  0` (`PRE_MAP_ARGS='+set developer 0'`, or `+set developer 0` in the CoD2
  script).
- `probe_restartgt`: rcon sets between its loads (`cod11-map-cycle.md`
  5.5.1).
- `probe_scriptgt`: `PROBE_CONSOLE` keeps the console it reads (5.5.2).
- `probe_infocvar`: read over `getstatus` and rcon while it runs
  (`tools/oob_poll.py`, 5.5.2).

## Running one

A capture's header has the commands that made it. What it leaves out, or a
probe without a capture, stands in the script's header as `Run:`, in short
form:

- First the server: the variables before `tools/run_probe.sh
  client-probes/<probe>` and the words after it, the map first. A header
  without one means the defaults of `run_probe.sh` (25 s, port 28970).
- Then each client: when it starts, counted from the one before, and what
  follows `cargo run -p vcod -- --net-probe 127.0.0.1:28970`.

So `Run: SECS=60, mp_pavlov +set probe_x 1. 8 s later --probe-team axis
--probe-secs 40` is

```
SECS=60 tools/run_probe.sh client-probes/<probe> mp_pavlov +set probe_x 1
# 8 s later, in a second shell:
cargo run -p vcod -- --net-probe 127.0.0.1:28970 --probe-team axis --probe-secs 40
```

- 1.5 and United Offensive: `COD_VERSION=1.5` or `uo` with that install as
  `COD_DIR`, and `--game-dir <install>` (UO: also `--mod-dir uo`) on the
  clients.
- `COD_LNXDED_HOME`, when set, is absolute and holds no `+`: the engine splits
  its command line on it.
- Against ours: `vcod-server <map> --gametype-script <script>`, with `--set
  name=value` for each `+set`. A debug build's waits run long.
- A client that saves a fixture overwrites the committed one: move it to
  `tmp/` and restore the directory after a run against ours.

Retail's raw lines behind the tables of `cod11-combat.md` 2.4, 4.4, 5.6, 5.7,
13.5, 14.4 to 14.7 and `cod11-movers.md` 12 are in this file at 3d5a0e8a4.

## Modes that left the probe

These `--net-probe` modes are closed: a gate replays what each one captured.
The recipes that name them, in the script and fixture headers and in the
research docs, run at commit `33aed57a1`, the last on master that has the
modes. The gsc halves stay here. Fixtures are under
`crates/server/tests/fixtures/`, `net/` under `crates/common/tests/fixtures/`.
The last column lists the builds whose answer nobody captured; "ran" means a
run left no fixture. `--probe-moves` stays: `tools/cod1_retail_demo.sh` walks
it.

| Flag | Fixtures | Never captured |
|---|---|---|
| `--probe-plant`, `--probe-defuse` | `playerstate/mp_carentan-sd-{plant-attacker,defuse-defender}.txt`, `triggers/mp_carentan-sd-lookat.txt`, `net/*-sd-far.bin` | 1.5, UO |
| `--save-pickup` | `items/mp_carentan-dm-pickup{,-script}.txt` | 1.5, UO |
| `--probe-triggers` | `triggers/mp_pavlov-dm-triggers.txt` (the server's log) | 1.5, UO |
| `--save-motion` | `playerstate/{mp_carentan,mp_pavlov}-dm-motion.txt` | 1.5, UO (ran) |
| `--save-entities`, `--probe-pvs` | `entities/{mp_carentan-dm,mp_carentan-dm-players,mp_pavlov-dm}.txt` | 1.5, UO (`--probe-pvs` ran) |
| `--save-slope` without a script, `--probe-slope` | `playerstate/mp_carentan-dm-slope-{8,25}ms.txt`; the walkers of `net/*-demo*.bin` and `net/demo*.dm_*` | 1.5, UO |
| `--save-mapchange` | `netchan/mp_carentan-dm-mapchange.txt` | 1.5, UO |
| `--save-roundrestart` | `netchan/mp_carentan-sd-roundrestart-{shooter,target}.txt` | 1.5, UO |
| `--save-shock` | `shellshock/mp_carentan-dm-shock{,-client}.txt` | 1.5, UO |
| `--probe-pitch-flip` | `turret/mp_carentan-dm-pitch-ease.txt` (the server's log) | 1.5, UO |
| `--save-bump`, `--probe-bump-target` | `playerstate/mp_carentan-dm-bump-*{walker,script}.txt` | the overlap runs on UO, the one at the wall on 1.5 |
| `--probe-ladder`, `--save-ladder` | `playerstate/mp_ship-dm-ladder*.txt` | the crow's nest on 1.5, UO |
| `--probe-weapsel` | `playerstate/mp_carentan-dm-weapsel-raise.txt`; the shooters of `net/*-panzer{,-wall}.bin` and `net/*-uo-{flame,bazooka,bazooka-draw}.bin` | 1.5, UO (ran) |
| `--save-turret`, `--probe-turret-target-ms` | `turret/mp_carentan-dm-turret*.txt`, `turret/mp_carentan-dm-pitch-ease.txt`, `seatspawn/mp_carentan-turret{,-uo}.txt`, `net/*-{15-turret,uo-turret,turret-hit}.bin` | none |
| `--save-legs` | `movers/mp_carentan-dm-{legs,torso,both,jump}*.txt` but the `-gdb` ones | `stopgo` on 1.1 |
| `--save-combat` | `playerstate/{mp_carentan,mp_pavlov}-dm-combat.txt`, `playerstate/mp_carentan-dm-combat-15*.txt`, `playerstate/mp_cassino-dm-combat-uo*.txt`; the shooter of `net/*-uo-quake.bin` | none |
| `--save-ads` | `playerstate/{mp_carentan,mp_pavlov}-dm-ads.txt`, `playerstate/mp_carentan-tdm-ads-sniper.txt` | 1.5, UO |
| `--save-lean` | `playerstate/mp_carentan-tdm-lean.txt` | 1.5, UO |
| `--save-grenade` | `playerstate/mp_carentan-tdm-grenade{,-knock}.txt` | 1.5, UO (ran) |
| `--probe-melee`, `--probe-grenade`, `--probe-grenade-death` | `playerstate/mp_carentan-tdm-{melee,grenade,grenade-death}-{shooter,target}.txt` (the headers name `--save-hit` and `--probe-target` alone) | 1.5, UO |
| `--probe-sway` | none, the table is `cod11-combat.md` 15.6 | 1.5, UO |
| `--probe-killcam`, `--probe-killcam-skip-ms` | none, the readings are `cod11-spectator-follow.md` 12 | 1.5, UO |
| `--probe-prone` | `playerstate/mp_carentan-dm-slope-8ms-prone-{mound,street}-1.1.txt` | 1.5, UO |
| `--probe-turns` | `playerstate/mp_carentan-dm-slope-8ms-turns-*.txt` | UO |
| `--probe-sprint` | `playerstate/mp_carentan-dm-slope-8ms-sprint-uo.txt` | none (UO's alone) |
| `--probe-autofire` | `playerstate/mp_carentan-dm-slope-8ms-{gunkick,autofire,springfield-held}-*.txt` | none |
| `--probe-talk` | `playerstate/mp_carentan-dm-slope-8ms-talk-*.txt` | none |
| `--probe-moveshot` | `playerstate/mp_carentan-dm-slope-8ms-moveshot-*.txt` | 1.1 |
| `--probe-pronemove` | `playerstate/mp_carentan-dm-slope-8ms-pronemove-*.txt` | none |
| `--probe-uofoot` | `playerstate/mp_foy-dm-slope-8ms-uofoot-*.txt` | none (UO's alone) |
| `--probe-uoturret`, `--probe-uoturret-crouch` | `playerstate/mp_carentan-dm-slope-8ms-uoturret-*.txt` | 1.1; standing on 1.5 |
| `--probe-crouchjump`, `--probe-crouchjump-stand` | `playerstate/{mp_cassino,mp_streets}-dm-slope-*ms-crouchjump-*.txt` | 1.1, 1.5 |
| `--probe-patchwalk` | `playerstate/mp_carentan-dm-slope-8ms-patchwalk-*.txt` | none |
| `--probe-uo-weapon arty`, `smoke`, `mg` | `net/*-uo-{arty,smoke,mg,satchel}.bin` | none (UO's alone) |
