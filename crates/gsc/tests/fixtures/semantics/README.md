# Semantics A/B fixtures

`probe_*.gsc` are gametype scripts run on the retail 1.1d Linux dedicated
server. `retail-captures.txt` is what retail printed, one `# <probe>` section
per file. `semantics_ab.rs` runs the same files through `vcod-gsc` and diffs.
When the two disagree, retail is right.

Re-capture with:

```
COD_DIR=... tools/capture_probes.sh > crates/gsc/tests/fixtures/semantics/retail-captures.txt
```

Six things about the retail side shape these files, all learned the hard
way:

- **`logPrint` is the only output channel.** A dedicated server with no
  clients shows nothing from `print` or `println`, even with `developer 1`;
  `iPrintLn` needs a client to send to. `logPrint` goes to `games_mp.log`,
  which is what `tools/run_probe.sh` reads, stripping the engine's leading
  `m:ss` stamp.
- **A script runtime error kills the whole server.** That is why each group
  is its own file: one fatal expression would cost every measurement after
  it. A probe that dies is still a measurement, recorded as
  `PROBE_FATAL <message>`.
- **A gametype needs a one-line `.txt` description file** beside the `.gsc`
  or the engine refuses to load the map. `run_probe.sh` writes one.
- **A script *compile* error is not a script *runtime* error, and it is
  worse: nothing before it in the same file runs either.** `game.foo = 1`
  and `level["k"] = "v"` both die with a `******* script compile error
  *******` block, not the runtime-error block above, because retail's
  compiler statically knows `level`/`game`'s access mode and rejects the
  wrong one before `main()` starts. `run_probe.sh` prints the console's
  `ERROR:` line as `PROBE_ERROR script compile error`, and that line alone is
  the section; `semantics_ab.rs` then requires vcod's compiler to refuse the
  file too. Keep a construct that might be a *compile*-time rejection alone
  in its own file, same as a fatal runtime one, or it costs every
  measurement in the file, not just the ones after it
  (`probe_game_dotwrite.gsc`, `probe_level_bracket.gsc`,
  `probe_self_bracket.gsc`).
- **The engine caps loose gametype scripts at 31 and fails over to `dm`
  without a word.** Past that count the console prints `Too many game type
  scripts found! Only loading the first 31` once, and any gametype outside
  the kept set loads as `g_gametype is not a valid gametype, defaulting to
  dm` — no `PROBE_FATAL`, no probe output at all, since `dm`'s own
  bootstrap never calls the missing script's `logPrint`s. Before `run_probe.sh` printed
  `PROBE_ERROR`, that was also what a compile error looked like, produced
  here for a reason that has nothing to do with the script. The homepath is what accumulates them: `run_probe.sh`
  copies each probe into `main/maps/mp/gametypes/` and used to leave it
  there, so every probe ever captured piled up against a corpus that is
  itself at 31 files. This is what happened to `probe_truthy_num`,
  `probe_truthy_undef` and `probe_truthy_vec` in a prior regeneration: their
  sections came back empty, but re-running each alone against a homepath with
  the stale `probe_*.gsc`/`.txt` files cleared out reproduced their real,
  non-empty measurements exactly. `run_probe.sh` now
  deletes the loose `probe_*` files before installing its own, so a run
  never sees more than one; a capture taken by anything else still wants
  the homepath cleared first, and an unexpectedly empty section stays
  suspect until the raw console (not just `run_probe.sh`'s filtered output)
  has been checked for "is not a valid gametype".

- **`capture_probes.sh` passes no engine arguments, so a probe that needs
  one is captured by hand.** `run_probe.sh` forwards anything after the map
  to the engine, but the batch script calls it with the map alone. The three
  `probe_persist_*` probes end the map they run on and need
  `+set sv_mapRotation "gametype <probe> map mp_pavlov map mp_pavlov"` for
  the engine to have something to load next, so their sections in
  `retail-captures.txt` were taken one at a time with
  `PROBE_SECS=40 tools/run_probe.sh <probe> mp_pavlov +set sv_mapRotation ...`
  and pasted in at their sorted position. `probe_hostname` was taken the
  same way with `+set sv_mapRotation "gametype probe_hostname map
  mp_brecourt"`. A regeneration of the whole file through
  `capture_probes.sh` drops them; put them back the same way.

Probes emit `PROBE at <name>` before an expression that might be fatal, so a
run that dies names what killed it.

`probe_ents` measures `getentarray`'s return order and the entity numbers
behind it, and needs real map entities, so it does not run here. It runs in
`crates/server`, against the object model and a real `mp_pavlov` load, and
diffs this same file. `every_probe_file_and_capture_section_are_paired`
keeps the split honest: a probe file and a capture section exist for each
other, and the section skipped into `crates/server` is named by that
crate's test.

Its order is settled: ascending entity number, which is BSP entity lump
order. `mp_pavlov`'s four `script_origin` blocks sit at lump indices 2, 3, 4
and 344 as auto5, auto4, auto3, auto6, exactly what retail returned
(`docs/research/cod11-gsc-object-model.md` section 10).

The numbers are settled too: retail numbers those four 73, 74, 75 and 298,
and vcod matches. The 298 is the point: five `spawns` classnames free the
entity their `SP_` function was handed, `G_Spawn` reuses the slot at once,
and their blocks consume no entity number. Sections 13 and 14 of
`docs/research/cod11-gsc-object-model.md` have the measurement.

`probe_delete` and `probe_bootstrap` are skipped into `crates/server` too,
each for its own reason, given with the probe below.

Five more probes measure what the configstring capture in
`crates/server/tests/configstrings_ab.rs` cannot answer:

- `probe_bool` asks whether `true` and `false` are literals. They are the
  ints 1 and 0, and unlike every keyword they are case-sensitive: `TRUE`
  reads back `undefined`, so the probe ends on the fatal concatenation of
  one and the case measurement goes last on purpose.
- `probe_bootstrap` orders the map's and the gametype's `main()` and checks
  whether a bare `thread f()` runs its target to the first `wait` before the
  caller continues. On mp_pavlov, `bootstrap_game_allies` comes back
  `undefined` at the gametype's own `main()` — the map's `main()`, which
  sets `game["allies"] = "russian"`, has not run yet — but
  `bootstrap_startgametype_allies` is `russian` by the time
  `Callback_StartGameType` fires, so the map's `main()` runs between the
  two. `bootstrap_thread_ran_inline` comes back `after`: the thread ran to
  completion before the caller's next line. It runs in `crates/server`
  because the key it reads is set by the real `mp_pavlov.gsc`, so its
  `ScriptSource` has to be the pak-backed one with the probe overlaid on the
  gametype path, which this file's stub-everything-else `ProbeSource` cannot
  be.
- `probe_cvar` measures `setCvar`/`getCvar` round-tripping, `getCvarInt`/
  `getCvarFloat` coercion of unset and non-numeric cvars, cvar name case
  (insensitive), `getTime`'s sign and `randomInt`'s upper bound (`randomInt(1)`
  never returns 1).
- `probe_not_string` measures unary `!` on `"1"` and `"0"` (both succeed:
  `0` and `1`) and on `!getCvar("scr_allow_fg42")`, which comes back `1` —
  stock `scr_allow_fg42` is falsy, so `_teams::restrictPlacedWeapons`
  deletes the map's placed fg42 weapons on a stock server. `!""` is a
  separate, fatal case (`cannot cast "" to bool`, same family as
  `probe_truthy`'s `if ("a")`) and lives alone in `probe_not_empty_string`,
  since the original single-file version put `!""` ahead of the `getCvar`
  case and retail's death there erased the fg42 answer entirely — the
  order within `probe_not_string.gsc` (`!"1"`, `!"0"`, then `!getCvar`) is
  load-bearing, not incidental.
- `probe_delete` measures the deferred-free window: `delete()` does not drop
  the entity from `getEntArray` or its count immediately, a spawn right
  after `delete()` gets a fresh entity number rather than reusing the
  just-deleted one, and after a 150 ms wait the count reflects the free
  having landed and a later spawn reuses the earlier freed number ahead of
  a more recently freed one. That is consistent with either a
  lowest-number-first free list or a plain FIFO (oldest-freed-first) one —
  the probe's two deletions happened in number order, so it cannot tell
  the two policies apart. It runs in `crates/server` for `probe_ents`'
  reason: the entity numbers it prints and the counts it compares only mean
  anything against a real `mp_pavlov` load.

`probe_stale_handle` measures what a handle to a deleted entity or a
destroyed hudelem reads: live through `delete()`'s 100 ms window, then
`isDefined` 0 and unequal to whatever takes the slot next, equal only to its
own copies; a hudelem is dead as soon as `destroy()` returns. The six
`probe_stale_ent_*`/`probe_stale_hud_*` probes are one fatal case each (a
field read, a field write, a method call), since each kills the retail
server. All seven run in `crates/server` for `probe_delete`'s reason, the
object table, without its map.

The three `probe_persist_*` probes measure what a map end leaves behind:
`game[]`, `level` and a spawned entity held in `game[]`, across
`map_restart(true)`, `exitLevel(false)` and `exitLevel(true)`. Each runs its
`main()` twice -- the engine runs the gametype's `main()` again on the new
map -- and a cvar, not `game[]`, is what tells the two passes apart, since
`game[]` is the thing under test and a guard that did not survive would put
the server in a reload loop. All three run in `crates/server` for a fourth
reason on top of `probe_ents`': ending a level takes an engine, and
`Server` is where the console, the rotation and `map_restart` live.

`probe_self` asks whether a call written without a receiver keeps the
caller's `self`. It does, through a plain call, a `[[f]]()` call and a
`thread` call alike. That is what makes the client callbacks work at all:
`_callbacksetup.gsc` reaches every gametype callback as
`[[level.callbackPlayerConnect]]()`, with no receiver, and `dm.gsc`'s
`Callback_PlayerConnect` opens on `self.statusicon`. The receiver is `level`
rather than a spawned entity so the probe needs no object table and runs in
this crate.

`client-probes/` holds probes that need a connected client or differ per
build, so `capture_probes.sh` and `semantics_ab.rs` leave them out. Its
README says how to run one.

`probe_notify_frame`, `probe_wait0_yield` and `probe_wait0_loop` measure the
order a frame's threads resume in, against a frame counter a ticker bumps or
against each other's log lines: earliest due first, then the last queued
first, so a `wait 0` resumes at once and a notify's waiters resume after the
notifier's step in start order (`docs/research/cod11-gsc-language.md`, the
thread pick paragraph). `probe_wait0_loop` bounds its loop at a thousand
turns on purpose: an unbounded `for(;;) wait 0;` never lets a retail frame
end, printing the engine's `potential infinite loop` warning about once a
second at either `developer` setting, so the server never reaches the next
`logPrint` and the capture would be empty. That run was taken by hand, with
`developer 0`, and is described in the same paragraph rather than captured
here.

`probe_notify_twice` notifies one event twice and two events back to back in
one step: a waiter woken by the first does not run before the second, so the
second reaches nobody. Captured on 1.1d and UO 1.51b, which print the same
lines (`docs/research/cod11-gsc-language.md` section 9).
