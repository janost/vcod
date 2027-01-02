# Traps already paid for

Each entry below cost a debugging session. Read All games and the section
for the game and area you are touching before you change it. The research
section an entry names holds the evidence.

Add an entry only for a rule that code or tests elsewhere have to follow: the
rule, its place in the code and what breaks, in at most five lines, with no
map spot, seed or statistic. A rule about one function goes on that function.

Research docs also mark a trap inline as `Trap:`, beside the fact it rests
on. Most of CoD2's and CoD4's sit there: their sections below point at them
by doc and section. Grep `Trap:` in the subsystem doc you were sent to.

- [All games](#all-games): script host and VM, assets, shaders, net, bots
- [CoD1 1.1 and 1.5](#cod1-11-and-15) (UO shares these unless its section
  says otherwise): wire, map cycle, movement and collision, combat and items,
  script, assets and rendering
- [United Offensive 1.51](#united-offensive-151): wire, vehicles, movement,
  rendering and sound, bots
- [CoD2 1.3](#cod2-13): wire, map cycle, movement, combat, script,
  rendering
- [CoD4 1.7](#cod4-17): wire, map cycle, movement, combat, script, HUD,
  rendering, bots

## All games

### Floats

- Simulation code calls the host's libm for every transcendental except
  `sinf` and `cosf` (`vcod_common::libm`, glibc 2.28's, cod4-pmove.md 13.2).
  The Windows and macOS builds therefore run movement and combat on another
  libm than the gates ran on, and a glibc update can move a gate by a bit.
  Pin a function the same way before a gate depends on its last bit.
- Every `vs_main` position is `@invariant`, so Mesa computes each operation
  it reads unfused, and an operation it shares with another output rounds
  that output differently in every game. A CoD1-only sprite step that read
  the entity's world normal moved CoD4 lighting by a byte at scattered
  pixels (GPU kit pack 8). Keep a new position term off the other outputs'
  operations; `renderer::tests::the_entity_position_reads_no_world_normal_operation`
  holds it for the normal.
- One builtin can round differently per build: `closer` keeps 1.1d's second
  distance on the x87 stack, rounds both on 1.5b, UO and CoD2, and neither
  on CoD4 (`CloserRounding`, cod11-gsc-object-model.md 9.2). Read every
  build's handler before binding a shared one by name.

### Script host and VM

- A game version's rule in the host, spawn, item, vote, field and print code
  reads a named `HostProfile` field (`game::profile`), never `profile.game`.
  The VM's rules go through `VmProfile` (`Vm::apply_profile`). The load picks
  the profile and `GameHost::new` takes it. A test that switches version calls
  `GameHost::set_profile`: a write to `defs` alone leaves the builtins and
  rules on the old version. `host.cod2()` panics on another game's host;
  `GameHost::new` and `set_profile` pick the `HostExt` arm off the game.
  Only files whose path names the game call it; shared code takes
  `as_cod2()` / `as_cod4()` (`shared_code_reaches_game_state_without_panicking`),
  and a builtin set's handlers run only on a host of the set's game.
- A builtin turns an entity into a client slot through
  `ClientSlot::of_entity` (`game::slot`), never by casting its number: a
  script entity's number is past the client arrays, and a command queued
  for it panicked the engine's drain (CoD2 `updateScores`). A queued server
  command takes a `Recipient`, so it can only name a real slot or every one.
- gsc folds case for identifiers, fields and paths, not for string values,
  array keys or event names (cod11-gsc-language.md 8). An engine notify takes
  its event from `intern_exact`: `intern_folded` gives the first spelling a
  script used, and the `waittill` on the right one hangs silently.
- Unary `!` and a condition read a string as the number it spells on CoD1 and
  UO (`!"0"` is 1, `if ("1")` passes; `""` or `"a"` is fatal). On CoD2 and
  CoD4 every string is an error there, and below `developer 1` the branch
  then runs, for `if ("0")` too (cod11-gsc-language.md 9.1.2).
- An array key is a string or an int in range, `%` takes two ints: a float is
  an error, not a cast. A division by 0 leaves 0 below `developer 1`.
- A float prints `%g`-style (`1e-05`, `1.23457e+06`), not Rust's format.
- `==` and `!=` between a string and a number compare as text on the CoD1
  games alone. On CoD2 and CoD4 the pair is an error that leaves undefined,
  so below `developer 1` the branch runs either way (`EqPairs`,
  cod11-gsc-language.md 9.1.4).
- A `case` is not `==`: it matches a key of its own type exactly, so
  `switch ("1")` misses `case 1:`, and a float key or an int past
  -0x7e0000..0x7fffff (the lower bound is per game) is an error but on 1.5b.
  A repeated label, `default` too, does not compile (`Op::SwitchKey`,
  `compile_switch`, cod11-gsc-object-model.md 9.3.1).
- An array is a value on every engine: `b = a; b[k] = v` leaves `a` alone.
  The VM flags an array stored a second time and copies it at the next write
  (`Heap::share`, `Heap::own`). A write path that skips the
  `EnsureArray*`/`OwnLocal` ops writes into every holder. CoD4's
  `CountPlayers` shared `level.players` that way and flooded
  `spawnPerFrameUpdate` (cod4-gsc.md 10). `a[0] = a` owns `a` before it
  reads the value, so `StoreIndex` stores a deep copy (`Heap::snapshot`)
  when the value holds the target: no array cycle exists. A struct cycle
  (`s.a = s`) is legal; the level carry (`lift_array`) and `scriptUsage`
  take each object once.
- The heap is swept at the end of `Vm::run_frame` (`Vm::collect`): a struct
  or array nothing reaches is freed and its id goes to the next allocation.
  A host that keeps one between frames names it in `Host::roots`; one left
  out later reads as some other object. `GameHost::roots` walks the object
  table (script structs, engine and client fields) and the two queued
  notify lists. A host holding an id in a Rust local across `run_frame`
  has the same bug.
- The same sweep frees strings built with `+` that nothing names
  (`Interner::intern_temp`, cod2-gsc-diff.md 3.7). One turns permanent when
  the host is handed it: a builtin's argument, an entity field write, a read
  through `Cx`. A host may keep any `Atom` it got that way. It must not keep
  one read through `Vm::heap()`, which does not pin. A builtin named in
  `GameHost::reads_text_only` gets its arguments unpinned, so its handler
  must not keep an argument's atom. A new VM path that hands a value to the
  host pins it (`Interner::pin`), or a host's cached atom later names other
  text.
- `Cx::spawn` runs a script thread before the calling builtin's next
  instruction. `Cx::spawn_then` adds `Host::spawn_returned` once that thread
  first suspends. Only a `Cx` handed to a builtin (or to `spawn_returned`)
  honours either: a spawn through `get_field`, `set_field` or `Vm::with_cx`
  is dropped, so test such a builtin through `ScriptRuntime`.

### Assets

- A map's records may all name one large run, and a load copies or walks the
  run once a record. A run or an index of a `MapWorld` has its rule in
  `mapcheck.rs`, for every game. A loader that walks a run before that holds
  its sum with `treecheck::check_runs`. Not a CoD2
  surface's vertex run or a CoD4 surface's `vertexCount`: stock maps give
  each surface the whole batch.
- The CoD2 loads read ahead on every core (`assets::DecodedImages::prefetch`,
  `Pk3Fs::read_unflagged`). A read that must set a pak's referenced flag goes
  through `Pk3Fs::read` or `mark_read`, never the unflagged read alone.
- A load made faster must keep the texture digest and the marked paks
  `cod2_load_profile` prints ([testing.md](testing.md#performance)). One
  that stops uploading an image nothing binds moves the digest; the frames
  must stay byte for byte and the marked paks the same (a skipped read
  marks its pak through `Pk3Fs::mark_read`).

### Shaders

- Never index an array inside a struct copied by value with a run-time
  index in WGSL: read it from the buffer or uniform where it lives
  (`light_sets[i].lights[k]`, `u.lights.lights[k]`). On RADV the entity
  shaders' `LightSet` copies (656 bytes) went to scratch memory, 40960
  and 81920 bytes a wave at 232 and 256 VGPRs, one wave a SIMD, and a
  `switch` of constant picks still held the whole set in registers. A body
  filling the screen cost 27 ms of GPU on a Renoir iGPU.
  `wgsl_indexes_no_array_value_at_run_time` (`renderer/tests.rs`) fails
  on the pattern. Check a shader change with `RADV_DEBUG=shaderstats`;
  matching its blocks to entry points: cod4-client-perf.md 46.1.
- A pixel shader that writes `@builtin(frag_depth)` turns off the early
  depth test: every covered fragment runs, however much of it lies
  behind. The sun shadow's casters ran 17.4M fragments into a 1024
  square. When the depth written is never less than the rasterized one,
  say so with `@early_depth_test(greater_equal)` (the
  `SHADER_EARLY_DEPTH_TEST` feature; strip the attribute where the
  device lacks it) and draw nearest first. cod4-client-perf.md 47.
- On RADV (Mesa 26.3.1, measured), a table read at a flat index in a
  fragment stage compiles to a per-lane load, and each image read by a
  handle to a loop. The likely cause is that a pixel wave can hold
  several primitives, so the compiler cannot treat a flat varying as
  uniform (inferred, not measured). Read the record in the vertex stage
  and hand its fields on flat (`cod2_world.wgsl`'s `load_flat`).
  cod4-client-perf.md 54.9.

### Net

- The CD key goes to the authorize server on its own socket and thread
  (`net::cdkey::request_authorization`), never through the connection's
  transport, and never into a log: `CdKey`'s `Debug` hides it. 1.1, 1.5 and
  UO send the bare key. CoD2 and CoD4 add `PB <md5>`, an MD5 from
  Activision's own initial state over the upper-cased (CoD2) or lower-cased
  (CoD4) key, the same hash their `getchallenge` carries
  (cod11-server-handshake.md, "CD key authorization (the clients)").
- Engine text is Latin-1, one char a byte: read it with `text::latin1`, write
  it with `text::latin1_bytes`. Clippy refuses `String::from_utf8_lossy`. A
  file a player edits may be UTF-8 too: `text::utf8_or_latin1`.
- A float off the wire or out of a file can be NaN, infinite or 1e30. Clippy
  refuses `f32::clamp`, which panics on crossed or NaN bounds:
  `vcod_common::fguard::clamp`. Retail's `while a > 180 { a -= 360 }` folds
  never end on such an angle: take `fguard::turns` (or `near`) first, and
  `fguard::wrap_unit` before a clip time's wrap by 1. A number in a file's
  text goes through `text::float_prefix`: Rust's own parse drops `12;` and
  takes `nan`. The playerstate readers (`predict::from_wire`, CoD2's and
  CoD4's `PlayerState::from_wire`) zero non-finite floats, and CoD4's folds
  its angles.
- A wire or level clock wraps as retail's `int` does, and a dev build traps
  where release wraps. Snapshot and frame times are `net::Msec` in all four
  games: `+`, `-` and `since` wrap, `<` is retail's plain signed compare.
  A clock still held as `i32` (usercmds, trajectories, pmove) takes
  `wrapping_*` for any sum or difference off the wire. So does a sequence
  number before its range check: a demo record's sequence and a server's
  `reliableAcknowledge` are any word, and the snapshot's
  `messageNum - deltaNum` is `wrapping_sub` in all four games.

### Platforms

- UDP errors (a closed port or a long datagram, on unconnected sockets
  too): `net::recv_each` and `net::recv_waiting`.
- Path names: `game_dir::resolve_ci` for case, `game_dir::confined_rel_path`
  for a trailing dot or space and device names in a name off a server.
- Console close: `os::on_console_close`; QuickEdit: `os::no_quick_edit`;
  a log-off of the windowed client: open.
- `recv_timeout` and condvar waits step 15.6 ms on Windows, `thread::sleep`
  does not: `next_packet` in the server's `main.rs`.
- 1 MB main stack: `crates/version.rs` links 8 MB.
- Cmd+Q ends inside `run_app`: `App::exiting` calls `App::leave`.
- A read-only install: `game_dir::Home::choose`, and writes go through
  `Home::write`.
- A vanishing audio device: `AudioSystem::watch_device`; GPU:
  `GpuFaults::watch` and `App::rebuild_renderer`.
- A comment that says how Windows or macOS behaves needs a test in the
  `windows` job of `ci.yml` or in `macos.yml`, or the words not tried.

### Bots

What bots do is in `docs/bots.md`. A rule about one function stands on that
function: read its doc comment. Here is what binds code elsewhere.

- A bot probe or predictor calls the engine's own step, as
  `Missiles::predict_flight` does on CoD1. Where it cannot, a test runs the
  real thing and the probe side by side and compares the ends.
- The per-tick driver (`bots::driver::step`) touches the game only through
  `BotWorld`, one call per point of the tick: a call moved across another
  moves rand draws, the enemy cache and the plan budget. A per-game step goes
  in a hook (`feel`, `pre_route`, `routed`, `pre_think`, `keeps_alive`, `cmd`,
  `tick_done`), not in `step`.
- After a yell the script's menu loop loses any menu answer for 2 s
  (cod11-quick-chat.md 5): a new `mr` of a bot's asks
  `yell::Gate::holds_menus` first, as its menu answers and team moves do.
- An item or spot in a hazard is no goal (`ScriptRuntime::in_hazard`): a goal
  off the graph is walked to in a straight line from the last node. The list
  is `World::hazards`, which every game's world fills but CoD4's.
- A bot held up in a queue gives way to the one behind it too (`give_way`).
  Leave it in, and build no ordered queue in its place: both were measured,
  with more lethal falls and more jams.
- The deal makes one anchor's post lists a tick (`posts::Posts::waits`): a
  test that deals two new anchors in one tick sees the second side's guards
  unposted. Surveys are made at once: made to wait, they left a side without
  its ways in and posts at the round's start.
- A goal ranked over the objective needs its line in `takers::dealable`, or a
  bot that will not play its part is dealt one. A want that can turn while its
  taker holds use lets the hold run on without the part (`Bot::uo_target`).
- A walker's looks rank: an enemy in sight; a hit; the view a run from a frag
  holds; a pre-aim near a site while the held spot's look runs; the glance at
  another fight; the remembered or held spot; a heard step; an escort's
  watch; any other pre-aim; the side watch; a careful walk in; the contact.
- A look turns a walker's view only on the walk's plain run (`plain_run`):
  not on a jump, leap, ladder or mantle edge, a run off, a sprint leg or in a
  seat, nor on narrow footing (`BotView::narrow`). Turned keys there break the
  edge the walk proved. The look at a lost enemy and the careful walk in stay on
  a jump, a leap, a run off and a stop: ended on the first three, no body landed
  better and the view snapped more.
- On a game whose move keys go whole (`BotWorld::WHOLE_KEYS`, CoD4) a strafe
  beside the forward key runs the body 45 off the view. A walker's look there
  goes through `eyes::whole_look` or `eyes::octant_look`, its keys through
  `eyes::whole_keys`; a fighter's walk to a spot goes through
  `Bot::keys_toward`, and a probe feels the keys as they go out
  (`fight::turn_off_drop`). The careful walk in and a corner's `walk_turn`
  stay fractional: keyed whole, bots stalled more.
- A new edge kind or gait stays out of `NavGraph::plain_edge` and
  `Bot::walk_turn`, or the bot meets it off the line and the view the graph
  proved it on. A view set before the walk's flags itself as owned
  (`Bot::view_owned`); one set after it is seen as owned.
- A bot jumps on a jump edge by the walk's own rule (`nav::PinJump`), and the
  graph walks its jump edges again that way (`NavGraph::reprove_jumps`,
  `nav::as_a_bot`): a change to the jump goes there, or bot and graph part.
  What only a bot's jump has stays out of the flood's walks.
- A backed drop is proved with `Gait::Creep`, as the bot backs, not with
  `Gait::Backward`.
- Move keys built off a heading go through `walk::full_keys`: `PM_CmdScale`
  scales by the largest key, so keys on a circle of 127 run a diagonal at 0.71.
- The fight's footwork turns off any drop `nav::drop_ahead` reads, not only
  one that hurts (`turn_footwork`): that threshold missed runs off slopes. It
  turns the keys: zeroed, bots stood still at every lip.
- Every walk moves by the rules, the step and the game body set on its thread
  (`nav::with_rules`, `with_step`, `with_body`). A walk that builds its body with
  `PlayerState::spawn` instead proves the edge under 1.1's rules. CoD2's step
  (`Cod2Walk`) is off, CoD4's (`Cod4Walk`) runs with `VC_NAV_COD4=1`.
- A bot's line that asks who sees whom, a post's and a cover's among them,
  goes through `CollisionWorld::sight_clear` or `sight_trace`; one that asks
  where a round goes through `line_clear` or `shot_trace`. They part at the
  drawn props that hide a man and stop no round (`Placed::unclipped_models`).
  An image read to tell which goes through `AssetSource::read_unflagged`.
- The driver fills a probe's field of `BotView` only on the ticks its gate
  names (`Bot::reads_drops`, `reads_walls`, `reads_watch_walls`,
  `reads_footing`, `wants_lob`). A new reader widens the gate.
- The server builds the graph again once the script's brush links hold still
  2 s (`Server::relink_nav`): a test that runs two gametypes on one map or
  breaches a `bas` base waits for a second build.
- A rebuild takes walks from the last build (`nav::memo`). A new input to a
  memoized call goes in its `memo::Key`, a new query entry point calls
  `collision::reach::sweep`, a new movable kind of clip goes in `clip_state`.
- Each thread answers a sweep it already made from a table
  (`collision::repeats`): a sweep input that is no argument of `trace_shape`
  goes in the key, state that moves an answer is a `Live` or a `LiveList`.
- `crates/server/nav_sources.rs` lists what each game's graph is built by. A
  file missing there loads stale graphs into a measurement (`NAVCACHE=`,
  `nav::testing::keep_graphs`). What a graph reads beside the map file goes
  into the key by content. The server's files (`nav::disk`) are keyed by the
  binary too and need no version bump.
- A near miss crouches only a body at rest (`Bot::hear_near_miss`): crouched on
  the run, bots under fire jammed the teammates behind them.
- Each reader of the tick's noises names the `NoiseKind`s it takes. A footstep
  read as gunfire sends a side's bots to every footfall.
- `Server::test_seed_rng` goes before the load, whose script seed (`holdrand`,
  the spawn picks) takes it too. After the load it seeds `rand()` only.
- CoD1's lob probe keeps a bot's flights (`server/lob_memo.rs`): a new input
  to the arc, `throw_velocity`, `predict_flight` or the clear test goes in
  that key.
- A change to CoD2's or CoD4's missile step or `bounce_missile` goes into the
  bots' `grenade::flight` and its shortcut `grenade::last_by`. Each engine's
  `a_frag_off_a_wall_goes_off_where_the_lob_probe_flies_it` compares the two.
- A rule for one gametype reads `BotWorld::spawn_gametype`, not the objective
  views: a level can drop those for a while (`driver::roams_by_board`).
- A gunner on a CoD2 or CoD4 mounted gun is off the ground at rest: a test for
  a body held in the air reads `BotView::mounted` as it reads `linked`.
- CoD2's and CoD4's frag is offhand: its key let go throws it
  (`BotView::frag_put_back` is CoD1's alone). A rule that ends a throw by the
  switch back throws the frag wherever the view is: turn it away
  (`grenade::away`). A cooking one has no time for that and goes on its line.
- The server plans by the frags the brain runs from, so the driver marks the
  bot's own one in the view (`Bot::mark_own_frag`). No rule that stands the
  body still outranks the run, and nothing tells a bot of a frag it never
  noticed (`Bot::keep_frags`).

## CoD1 1.1 and 1.5

United Offensive shares everything here unless its own section says
otherwise.

### Wire and netcode

- Protocol 6 (1.5) renumbered the top of `pm_flags`. The decoder rewrites it
  into 1.1's layout (`Cod1Wire::pm_flags_to_v1`), so a `PlayerState` never
  holds the raw 1.5 value, and the writer maps it back
  (`Cod1Wire::pm_flags_from_v1`). 1.5-only state (`flags::PMF_MAY_CYCLE`,
  `PMF_MAY_FREE`, `PMF_WEAPON_DISABLED`) sits above 1.1's 19 bits, which a
  protocol 1 wire masks off. 1.5's jump penalty keeps its 0x2000, which 1.1
  never sets, and `predict::from_wire` turns it on under 1.5's rules only
  (`MoveRules::v15()`, which UO's `MoveRules::Uo` keeps).
- A 1.5 body's `eFlags` stance follows the eye's stepped target, so the
  predictor reads 1.5's stance off the flags.
- 1.5 and UO send `B` where 1.1 sends `n` for a `map_restart` that drops
  `pers[]` (`n` for one that keeps it). Their gametypes open
  `serverinfo_<gametype>` before the team menu, so a `t` index is not
  `g_scriptMainMenu`'s.
- vcod-server builds every entity and playerstate in 1.1's numbering
  (events, `eFlags`, an event entity's `eType`) and maps it to the protocol's:
  an entity once a frame (`archive::FrameEntity`, through
  `game::wire::entity_to_protocol`), a playerstate once a snapshot
  (`ps_to_protocol`), baselines too. `pm_flags` maps in the writer. A new wire path that skips
  them sends 1.1 numbers to a UO client.
- Every playerstate field `predict::from_wire` reads, `ClientSim::to_wire`
  has to write. The predictor rebuilds from the snapshot each time, and a
  field left 0 replays differently from the server. A missing
  `iFatigueSoundTime` breathed on every snapshot and played rounds twice
  (coduo-movement.md 15). `predict_ab`'s 1.5 and UO side-by-side gates catch
  the next one.
- The stock pak set is the protocol's (`PakRules::id_pak_numbers`, the
  protocol's `transport.paks`: 1.1 `pak0`..`pak8`, 1.5 `pak0`..`pakf`, UO's
  `pakuo` ones in `uo/` too), not the install's. A retail server streams a
  stock pak anyone asks for.
- A 1.5 match timeout freezes snapshot `serverTime`, so the client clock
  counts snapshots by message number, not by time.
- 1.5 and UO list a stock pak in `sv_referencedPakNames` only when the level
  read a file from it (`Pk3Fs`'s read flags, cleared at each map load), and
  keep a systeminfo past 1023 bytes. 1.1 lists every pak. A load that stops
  reading a file can drop a pak from the list (`Server::level_paks`,
  handshake doc "The four cvars").
- A 1.1 systeminfo change of 1000 bytes or more goes as `x`/`z` pieces
  from retail's server. The retail 1.1 client joins them with a stray `"`
  and dies on a fatal `invalid cvar name string`. `configstring_commands`
  keeps retail's shape; vcod-server sends a client past its gamestate a
  copy trimmed under 1000 instead, a deliberate deviation on protocol 1
  only (`configstrings::mid_level_systeminfo`, handshake doc
  "Configstring 1, systeminfo").
- `entityState.weapon` is 1-based into configstring 7. The ammo and clip
  index tables also start at 1.
- The weapon list belongs to the level's search path (`Defs::on_path`,
  cod11-items.md 15): production code asks `host.defs` or
  `WeaponTable::list`. `defs::V1`, `V15` and `UO` name the stock files, right
  only in a test.
- `health`, `ammo[]`, `ammoclip[]` sit in the playerstate array blocks. A
  retail client predicts its ammo counter from the clip it is sent.
- `eventSequence` counts after the write: the new events are `(prev..cur)`.
  An entity entering the snapshot replays its ring from 0 when it is a
  general entity, a missile or a fresh corpse (`CG_ResetEntity`). A shell
  that strikes in its first step is only ever sent exploded.
- The cmd's weapon byte is the client's own selection (`cg_weaponSelect`,
  `play::input::PlayInput::selected`), never an echo of `ps.weapon`.
  `switchToWeapon` and a weapon pickup only send the client `a <weapon>`
  (combat doc 9.8). pmove reads a byte of 0 as retail does, a switch to
  empty hands (1.8), so every caller that steps a player (bots, nav walks on
  a bot's playerstate, test cmds: `common::holding`, `echo_weapon`) sends the
  weapon it holds.
- The first usercmd of a message decodes against a base built from the
  playerstate (sight bit = `fWeaponPosFrac != 0`, stance from `eFlags`), not
  the last cmd sent. vcod's writer sends the full branch every cmd for that
  reason.
- `eFlags` 0x8 flips on every spawn. Leave it pinned and a client smears a
  respawn from the corpse. A respawn clears the event ring.
- A player's entity has a ring of its own (`ClientSim::body_ring`): the copy
  skips `EV_STANCE_FORCE_*`, `EV_STEP_VIEW` and `EV_BULLET_HIT_CLIENT_*`, and
  its count runs on across a spawn (cod11-events-and-fx.md 2.1). Sent the
  playerstate's ring, a retail client logs `just for client N was sent to
  other clients`. The body's `eventParm` takes one parm per copy off a mark
  of its own (cod11-events-and-fx.md 2.1.1). Both marks count as full ints (`EventRing::count`): a
  script's `playSound` loop can wrap the 8-bit sequence between two copies.
- The damage feedback fields never clear. `damageEvent`'s increment is the
  edge.
- A configstring range's first slot comes from its indexer: status icon,
  head icon and script menu scan from 0, localized strings and shaders
  from 1.
- A player's wire `solid` is packed at link time (after each cmd's move, at
  spawn), never at end frame.
- A client's entity goes out as its own end-frame turn copied it
  (`ClientSim::end_frame_entity`). A higher slot's turret round after that
  turn shows its knockback a snapshot later, and a victim it kills is still
  sent that frame (`cod11-turrets.md` 13.3).
- The netchan scramble keeps `%`. The server reads client commands with the
  server-side string reader. The client reader's `%` mapping garbles every
  later message after a chat line containing one.
- Both reliable rings hold the peer's copy, not the text queued: the
  server's as the client reads it (`%` and high bytes as `.`), the client's
  as `write_string` sent it. A raw `%` in the server's ring mis-keys the
  client's moves until the next command is acked (cod11-chat.md 2.2).
- `clc_moveNoDelta` sets the server's delta base to none; a client sends it
  unless its last message held a valid frame (cod11-demos.md 4). Without it
  a mid-level `record` never gets the full frame it waits on.
- A move message's ack is stamped with the newest frame already sent when
  the packet arrived, not the tick time, or loopback ping reads 21-50 ms.
- On a 1.5 server `sv_time_ms` is the game clock (`level.time`, the
  snapshot's `serverTime`) and `svs_time_ms()` the network's. A match
  timeout (`timescale 0`) holds the first only, so whatever paces, pings or
  times a client out reads `svs_time_ms()` (`cod15-protocol-diff.md` 12).
- A cmd's clock is clamped to [-1000, +200] ms around the last frame's
  `level.time`, and the entering cmd seeds `commandTime` inside that window.
- Server commands queue until the next snapshot and squash like
  `SV_AddServerCommand` (rule in `docs/protocol-1.1.md`).
- The frame loop sends a fragmented snapshot, download or gamestate message
  one fragment per tick, as retail does. An off-LAN client waits out its rate
  and its `snaps` interval between messages. A test that reads one tick's
  packets sees only the first fragment of a big message.
- A client not in the world gets a 9-byte bare message on each turn (every
  tick on a LAN, 1 s apart off it), so a test drains those too. That message
  and a zombie's go out on their own slot's turn in the one slot-order pass,
  so a lower slot's precedes a higher slot's snapshot.
- A pure server drops a client that enters the world without a valid `cp`
  (pak checksums keyed with the gamestate's `checksumFeed`). On UO the list
  opens with the paks of `uo_cgame_mp_x86.dll` and `uo_ui_mp_x86.dll`
  (`Cod1Wire::pure_dlls`), not the 1.1 modules its `main/` still holds.
  Extra arguments to `tools/run_server.sh` land after `+map`, so `+set
  sv_pure 1` there leaves `sv_paks` empty yet still drops. Pass it before
  the map (`PRE_MAP_ARGS='+set sv_pure 1'`) to test a pure server.
- Every `L` cvar latches until the next load, so a latched `g_gametype` must
  not reach serverinfo early. `devmap` sets `sv_cheats 1` after the load and
  `map` sets it back.
- The server ignores an OOB `disconnect`. A client honours one only after 3 s
  without a packet.

### Map cycle

- A map change is pull-shaped. The server sends only the OOB
  `loadingnewmap`, and resends the gamestate when a client's next message
  carries the old serverId. Nothing goes on the reliable stream.
- `map <current map>` is a restart, not a spawn.
- A restart sends every configstring the incoming level wrote ahead of its
  `n`/`B`, one `d` per slot after the queue's squash. The fog `G_InitGame`
  clears and the map sets back still goes out, and `ExitLevel` zeroes the
  team scores in the game only, so the next level's `setTeamScore(..., 0)`
  goes out as `d 6 0`. The burst and the frame's diff go in write order, off
  `ConfigStrings::set`'s log. A game write that bypasses `set` is not
  possible (no `DerefMut`); keep it that way (map-cycle doc 4.5).
- `map_restart` keeps the configstring table and the item registry; only a
  map load clears them. vcod's restart also keeps the compiled scripts
  (`Carry::scripts`). A test that swaps a script mid-level goes through
  `Server::overlay_script`, which drops them.
- A map load resumes the last level's gametype compile (`Carry::gametype`)
  once every file its `Loader` read reads the same (`LoaderState::current`).
  The key is that text, the gametype entry and the builtin set. Anything
  else a compile comes to depend on (a cvar, a new `CompileOptions` field)
  goes in `GametypeScripts`' check, or a map change runs the old compile
  (cod11-map-cycle.md 4.7).
- `game[]` and `pers[]` survive only `map_restart(1)` / `exitLevel(1)`, and
  entity handles inside `game[]` never survive. `dm` passes 0, `sd`
  passes 1.
- Under `map_restart(1)` / `exitLevel(1)` a console `set g_gametype` stays
  latched on 1.1 and is dropped on 1.5 and UO, which write the loaded
  gametype back. A restart never loads the pending one (map-cycle doc
  5.5.1).
- A script's `setCvar("g_gametype", x)` is a forced set: no latch, and every
  build's next restart runs `x`. On 1.1 a persisting one loads by the game's
  copy, which takes `x` only at the next game frame's top
  (`Server::update_game_cvars`); 1.5 and UO load `x` (map-cycle doc 5.5.2).
  The script writes only
  its own table; `Server::adopt_script_gametype` carries it to the engine,
  so code that reads the pending gametype calls it first. Gametype compares
  fold case, and 1.5 and UO store the gametype lower case (map-cycle doc
  5.5.2).
- 1.5's and UO's serverinfo is every cvar with `0x4` or `0x2000`, the bit
  `setCvar(name, value, true)` sets and each load clears. Read it through
  `flag::ANY_SERVERINFO`, never `SERVERINFO` alone (map-cycle doc 5.5.2).
- A configstring change goes out as a `d` ahead of the client commands
  that name it: the announcer's `s 4` needs `d 528` first. Retail sends
  `iprintln` as `f` (to all, or to the receiver alone), and the serverinfo
  slot 0 is rewritten whenever a `--set` or script write touches a cvar it
  carries, so replay the `--set` list through `Server::set_cvar`, not
  before it (map-cycle doc 8.2).
- A client's `ClientBegin` runs inside `SV_ExecuteClientMessage`, before
  `G_RunFrame` advances `level.time`. Dispatch the event a frame late and a
  `wait 0` after `openMenu` swallows the menu answer (map-cycle doc 8.3).
- Time and score limits are script. The engine has no `CheckExitRules`;
  nothing reads `g_intermissionDelay` or `nextmap`.

### Movement and collision

- A `func_door` keyed `angles` turns by them on its first move (the key
  stays in `apos.trBase`), and the `angle` key is no field at all
  (cod11-movers.md 26.2, 26.5).
- Movement constants come from retail rodata. Retail 1.1 MP has no mantling,
  no swimming and no water jump.
- One cmd step for every caller: `crates/common/src/pmove/cmd.rs` (`chop`,
  `player_step`). The server, the client predictor and bots wrap it.
- The player is a capsule. A box sits `15 tan` higher on every grade.
- A spectator collides: a (-8,-8,-8)..(8,8,16) capsule under mask 0x800011
  (no playerclip, no bodies), stepping in the air because its
  `groundEntityNum` reads 0 (protocol doc, "Spectator").
- The ground trace runs origin ±0.25. A test that places a player exactly on
  a face lands allsolid and stuck. Place it 0.125 up.
- A brush hit reports the struck side's material (lump 3), not the brush's.
  A caulk brush's faces carry the plaster or rock a surface reads.
- No render soup collides. Model 0 clips through its brushes and lump 24
  (terrain partitions, patch facet grids). A patch's box is its subdivided
  grid grown by a unit, not its control points.
- 0x2080 brushes, patches and terrain clip bullets, blasts, missiles (clipmask
  0x2802091 on all three) and items, never a moving player. Static props clip the
  first three alone: `shot_trace` and `missile_trace` see them, `item_trace` and
  `box_trace` do not (cod11-items.md 14.11).
- A submodel's brushes, and the patches and terrain lump 27 gives it (bytes
  32..40, its run in lump 23), clip only while its entity is linked. Script
  `delete`, `notSolid` and `_gameobjects` unlink them. A world no script runs
  on applies the rule through `CollisionWorld::unlink_script_brushes`.
- A brush entity with no `*N` (any script `spawn` of one) links inline model
  0. It clips as a copy of the whole world where it stands, pushes like any
  brush model, goes out with `index` 0 and is clipped by client prediction
  (`CollisionWorld::set_world_copy`, movers doc 19-20), but not by CoD2's
  client (cod2-movement.md 20). Brush bounds are the
  lump's grown a unit (`bsp::Model::clip_bounds`), before the link's own
  unit.
- A turned copy or submodel is traced in its own frame: the box's centre
  turned, not the origin, so a pitch shifts a player's capsule, and the box
  axial there, not in the world. A capsule meets the axial sides as its
  upright world box, `|turned sphere offset| + r` a side, and a non-axial
  side with the offset's y negated, so on a roll it is not upright.
- The turn takes `AngleVectors`' stored rounding (`x87::rotation_matrix`;
  `x87::angles_to_axis` for `AnglesToAxis`), the same in every engine and
  game module of the three servers, never float products. pmove's turns take
  the move world's `Arith` (`x87::angle_vectors_in`): the Windows cgames
  multiply by a float `pi / 180` and store `sr * sp` (movers doc 22.2.1.1). The servers' x87 runs at 64 bits, so an `f64` sum of
  the turn's triple products lands a float ulp off now and then; the turn
  falls back to `x87::F80` near a float midpoint (movers doc 22.2.1.2).
- A trace an entity's clip cuts short of the world's ends where `SV_Trace`
  puts it, off the unshifted points (`sv_trace_endpos`), not where
  `CM_BoxTrace` would (movers doc 21, 22).
- A fall onto a slope slides as far as its cmd split lets it: a cmd that
  starts within the ground trace's reach turns the fall into ground speed.
  An A/B over one replays the client's three cmds a frame, never one (movers
  doc 21, "The slide down the slope").
- 1.5b's and United Offensive's engines are an unoptimized gcc 3.2.3 build
  that stores every float variable, where 1.1d's keeps them on the stack.
  What stores:
  - A parked vehicle's wheels read the last bit of the terrain point clip
    (`coduo-vehicles.md` 12, the second shove).
  - Patches are built with cracks along other facet seams, which a round
    slips through.
  - The brush clip stores its distances (`bsp-ibsp59-format.md`, "Patch
    collision on 1.5 and UO"), and so do the patch capsule arm, the
    terrain capsule clip and the terrain position test, which read the
    UO-built planes and edge frames.
  - pmove's fall stores its gravity, its tail and the trace's end point, and
    `PM_ClipVelocity`, `VectorNormalize` and `PM_Friction` store theirs
    (`cod15-movement.md` 7).
  - A body's capsule sweep against another (`movetrace::stored`,
    `cod11-player-clip.md` 2.5).
  - A missile's arc and bounce (`Missile::kept`, combat doc 12.5).
  - The locational bone trace (`BoneTraceCtx::arith`, 3.1). Its hit point on
    a body keeps the stack (`combat::trace_point`).

  A world's terrain and patch records are built for one arithmetic, which its
  traces then run: a server's and a replay test's for
  `TraceBuild::server(Arith::for_protocol(..))`. A 1.5 or UO body's bones for a trace or a tag link come
  from the engine's own unnormalized anim records and skeleton build
  (`PoseBuffer::stored_worlds`, combat doc 3.1.2),
  not the glam pose. A 1.1 body's come from 1.1d's
  (`PoseBuffer::kept_worlds`): off the glam pose a tag on two clips at near
  equal weights read 0.25 degrees off retail's (movers doc 15.8.1). A
  `dropItem` starts off its build's records on all three, at the entity's
  own origin, which a `setOrigin` earlier in the thread has moved (items doc
  14.1.1, 14.1.2). The client draws every CoD1 body, 1.5's and UO's too, off
  its records under the clients' one sampler (`Arith::Msvc`,
  `playerpose::pose_player_engine`, 15.8.3), never the slerped blend. The
  client's world is `TraceBuild::client(..)` on every protocol: the Windows
  clients are one MSVC build that stores some of those and keeps the rest
  (8), so a client replay of a Linux capture corrects in the last bits. It
  sums each dot product in an order of its own per site and builds its own
  terrain records, edge list and edge frames (8.4, 8.5); a UO install's
  client has `TraceBuild::uo_client`, whose patch build and
  terrain capsule clip can part from 1.5's. Its terrain position test reads
  a triangle of no area as inside (8.5).
- A sweep, point or capsule, that meets a model-0 patch is clipped again in
  retail's BSP leaf order (`leafwalk.rs`); a long ray off the axes takes that
  order from the start. A patch clips only from a leaf on
  the path that lists it: mp_carentan's 69, 109, 283 and 284 are in no list
  and never clip; mp_railyard's 120 is missing from leaves its facets cross.
  A point tests its unpushed fraction against the trace's, so a brush or
  patch from an earlier leaf can keep it out (`bsp-ibsp59-format.md`, "The
  leaf walk"). The leaf order also decides:
  - a sweep whose contact nearly ties another (brushes a float step apart,
    terrain within its 1e-5 back-off of a brush or a partition, a submodel
    against the world);
  - a box stopped at fraction 0, a capsule stopped there on two contacts or
    starting all in solid;
  - a sweep stopped on terrain or a brush no leaf on its walk lists (out of
    the world, or a brush's pushed-out planes overreaching an unbevelled
    edge): it never clips.

  Leaf order names the surface a body standing on two floors steps on.
  Every trace stopped on a model-0 brush replays through the leaf walk;
  a test that skips the replay where a leaf lists the brush moves answers
  (`bsp-ibsp59-format.md`, "The leaf walk").
- A trace whose start is its end is a position test. Terrain reads
  `startsolid` only through `Terrain::position_test`.
- A push's candidate and spot tests are retail's box against brushes, not the
  capsule (`pusher_trace`, `box_position_test`). The candidate test is a
  whole trace that must name the pusher: a body in the world, or met first
  by another entity on the area walk, is passed through
  (`push::names_pusher`, movers doc 12). A sine mover never stalls: it
  crushes a player it cannot place (movers doc 21).
- A `Pmove` clips only clients linked in the area tree. A blocked push leaves
  its player out until his own next cmd, and a two-client gate on that orders
  the clients' packets by the capture's `w=` send stamps
  (`push_candidate_ab`).
- One spectator anywhere turns `StuckInClient` off on 1.1 only. 1.5's and
  UO's scans pass over him, so two players set down on one spot part at once
  there, in a `rand()` direction a gate replays from the glibc seed recovered
  off the capture (`Server::pin_stuck_rand`, player-clip doc 13.4).
- `setOrigin` and a teleport link at the unsnapped origin until the next cmd
  relinks.
- A corpse's pmove traces the standing box, 70 high, whatever its stance
  (`PlayerState::corpse`), while UO's vehicle overlap test ahead of it takes
  the stance's 30 or 50: a hull the test misses can still hold a prone
  corpse (`coduo-vehicles.md` 11.6.1).
- A brush model is traced at its live `r.currentAngles`, not its link's. A
  finished rotate leaves them truncated to 65536ths (60 reads 59.99634), so
  the clip turns by that, on all three servers (movers doc 22).
- A cmd's `Pmove` is one `movetrace::Pm`, handed to every chopped step's
  world (`MoveWorld::in_pmove`). 1.5's and UO's `PM_trace` drops bodies from
  its mask for the rest of the cmd once a trace starts in one, and its touch
  list is `ClientImpacts`' `"touch"` on both players, all three patches. Make
  one per cmd, never per step (cod11-player-clip.md 13).
- Wish speed multiplies the weapon's `moveSpeedScale` and the sight, back,
  strafe and lean scales: a plain carbine run is 224, sighted 89.7.
- Every mover's speed is `ps.speed` (`PlayerState::speed`): `g_speed` on 1.1,
  the client's `maxspeed` on 1.5 and UO, 400 for a spectator. A wire
  playerstate built by hand without `speed` predicts a body that never moves
  (cod15-movement.md, "ps.speed"). Gravity is `ps.gravity` likewise,
  `(int)g_gravity` on all three: one built without `gravity` never falls. A
  map load writes `g_gravity` back to 800, so a `+set` of it on retail's
  command line never sticks ("ps.gravity").

### Combat and items

- The spread, melee, recoil, anim picks, pickups, drops, bounces and
  `multi_wait` all step one glibc `rand()` the engine's challenges share,
  `srand`ed at every level load (map-cycle doc 4.8.1). A draw added or
  dropped anywhere moves every later one: a gate that stands on a draw
  pins it or names its seed (`test_seed_rng`, `with_seed`).
- A 1.1 shot, swing or throw starts at the truncated eye over the truncated
  origin. 1.5's and UO's start at the unsnapped origin's eye plus the walk
  bob, never truncated (`combat::muzzle_point_in`, combat doc 2.1).
- A rifle round that went through a player passes only him on its next leg,
  so on 1.1, 1.5 and UO it can wound or kill the player who fired it: two
  bodies in contact, one bullet, attacker and victim the same. Retail does
  it too; CoD2 and CoD4 spare the shooter. Run each leg's damage callback
  before the next leg is traced, or the round meets a player it already
  killed (combat doc 2.4, "A round and its own shooter").
- A static or script model clips a surface at a time, each culled by its
  stored bounds grown 0.001 (`xmodel-v14-format.md` 2.1). A flat surface's
  bounds have no thickness without the growth, and the slab test never
  enters a box whose two faces meet: a cage light's plate goes
  transparent (combat doc 2.7.2).
- `trap_SightTraceToEntity` (the `trigger_damage` walks) clips a brush
  with no `SURFACE_CLIP_EPSILON`: a round's end 1/16 short of a face
  misses. A patch is the other way round: an end up to 0.125 short of its
  face meets it. Test them with `collision::sight_meets_brush` and
  `PatchCollide::sight_point`, never a trace (combat doc 14.8.1, 14.8.4).
- 1.1 MP has no grenade cook; "cooking" in the code means held.
  `grenadeTimeLeft` is `fuseTime` at the pullback and 0 at the throw, and the
  fuse always runs in full from release. UO has a cook (see its section).
- A weapon file key matches in any case and takes its first value, an
  empty one leaving the default; numbers read through `atoi` and `atof`, so
  `40.0` is 40 in an int field (`xmodel::WeaponKeys`, combat doc 0.1).
- A weapon file's millisecond keys are stored truncated (`weapon::stored_ms`:
  1.8 is 1799) on all three Linux servers (`coduo-movement.md` 13). Never
  round one.
- The fuse rides the fire event's parm inside vcod only. The wire ring
  carries 0, as retail sends.
- The explode rides the missile's own entity (`eType` flips to 0), so an
  `eType == 4` filter drops the explode frame.
- A missile's ground snap is a locational trace like its move: a frag rests
  on a player's posed bones with his number as its ground. 1.5 and UO drop a
  resting missile whose ground is not the world once nothing is under it
  (`Missile::falls`, combat doc 12.6); 1.1 leaves it hanging.
- A player's head model and his helmet each carry a `bip01 head` box, and the
  trace scores both. The grafted skeleton keeps an attachment's second box on
  a merged bone as a box-only child (combat doc 3.6).
- A standing body's torso yaw stays where his spawn left it until he moves,
  fires or goes prone (16.4), so a hit-pose capture swings it first.
- The engine's hit-box walk clips each box to the fraction already found. A
  higher priority beats a nearer box only when its bone comes first
  (`bonetrace::bone_trace`'s `limit`, combat doc 3.1).
- The aim block's sight sway reads the last frame's `level.time`, the cmd's
  (15.1).
- A stock frag bounces off a live player: `fraggrenade_mp` has `damage 0`.
  The move trace scores his posed bones under `bulletPriorityMap` and
  reflects off the struck bone's face, not his link box (combat doc 12.4).
  1.1's ground snap then lifts it 1.5 onto his bones. 1.5's and UO's snap
  onto the world only (12.2), and UO's bounce off a body keeps a tenth
  (coduo-diff.md 21). Off a surface 1.1 keeps 0.75 along it and 0.3 off it;
  1.5 scales the whole reflection by 0.5 and UO by 0.4 (12.4).
- On 1.5 and UO a prone body keeps the bend its last airborne cmd sampled
  (cod15-movement.md 4). A gate that drops a prone body sends the net probe's
  16/16/18 ms cmds (`ProbeHold::framed`), or its wire body and every bone
  land a fraction of a unit off retail's. Keep it opt-in: forced on, the UO
  vehicle hit gates and 1.1's prone-rest gate fail.
- 1.5's and UO's `ClientSpawn` thinks on the client's last cmd, not 1.1's
  null one (`ClientSim::spawn_cmd`). A client holding prone lies down along
  the spawn point's yaw before the script turns him, and a spectator flies
  off the spot on his held keys (cod15-movement.md 4.2, "The spawn's
  lie-down"). The think runs twice in vcod, both through
  `ClientSim::spawn_think_on`: on a fresh sim in the `spawn` builtin, for the
  origin the spawning thread reads, and on the real sim in the frame's spawn
  pass. A playing client's `angles` then read (0, the think's view yaw, 0):
  0 on 1.1, the spot's yaw through `SHORT2ANGLE` (180 is -180) on 1.5 and UO
  (cod11-gametypes-re-bel.md 8.6).
- 1.1's legs idle off `viewHeightLerpTarget` and move off the effective
  stance, never `pm_flags` alone (player-model-anim-system.md, "How retail
  picks the movetype"). A test that sets `ps.stance` by hand idles standing;
  `PlayerState::settle_stance` sets the whole stance.
- A blast, the touch pass, the use key and `positionWouldTelefrag` walk
  `crate::area::AreaTree`, retail's entity area tree. Victim and touch order
  is link history, not entity order, and an entity no link put in the tree is
  invisible to all four. A client links through `GameHost::link_client`
  (CoD2's through `Cod2Level::link_body`, cod2-combat.md 7.1), everything else through `GameHost::link_entity`. An `origin` write on a
  non-client relinks it. A player `setOrigin`, spawn, death or turret release
  (`TeleportPlayer`) is an unlink then a link (combat doc 14.7).
- `positionWouldTelefrag` skips a client by `HostClient::pm_type`, which the
  tick's moves copy in. A playing `spawn` sets it to 0 in the call, as
  `ClientSpawn` does: read stale, two players spawned in one frame took one
  point and stood wedged in each other, and the bots' wedge `kill` sent them
  back together. At 60 bots on 1.1 `tdm` that was most of the suicides.
- Blast victims are measured per turn, after earlier callbacks ran. A client
  killed this frame keeps `takedamage` until its own end frame.
- `ClientEndFrame`'s dead arm (`pm_type` 6, no contents, off the wire) keys
  on `sessionstate` `dead`, not on health. A `suicide()` that stays
  `playing` keeps `pm_type` 0, and a test that kills through the vitals sets
  the session too (`ClientSim::session`, combat doc 5.1).
- `player_die` notifies the victim `death` with the attacker before the
  killed callback. UO's rank icon is destroyed on it (coduo-diff.md 22).
- A killed gunner keeps the turret until its own end-frame turn.
  `player_die` releases nothing.
- A gunner's placement writes `r.currentAngles` (the body's yaw, not the
  view's), which a trace poses him in until his next cmd. The weight step
  that lands his rows runs for every DObj before the entity pass, not in
  his own end frame, so a lower slot's round meets his last placement
  landed (`ClientSim::land_gunner_goals`, `cod11-turrets.md` 13.10).
- `setPlayerIgnoreRadiusDamage` is a level flag read only by the
  `radiusDamage` builtin.
- The body queue is eight entities at 64..71 with no timer. A corpse lives
  until its slot is reused.
- A temp entity takes its number from `G_Spawn`'s first-in-first-out free
  list like a script `spawn`, rides every snapshot, and is freed on the first
  entity pass more than 300 ms past its event (combat doc 14.7.3). Engine notifies raised in the entity pass (`movedone`) wake
  their waiters on the next frame's threads.
- A body's head is a random draw from `xmodelalias/head_*`, and the `a` and
  `b` heads' boxes differ. A gate that reads head cells pins it
  (`probe_turret`'s `probe_head`, `cod11-turrets.md` 13.6).
- A `clipOnly` weapon (the frag) has no reserve entry on the wire.
- A raise out of empty hands leaves the anim conditions on `weapons none`
  for the rest of its cmd; a raise out of a held weapon moves them at once
  (cod11-movers.md 15.8, "The weapon the selection reads"). On 1.5 and UO
  the legs and torso select ahead of `PM_Weapon`, so by the weapon the cmd
  started with either way (`AnimInputs::selects_by`, 15.8.2). A released frag
  throws on the cmd that takes `weaponDelay` to 0, not to 1 (combat doc
  1.14, "The throw's cmd").
- An item's `count` of 0 means unset. A drop writes -1 for empty.
- The drop ring is 1.1d's 32 slots evicting slot 0, but 1.5's and UO's
  `g_maxDroppedWeapons` slots evicting the drop farthest from the playing
  clients. 1.1's rule there frees the newest drop at the next one anywhere
  (`DropRing::claim`, coduo-diff.md 12.1).
- A swap's drop is a `Drop_Weapon` launch (one `rand()`) and then a
  placement. UO puts it on the item's spot only off a dropped item; off a
  placed one it goes on the floor under the player (`DropAt::Swap`).
- A `trigger_lookat` is never touched; it fires off `ClientEndFrame`'s aim
  trace, which a script model's mesh stops, hidden or not: a bot that plants
  or defuses must stand where the mesh leaves the trigger open. A
  `trigger_use` is never touched either (contents 0x200000); it fires off the
  use key's aim pick. A trigger-woken thread runs on the next frame's clock.
- A trigger's own `"trigger"` (touch, hurt, lookat, damage) goes through
  `G_RunFrame`'s queue, one per entity a round (`host.trigger_fires`, pushed
  through `GameHost::queue_trigger`, which refuses one past 0x100 for the
  caller to notify on the spot). What retail notifies on the spot (a touch,
  the use key, an item take, a mover's end, a blast's or a round's
  `"damage"` on an entity) goes in `host.engine_notifies`
  (`cod11-gsc-language.md`, "Engine notifies and the trigger queue").

### Script

- A BSP key reaches script only if it is in the entity field table or
  `radiant/keys.txt`. Anything else is dropped silently.
- A brush model's `.model` reads `""` (its `*N` key goes to `s.index`).
- `setTimerUp` has no `> 0` check, unlike the other three timers. `bel`
  starts with `setTimerUp(0)`.
- Threads due in one frame resume newest-queued first. `wait 0` resumes at
  once. A notify's waiters run after the notifier's step, in start order, and
  it reaches only the threads registered when it runs: a thread the notifier
  starts after it keeps its `endon` and its `waittill`.
- The script clock is not `level.time`. A thread due at a frame's
  `level.time` runs the frame after, so a `wait 1` from
  `Callback_StartGameType` at 0 wakes at 1050. Between frames the clock is
  the last frame's `level.time`; `Vm::set_time` starts it at a load. It is
  24-bit (`CLOCK_MASK`, wraps about 4.7 h into server uptime), and `wait`
  refuses a negative wait and one of 16777 s or more.
- A callback a cmd raises (damage, fall, `kill`) runs before the frame and
  reads the last frame's `getTime()`. Nothing on that path may advance
  `host.level_time_ms`.
- A thread's own `notify` doesn't fire its own `endon`.
- A runtime error ends its thread only at `developer 1`, `run_probe.sh`'s.
  vcod-server's default `developer 0` runs on past it as retail does (the
  failed instruction's results undefined, a conditional jump not taken) and
  still lists it in `script_aborts` (cod11-gsc-language.md, "Runtime errors
  below developer 1"). A gate replaying a probe capture that dies sets
  `developer 1`.
- After the bootstrap's first `wait` these are script errors
  (`GameHost::initializing`), even of a name already precached: `loadFx` of
  a new effect, `precacheModel`, `precacheShader`, `precacheString`,
  `precacheItem`, `precacheShellShock`. A test that precaches late fails
  there. So is `RegisterItem` of an item not yet registered (`giveWeapon`,
  `setWeaponSlotWeapon`, a script `spawn` of an item, a drop): a test that
  hands a player weapons by hand registers them first
  (`GameHost::precache_items_for_test`). Menus and icons may precache any
  time.
- Past that wait `setModel`, `attach`, `setViewModel`, `setShader`,
  `setText`, `label` and the objective icons only find a name already indexed
  (`Allocators::index_precached`). `statusicon`, `headicon` and `shellshock`
  never index one, so a test that sets one fills its configstring first.
- `attach` of a pair the entity already carries, or of a seventh model, is a
  script error, and its tag indexes nothing. A player's tags take their
  configstrings at his own end frame (`client_attachments`; object-model doc
  24). `addTestClient` runs the connect callback inside the call and the
  `begin` waiters after the caller's step (25).
- The weapon builtins queue `WeaponOp`s, and any pass may drain them (a
  vehicle round's callbacks drain every slot's). The playerstate's ammo is
  the queue's alone: `self spawn()` queues its emptying as
  `WeaponOp::TakeAll` and the spawn pass keeps `ps.ammo`. A reset of ammo
  outside the queue lands out of order with the loadout; a spawn came up with
  every weapon at 0 rounds (object-model doc 20).
- On 1.5 and UO every script thread runs before the frame's anim update, so a
  script `bulletTrace` poses bodies at the last frame's time
  (`GameHost::dobj_time_ms`). A UO spawn's `setModel` rebuilds the DObj in
  the thread, so its clips run a frame ahead (`ClientSim::dobj_ahead`,
  `cod11-turrets.md` 13.7). The two cancel until clips change.
- A thread due on the last frame's clock runs before the frame's anim update.
  A player bone it asks for keeps that pose, with every bone above it, for
  the rest of the frame (`GameHost::dobj_posed`, movers doc 15.9). Its `bulletTrace` and `radiusDamage` pose
  bodies at that clock too and fix every bone they pose for the frame, as a
  bone ask does (`GameHost::dobj_time_ms`, combat doc 3.6). A gate replaying
  a `--probe-uo-weapon direct` capture sends `ProbeHold::framed` cmds: on
  even ones `leanhit_ab`'s standing cells read 0.1 off. Where a `setOrigin`
  drop lands rides the exact cmd times, which `--probe-uo-weapon` and
  `--probe-vehicle` log as `CMDS` lines and `ProbeHold::times` replays.
- Every trace that poses a player, script or engine, builds his DObj through
  `GameHost::dobj_posed` (`combat::DobjStamps`). Each client packet (on
  retail the bots' pass as one) and `G_RunFrame` start a stamp. On 1.5 and
  UO each build eases the controls a step from the last build's, so a body
  nothing traces keeps its controls. The stamps hold the player's
  `r.currentAngles`, which his script `angles` field reads and writes:
  `setPlayerAngles` or a script write tilts the traced body by its pitch and
  roll until his next cmd (cod11-combat.md 3.7). A new trace that skips the
  stamps poses a body retail never built, at angles 0.

### Assets, rendering, sound

- A coarse xmodel LOD ships no `xmodelparts`: its vertex bone ids index LOD
  0's bones. A model past its last LOD distance is not drawn at all (xmodel
  doc, "LOD selection").
- xanim translation keys are offsets from the bind pose. Root `tag_origin`
  sits at the feet.
- A non-player entity rotates through `AnglesToAxis`: positive pitch is nose
  down.
- A control bone (`back_*`, `neck`, `head`, `pelvis`) turns about the model's
  axes, not its own; about its own Y the body leans sideways. The torso
  pitch, torso yaw and legs yaw swing after the view on both server and
  client, and `tag_origin`'s local tag turns the body by the legs' yaw off
  the view, so a test that poses a turned body must step it to settle
  (combat doc 16.3, 16.4).
- A player's clip plays at the rate its ground speed gives, starts at a phase
  off the clip it replaces or the level time, and blends 120-250 ms (30 into
  a fire anim, a script line's `blendtime` where it has one: 100 into the
  stock jump takeoffs, 50 into two landings; one of 0 or less plays as none,
  and takes a fire anim's 30 away) (`vcod_common::animclock`,
  movers doc 15, 15.8.2). Its clock runs on level time and the slot number,
  so a pose A/B replays cmds on retail's level times. The client runs the
  same clock on render time and measures the rate on the newest snapshot's
  time and `trBase`. Both pose through `playerpose::pose_player`: the torso
  and legs clips blend per bone as two tree nodes, weighted 1 and 0.01 under
  a torso anim.
- A 1.5 or UO server samples a clip at the engine's node time, a float
  stepped by 50 ms frames (`Layer::time`, `PoseInputs::node_time`), not its
  seconds (combat doc 3.1.4). A UO seat's leaves each
  step their own (`SeatRamp::leaf_times`) and stand still with their weights
  while their legs node is faded out (`SeatRamp::fade_held`). An MG42
  gunner's fire group takes its leaves' weighted mean
  (`set_sync_frequency`).
- A gunner's turret group is a node over row nodes (`skeleton::Blend`), each
  row normalized to its weight. On 1.5 and UO its rows and leaves carry their
  weights from frame to frame (`turretpose::GunnerTree`, turrets doc 13.9.4): a trace before the next end frame reads last
  frame's goals, a row or leaf just added at 0.001 times its goal, one just
  dropped at its old weight. A node any setter starts from 0 ramps from
  `0.001 * goal` (`Ramp::raised`), so a clip just set never reads 0.
- The 24/30/32 pt fonts span two or three atlas pages per glyph, named in the
  `.dat`. HUD colours are display values, scaled into the framebuffer by the
  material's gen (`colour_scale`) in the HUD pass.
- The scene target holds retail's framebuffer bytes: textures upload without
  sRGB decode and blends run in byte space. The overbright x2 lives only in
  the gamma pass's ramp, so a pass that draws a display value scales it by
  `identityLight` (0.5 full screen, 1 windowed) first. `vc_hdr 1` swaps the
  world's target for a float one that keeps the same units and is
  tonemapped back to bytes before the HUD (`crate::post`).
- Effect shaders live in `fxshaders/` in `pak5.pk3`. Some map paths have a
  leading slash.
- A level's gamestate prewarms its models, effects and their images
  (`prewarm_level` in `lib.rs`). A new thing the client draws or plays off
  an event goes in that list, or its first use stalls a frame. Loaded sounds
  stay out of it: `SoundBank::load` decodes one on a thread at its first play,
  and its voice waits (`Handle::Waiting`). The load reads their lengths alone
  (`AudioSystem::prewarm`).
- The asphalt sound alias suffix is `asphault`, and vcod uses that spelling
  on purpose.
- The probes' flat floor on mp_carentan (`probe_legs`, `probe_bump`,
  `probe_passthru`, z -151.875 at y -376) is the map's bottom brush, 145
  under the garden terrain. A view from there shows walls floating over sky:
  the town from below, not a culling bug.
- Portal walk: a portal's plane faces out of its owning cell. vcod adds
  over-marking passes in `common/src/vis.rs` for the mp_ship decks; what
  they cost is in bsp-ibsp59-format.md, "How the retail client draws the
  world".
- No cell lists a brush model's soups. `WorldVis` marks them by the model's
  bounds against the frustum, and the renderer keeps only those whose model
  a snapshot entity carries (movers doc, "The client").

## United Offensive 1.51

### UO wire

- A UO script model or turret carries its model in `xmodel`, not `index`
  (`G_DObjUpdate`). A brush model keeps its number in `index`.
- Protocol 22 sends an `eType` 12 entity (a vehicle) through a second
  netfield table behind a select bit after its number. A decoded
  `EntityState` keeps the main table's order whichever table carried it
  (`Cod1Wire::vehicle_field_slots`). Its `bits -100` fields are 16-bit
  angles held as f32 degrees; one equal to its base after quantizing is
  nudged a mantissa bit so a capture re-encodes.
- UO's `eType` 9..15 are its own (`flags::ET_VEHICLE_V22` and kin) and
  `ET_EVENTS` is 16: ask `Cod1Wire::event_of`, never `eType >= ET_EVENTS`.
- Its events, `eFlags`, `pm_flags` and means of death are mapped onto 1.1's
  at decode. The predictor's ring is too (`predict::from_wire`), or every own
  shot plays twice (`coduo-movement.md` 15).
- The configstring blocks and the fixed slots past 11 (UO's fog is 13, its
  start time 14) are `Cod1Wire::cs`, never the `CS_*` constants. The ammo and
  health items follow `Cod1Wire::max_weapons` weapon rows
  (`weapon_table::static_item`: 65..69, UO 129..133).
- UO's own events, its `EV_BULLET_HIT` and its projectile explodes keep their
  UO number under `EV_FOREIGN` (`EV_UO_*`). Its sprinting, winded and
  overheated `pm_flags` sit above bit 23 (`PMF_*_V22`), so a 1.1 handler
  never fires on one (`coduo-diff.md` 19).

### UO map cycle and script

- UO's `map` reads `<map>_<gametype>.cfg` before the load and runs it after:
  the file goes ahead of the console queue (`Server::exec_file`), so its
  `set`s miss the level's init. The gametype is the running one, not
  `cfg.gametype`, which already holds a latched `set` (coduo-diff.md 26).
- 1.1 and 1.5 refuse to compile a script naming a UO-only builtin, so a
  probe shared with them cannot log `getTurretHeat`; UO's measurements of
  such builtins go in a UO-only probe (`probe_turretheat`).

### Movement and weapons

- The last 314 of mp_foy's 1404 props draw and clip nothing: an empty value
  in the entity string ends the clip map's pass (`props::clip_blocks`,
  xmodel-v14-format.md 5.3.2.3). CoD2's pass reads on past one, and its
  mp_harbor opens with one. A bot's sight stops at the 213 of them that have
  collision surfaces (`CollisionWorld::sight_trace`).
- UO's sprint button is `buttons` 0x8 (`msg::BUTTON_SPRINT_V22`), sent to a
  UO server only.
- UO's `satchel` and `binocular` are slots 6 and 7 of their own. A weapon
  of slot 3..7 swaps only what sits in its slot, never the primary
  (`pickup::empty_slot_for`, coduo-diff.md 12.1).
- An LMG's sight flag is its bipod (`PlayerState::deployed`). Nothing else
  sets 0x20 on one, and the deploy writes the stance itself
  (`coduo-movement.md` 7).
- A bipod weapon (`lmg`, `spotter`) has no sight layer in the view weapon.
  `weapAnim` 0 with `pm_flags` 0x20 is its deployed rest
  (`lmgDeployedAnim`), and 19 and 20 its deploy and breakdown, stretched
  over `adsTransInTime` and `adsTransOutTime`. Read as plain idle, the gun
  sat at the hip between bursts with the button held
  (`coduo-movement.md` 7.1).
- A crouched `trigger_mount` reaches the client as hint 7 with value 0 (the
  server's own contents found it), so the predictor deploys it standing for a
  snapshot, as retail's would (11). The server's pmove point contents meet
  the mount triggers (`MoveWorld::with_boxes`); the client's never do. A
  replay of a capture with a script mount gives its `MoveWorld` the box
  (`moves_ab`'s `script_mounts`, 11.1).
- UO has a grenade cook, started only by the sight button's edge on a pulled
  grenade (`weapon::cook`, `coduo-movement.md` 12).
- UO's prone check traces water (mask 0x810031): a body can't start in it
  and a feet or chest sample on it misses (`coduo-movement.md` 17.1).
- A UO rocket's splash peaks at 100 (the launchers' `explosionInnerDamage`,
  200 on 1.1 and 1.5): only the struck player dies. The direct hit runs
  `Damage_Falloff` over the distance flown and takes the contact as its
  point; only the blast rises 4 off the face (`coduo-diff.md` 21.1.1).

### Vehicles

- A seat's pmove moves nothing. The body is put at the seat tag in
  `ClientEndFrame`, so the predictor keeps the snapshot's origin. The view's
  12000 pitch clamp (16000 on foot) and the jeep passenger's arcs push
  `delta_angles` (`coduo-vehicles.md` 3).
- The server places the rider off the vehicle as posed before the frame's
  step, and the step reads the rider's last run cmd, not the last received
  (`coduo-vehicles.md` 11.4, 12).
- The cmds left in an exit's frame run linked and move nothing (`pm_type` 1
  until `G_RunClient`, 11.2) but stand the rider's legs up: 1.5's and UO's
  `PM_Footsteps` select a linked player's idle, airborne or not (14).
- An undriven vehicle thinks on its own turn in the entity pass, by number,
  the driven ones after it. A pushed vehicle moves the frame after the hit,
  and what is linked to it moves with it (12, "The think's turn").
- A vehicle's `eType` 12 and its sound blends' 9 are not 1.1's types. The
  server builds them with `game::wire::ET_RAW`, so the protocol map leaves
  the type alone and still maps the events.
- Vehicle clip brushes (contents 0x200) are in the collision world; only a
  vehicle's clipmask meets them.
- A vehicle's box sweeps clip brushes through retail's box arm
  (`clip_brush_box`): its leave fraction takes no epsilon. Q3's backed-off
  leave cleared mp_peaks' clip post where retail's probe struck it
  (`coduo-vehicles.md` 17.5).
- A vehicle's step reads its wheel tags off its current model, so
  `setModel` re-reads them (a jeep's wreck settles on its death model). The
  walk of the pool that keeps a resting vehicle stepping runs on each pass
  and sees a push made earlier in the think; read once a think, a wreck's
  duplicate stood on its BSP pose (`coduo-vehicles.md` 17.6).
- A vehicle's collmap clips as that vehicle's own model instance
  (`CollisionWorld::set_model_instance`; one inline model serves every
  vehicle of a kind), passed by its own traces as `Pusher::Copy(entity)`.
  Its brushes clip in lump order and a contact at fraction 0 ends them, so a
  later brush never reads a sweep all solid (`coduo-vehicles.md` 11.7).
- Its hull against rounds, missiles and blast probes is the xmodel's
  collision posed per bone (`vehicle::placed_models`), not the collmap. The
  server poses it with `Scr_Vehicle_Controller`'s controls only
  (`vehiclepose::apply_hull`): the steering wheel and front wheels stay at
  their bind there, unlike the drawn pose. A body's broad box is the fixed
  (-64,-64,-32)..(64,64,72), and a bone past what the trace already met never
  scores (`coduo-vehicles.md` 13, "The silhouette").

### Rendering and sound

- UO's impact tables spell their explode paths with backslashes. `Pk3Fs`
  reads `\` as `/`, as the engine's lookup does (coduo-diff.md 19.1,
  "Backslashed rows").
- A rider poses through the server's `Controllers::rider` and
  `playerpose::seat_inputs` on both sides, but the cgame scales the jeep's
  steer by 1/60 where the server takes 1/45: a drawn seat is
  `BodySeat::drawn` (`coduo-vehicles.md` 9, "Other riders").
- A sound blend entity (`eType` 9) is never drawn, so `step`'s entity
  positions never move its voice. `AudioSystem::set_sound_blends` places it
  on its vehicle every frame (coduo-diff.md 16).
- A stock lmg has no `fireSound`: its shots sound only through the fire
  loop, which arms on a player body's event alone. The own shots come off
  the prediction, so `play::events::game_event` must build them as
  `ET_PLAYER` with the mount and seat bits; with `eType` 0 the own MG was
  silent (coduo-diff.md 19.1, "MG fire loop").

### UO bots

- A standing body can stand where no box fits, and laid down there it never
  rises: every way a bot goes down passes `Bot::no_rise`, the LMG's prone
  deploy through the sight button included.
- The graph is built without the vehicles. One that holds still 20 ticks
  blocks its nodes (`Server::park_vehicles`): a test that parks one by hand
  waits those ticks.
- Friendly fire is on in every stock gametype: UO's `default_mp.cfg` sets
  `scr_friendlyfire 1`, and `_teams.gsc`'s `"0"` applies only to an empty cvar
  (coduo-vehicles.md 13.10).
- A turret's yaw (`angles2[1]`) and its gunner's (`origin2[1]`) are in the
  hull's own frame (coduo-vehicles.md 2). Turn the gun out of it with
  `Physics::world_yaw`: added to the hull's yaw it is degrees off on a slope.

## CoD2 1.3

### CoD2 wire and netcode

- The server builds its entities in CoD2's numbers as it builds them
  (`HostProfile::entities`, `cod2_wire::COD2_ENTITY_NUMBERS`: types,
  `eFlags`, `trType`s, ring events), held in vcod's `EntityState` over 118's
  table (`Cod2Wire::as_cod1_shim`, identity maps) until the engine takes
  `EntityState2`. `cod2_wire::to_cod2_entity` only copies, so a CoD2 builder
  that writes a 1.1 number sends it as is (cod2-protocol.md 15.9).
- Voice packets carry the qport, and retail's `SV_VoicePacket` reads it as
  a signed short: a client on qport 0x8000 or more is never heard. A probe
  or client that talks keeps its qport below that, and two clients of one
  process need two qports (cod2-voice.md 3, 6).
- Inline: `cod2-protocol.md` 4.4 (a primed client's first cmd is its
  last thought), 15.6 (empty clip names number the weapon slots), 15.7 (a
  dropped spectator's slot and the restart's waiters), 17.5 (download
  names), 18.2 (the client keeps sending through an outage),
  18.4 (the net line's ease); `cod2-killcam.md` 1.1 (the skip key).

### CoD2 map cycle

- A `fast_restart` (every script `map_restart`) restarts in place whatever
  `g_gametype` reads: the running script runs again under the new value.
  Only `sv_maxclients`' modified bit spawns: any write that moved it since
  the last spawn, set back or not, the spawn's own raise to the clients
  included. A test that wants the new
  gametype's script runs `map_restart` or `map`. `cfg.gametype` is the
  running script; serverinfo and `getinfo` read the dvar
  (`cod2-protocol.md` 15.4.1.3).
- `EngineCore::clients` follows the live `sv_maxclients`: a spawn lifts
  the dvar to the highest slot in use and resizes; between spawns the
  slots past it (a script's `setCvar`, an in-place restart's latch) wait
  in `Cod2Game::past_maxclients`, outside every engine loop. Index a slot
  through `clients.len()`, never `cfg.max_clients` from startup (15.4.1.3,
  15.4.1.4).
- Configstrings 0, 1 and the dvar mirror change only at the next frame's
  head, and only when a write changed a dvar with bit 4 (or a script's
  mark), 8, or a mirrored one (`Cvars::take_modified_flags`); `getstatus`,
  `serverinfo` and `systeminfo` read the live dvars. A test that writes a
  dvar ticks a frame before reading configstring 0. A load clears a
  script's `setCvar(.., true)` mark only on dvars sorted at or past
  `sv_cheats`, and no console `sets` (`cod2-protocol.md` 15.4.1.5). A fresh `makeCvarServerInfo`
  dvar reaches the mirror only with the next mirrored write, and then in
  the block's first empty slot, not its sorted place: mid-level the block
  is not sorted, only a spawn sorts it.

### CoD2 movement and collision

- Inline: `cod2-movement.md` 7 (`0.2f32`), 10 (stance and eye), 11 (the
  ladder), 17.2 (the captures fixed).

### CoD2 combat and items

- A weapon file key takes its first value: appending `\key\value` to a
  stock file whose key is already there, empty, changes nothing
  (`weapon::parse`).
- The level's world holds the static models, for `shot_trace`, `static_trace`
  and `item_trace`. A `G_TraceCapsule` sweep (items, spawns) passes them on
  retail: it goes through `move_trace`.
- A script model clips a surface at a time under its stored bounds, as on
  CoD1: a clip of every triangle at once stops a round short of retail
  (`cod2-combat.md` 2.4.2).
- Inline: `cod2-combat.md` 6.3 (the client ignores `a`), 9.1 to 9.5 (the
  weapon replay's numbering, damage directions, a blow on a dead body, the
  gunner's angles in `f32`, round starts, the stumble blend, a resting
  frag, the hit pose); `cod2-turrets.md` 11 (a round on a body);
  `cod2-player-anims.md` 1 (indexing the models).

### CoD2 script

- A dvar registered with a domain (`COD2_DVARS`, `cod2::oob`'s
  `SV_INIT_DOMAINS`) refuses a `set` off it with only a log line: a test
  that wants `g_maxDroppedWeapons 0` gets the value it had. Set it before
  the load, where the registration clamps it (`cod2-combat.md` 6.3.1.1),
  with two exceptions. A cheat-flagged one (`jump_*`, `player_*`, `bg_*`,
  `g_friendlyfireDist`, `g_mantleBlockTimeBuffer`) resets to its default
  there while `sv_cheats` is 0, even on its domain. `timescale` and
  `dedicated` are registered in `Cod2Server::new`, before the command line,
  so they refuse it. A value it takes reads back rendered: `07` reads `7`,
  `7.50` reads `7.5`, a bool's `5` reads `1` (`cod2-protocol.md` 15.4.1,
  15.4.1.1).
- The console's `set` (`exec("set ...")`, rcon) is not the script's: it
  refuses read-only, write-protected and, with `sv_cheats` 0, cheat dvars,
  and `sv_maxclients` and `g_gametype` wait for the next load (`set
  g_gametype sd` reads the old value until a `map_restart`, `map` or
  `fast_restart`). A test that wants a value now calls `set_cvar`
  (`cod2-protocol.md` 15.4.1.2).
- `cod2-efx.md` 6.6 (script effects on the server: the `_union.scale`
  word) sits between script and rendering.

### CoD2 assets, rendering, sound

- A player's muzzle flash is not `CG_FireWeapon`'s: it only sets a flag,
  and `CG_AddPlayerWeapon` plays it on the gun's `tag_flash` at the next
  draw (the view weapon's for the playerstate's events). The view
  weapon's tags exist only once the gun is placed, after the view
  effects, so `cod2_client` spawns the view's flash and brass in its
  `view` step, not with the other effects (cod2-efx.md 6.8).

## CoD4 1.7

### CoD4 wire and netcode

- Configstrings 0, 1 and the dvar mirror change only at the next frame's
  head, and only when a write changed a dvar with bit 4 (or a script's
  `setDvar(.., true)` mark), 8, or a mirrored one
  (`Cvars::take_modified_flags`); `getstatus`, `serverinfo` and
  `systeminfo` read the live dvars. `set_cvar` no longer rewrites them: a
  test that sets a dvar ticks a frame before reading configstring 0. A
  fresh `makeDvarServerInfo` dvar reaches the mirror only with the next
  mirrored write (`cod4-handshake.md` 2.1), and then in the block's first
  empty slot: mid-level the block is not sorted, only a spawn sorts it. A
  mirrored value that is a constant configstring's text skips the block
. The engine mirrors 90 dvars; `scr_*` and `ui_*` are there only
  once a script makes them, so a probe level's slots differ from
  the stock `war`'s.
- A gamestate keeps the old level's snapshots in `Client::snapshots`
  until the new level's come. Read the level through
  `Cod4Session::level_snapshot`, as the cmd clock, the cmd and `spawn()`
  do: a clock off the old level's newest snapshot stopped the cmds that
  take a primed client into the world, and a test reading
  `snapshots.last()` for a spawn on the new level passed on the old
  level's body (`cod4-netfields.md` 14.3.2).
- A CoD4 cmd's stamp is not unique: the client makes one each frame,
  stamped 0 until the level's first snapshot and again at the clock's
  hold or cap, and the server thinks the first of a stamp only. Its
  `last_cmd_time` is the old level's until the new level's first move
  takes the client into the world with that move's first cmd
  (`cod4-netfields.md` 14.3.3). Prediction skips a cmd at or before the
  predicted `commandTime`, not the snapshot's. Frames that make no cmd
  send no move, so the server's delta base stands still. On a map of
  90 or more entities the snapshots then push that base out of the
  client's parse rings, and the client refuses them
  (`cod4-map-sweep.md` 7).
- Inline: `cod4-handshake.md` 9 (the kick string's format);
  `cod4-netfields.md` 12 (the watched view takes the entity's angles);
  `cod4-client-view.md` 2 (the camera's pitch limit) and 17 (the gun hangs
  on `ps.viewangles`, not on the swaying view); `cod4-demos.md` 1
  (which demo player opens).

### CoD4 map cycle

- A CoD4 bot never writes a message, so the commands it reads must be marked
  sent (`reliable_sent`) as well as acknowledged. 1.7's
  `SV_AddServerCommand` squashes only unsent ones; a squash of one already
  read moved the next level's team menu under the acknowledge, so no bot
  played past a map change.
- The console's `set` of `g_gametype` and `sv_maxclients` waits for the
  next spawn, `fast_restart` included. A test that wants a value now calls
  `set_cvar`; one that runs a line which `exec`s calls `run_line`, not
  `exec`, which leaves the file's lines in `EngineCore::inserted`
  (`cod4-handshake.md` 14.5).
- A `fast_restart` keeps the registered weapons (`Carry::cod4_weapons`)
  as it keeps the configstrings. A restart that registers them again from
  `defaultweapon_mp` sends 2258 and 2314 to every client; retail sends
  neither (`cod4-handshake.md` 2.1.3).

### CoD4 movement and collision

- Inline: `cod4-gsc.md` 9 and 9.4 (the use key, the linked player's frame,
  `linkTo` on a tag); `cod4-pmove.md` 21 and 21.1 (movers, a pitched brush
  model's clip).
- Every point 1.7's server rebuilds off a trace (the script traces, a
  round's leg, the melee, a missile's step and floor snap, the gunner's
  z, `StopFollowing`) is `start + (end - start) fraction` kept and rounded
  once: `x87::lerp_stored`. glam's `lerp` rounds `start (1 - f) + end f`
  in floats and parted from retail on 218 of the bullet take's 400 points
  (`cod4-collision.md` 3.4.1).
- 1.7's position test, the server's and the client's, passes a brush the
  box only touches (`cod4-collision.md` 3.3). A test that looks for free
  room with `ClipMap::trace(p, p, ..)` takes a box flush with a wall as
  room, and the box is the trace's capsule: its radius is the lesser of
  the x and z halves, so a 72 by 72 by 56 box tests a 56-unit cube.
  `part_edges`' step search took mp_crash's doorway threshold that way,
  and the cylinder props dropped there at 45 degrees came to rest sunk 3
  to 7.5 units into it. Retail sinks them the same: the cylinder
  collider gives no contact when the side line falls off the face, and
  the sweep holds the body (`cod4-gsc.md` 3.6.10). The search grows the
  box by 0.125.
- A ragdoll's joints are built in the model's base pose under the
  corpse's entity, before the bodies are placed at the snapshot, so their
  limits are the base pose's; and the build's 15-times friction never
  reaches a step, state 4's update resets it first: kept for the first
  step, it puts the bodies 60 times further off retail's capture
  (`cod4-player-anims.md` 10.7). Built at the origin, the first step
  lands 13 times further off.
- The bones a ragdoll does not set take the death anim's locals of the
  frame under the ragdoll's, and the anim plays on after the build: feed
  the corpse's pose every frame. Fed only until the slot simulated, a
  foot was drawn 27 degrees off retail's once the anim ended
  (`cod4-player-anims.md` 10.7.2).
- A trace's owner tests read the engine's `r.ownerNum` (missiles,
  turrets, a player in a vehicle), never a script's `ent.owner`: 1.7 has
  no such field, and a script model is passed as the pass entity alone.
  `bulletTrace` (`SV_Trace`) also passes what shares the pass entity's
  owner, a thrower's other grenade; `bulletTracePassed` and
  `sightTracePassed` (`SV_TracePassed`) do not (`cod4-collision.md`
  3.4.1.3). A model-less script model is a point, not its ±1 link box,
  and the passed traces' sight kernel stops every line aimed at it within
  1, short of it or past: its backoff is a length, the trace's a fraction
  (`cod4-collision.md` 3.4.1.6). They meet a client's body through the
  same kernel: a line aimed at its capsule blocks within 1 of its box
  (`cod4-collision.md` 3.4.1.7). A static model's contact takes its surface's contents, not the world
  trace's; the bullet take compares them (`cod4-collision.md` 3.4.1,
  3.4.1.2).

### CoD4 combat and items

- Cmds are thought on arrival, so a hit lands between the victim's cmds of a
  frame as the two clients' packets arrived. A gate replaying two retail
  captures sends each frame's packets in the order retail got them
  (`cod4::capture_ab`); a fixed order read as damage applied a frame late
  (cod4-combat.md 15). Two probes' sends can tie to the ms: the pair's
  `ties` names retail's order off its snapshots (cod4-gsc.md 9.1.1).
- A killcam's archived playerstate is coded against a raw keyframe, one
  every `sv_fps + 1` frames counted from the first `SV_Frame`: the spawn
  frames archive nothing. Coding every frame once, or counting the spawn
  frames, reads a negative angle a short nearer zero (cod4-combat.md 7.2).
- 1.7 snaps with `(int)` casts, which give +0 where Rust's `trunc` gives
  -0, and a -100 angle field sends -0 as the smallest float: snap with
  `as i32 as f32` (cod4-gsc.md 9.1.1).
- The end frame's swing reads the `MOVETYPE` the frame's cmds wrote, as on
  CoD2: call `PlayerBody::script_movetype` ahead of `animate`. Without it
  a strafe's legs swing a frame late and the head reads 0.05 units off
  (cod4-player-anims.md 8.1).
- An entity no client sees still takes a number: the battlechatter's
  `playSoundToTeam` on `begin_firing` spawns a temp entity no snapshot
  carries, and the claymore it speaks for lands one number up
  (cod4-combat.md 10.2.2).
- A freed entity's threads run on and its script fields read to the end of
  the frame (cod4-gsc.md 11.1). A stock loop on an entity ends by
  its `endon("death")` alone, so a free that skips retail's `death` notify
  leaves the loop running for the rest of the level.
- A blast walks 1.7's world sector tree, whose lists ascend by number, but
  a probe that logs each victim from its own `waittill` thread prints them
  newest notify first. Read a take's `damage` lines in reverse before
  pinning a walk order (cod4-collision.md 3.4.1.5.1).
- A `fast_restart` (every script `map_restart`) keeps 1.7's sector tree,
  its static models where the last round's push-downs left them; only
  `SV_SpawnServer` builds a fresh one. `Cod4Level::take_carry(true)` hands
  it on, and round 2's blast order depends on it (cod4-collision.md
  3.4.1.5.1.1).
- A dead player's end frame still runs `BG_PlayerAnimation` with his
  death anim, so the next spawn starts the idle at 0. A clone's copied
  clips miss the step of its first frame (its DObj is built after the
  step pass): hold them a frame. Either slip moves a fresh corpse's hit
  boxes by up to a unit in its first frames (cod4-collision.md 3.4.1.8.2).
- A corpse's drag sums `base + forward x + left y` on the x87 stack and
  stores once, the left's x unstored (`CorpseWorld::drag`). Storing after
  the forward term, as CoD2's `drag_stored` does, put a dragged clone up
  to 2 ulps off retail's origin (cod4-collision.md 3.4.1.8.2.2).
- Inline: `cod4-combat.md` 3.2 (the eye and gun angle bytes), 5 (the
  corpse's bit, `suicide`, the end-frame draw), 6.2 and 6.2.1 (1.7 takes a
  dropped weapon in the next frame's touch pass, falling or at rest, within
  36 across and 18 below to 88 above the origin), 7.1 (the last-cmd word),
  10.2, 10.2.1, 10.2.2, 10.3, 10.8, 10.10 (missiles, sticky grenades and
  claymores, the burst,
  flash and concussion, `radiusDamage`), 13 and 13.1 (rounds on script entities), 14 (entity
  numbers).

### CoD4 script

- A level load puts every cheat protected dvar of `game::cod4::dvars`
  (`jump_*`, `player_*`, `bg_*`, `perk_*`) back to its default while
  `sv_cheats` is 0, a `--set` before the load too, and a write off the
  dvar's domain is refused with only a log line. A test sets one with
  `set_cvar` after the load, or sets `sv_cheats` 1 first
  (`cod4-handshake.md` 14.5).
- `CountPlayers`' shared `level.players` array is under
  [Script host and VM](#script-host-and-vm).
- `G_ClientDoPerFrameNotifies`' waiters (`weapon_change`, the firing,
  night vision and sprint pairs) run in the same `G_RunFrame`'s last
  thread pass, after the entity pass. Left for the next frame's pass, the
  night vision take's prints read 50 ms past retail's (`cod4-combat.md`
  10.2.3.1).
- Inline: `cod4-gsc.md` 3.1, 3.2, 3.4 (`ET_FX` fields, hardpoint models,
  `linkTo`), 8 (brush entities on the running level), 10 (`level.players`
  string keys).

### CoD4 HUD

- Inline: `cod4-hud.md` 5 (hudelem bars), 7.1 (chat scrolling), 12 (script
  menus and the qport), 15.2 (action slots), 15.8 (the minimap after a
  rotation), 16.4 (death icons), 20 (the cursor hint's font), 23 (bars, the
  board's menu, the top bar); `cod4-front-end.md` 10.2 (`LEFT` and
  `RIGHT`).

### CoD4 assets, rendering, sound

- A CoD4 player's control bones turn in `tag_origin`'s frame, not the
  model's as CoD1's do (`vcod_cod4::skel::player_mats_sampled`, both the
  server's hit poses and the client's drawn bodies).
  `PoseBuffer::bone_worlds` of a CoD4 body still holds CoD1's turn: a body
  strafing 45 degrees has its head 5 units off (cod4-player-anims.md 8).
- `iw3mp.exe`'s x87 runs at double precision, not Direct3D's single: it
  creates its device with `D3DCREATE_FPU_PRESERVE` over the CRT's `_PC_53`
  (cod4-player-anims.md 11). A port of the client's arithmetic keeps
  doubles between the binary's stores; its stores are not the server's.
- A trace the client runs (the physics worlds' after-frame sweep, the
  ragdolls) goes through `ClipMap::trace_client`: `iw3mp.exe`'s brush,
  triangle, edge, corner, border and cull kernels store values
  `cod4_lnxded`'s keep, and the server's trace put a swept body a z ulp
  off retail's (cod4-collision.md 2, 3).
- 1.7's position test of a cube in a triangle meets the point nearest
  `2 v0 - p`, not `p`, on the client (0x4f0b70) and the server (0x81156c1)
  alike (cod4-collision.md 3.1). It is retail's arithmetic, kept on
  purpose; `pos4`'s vectors fail on the textbook closest point.
- `tools/re/x87emu.py` defaults to the client's 53 bits: a `cod4_lnxded`
  kernel run there answers as an `f64` port does, not as the server, and
  vectors taken so pass a port that parts from the server. Run the server
  at `prec=64`; its vector scripts keep the 53-bit answer beside it where
  the two part (cod4-collision.md 3, 3.1).
- A live body the view cannot reach is stepped, not posed
  (`Cod4Players::posed_where`, cod4-client-perf.md 51): it has no tags
  or head until `Cod4Players::finish` or `head` poses it. A new reader
  of `Cod4Players::tags`, `heads` or the client's `weapon_tags` finishes
  the bodies it reads first, as `sound_and_fx`, `effects_frame` and
  `names_frame` do.
- The sun's colour (`sunDiffuse`, `sunSpecular`) is `GfxWorld::sunLight`'s,
  not the comworld primary light's. The primary light is 1.2 to 1.7 times
  brighter, and the film's light tint widens the gap: sunlit bodies and
  walls drew too bright (cod4-world.md 9.6.1). The direction agrees.
- Inline: `cod4-player-anims.md` 8 and 9 (aim and lean, the corpse's
  models); `cod4-world.md` 9.4, 9.7, 9.9 (lighteners, reflection probes,
  the cell walk); `cod4-effects.md` 2; `cod4-client-perf.md` 18, 20, 23
  (hidden parts, configstring 1, the resident set).

### CoD4 bots

- A CoD4 graph clips the brush entities that stand once the level has run a
  frame (`nav::cod4::BrushedClip`), and its cache key carries their set. A
  test's `bot_world(.., Vec::new())` and `nav_build` clip the clip map alone.
- Jump edges stay as CoD1's walks prove them: walked again under 1.7's pmove
  and dropped where it missed, bots stalled by the dropped ones.
- At a wall flagged for the mantle, pmove climbs where the bot meant to jump,
  and may carry it over. Such a jump edge keeps the climb's landing and fall
  (`NavGraph::land_jumps`).
- 1.7's `kill` wants `sv_cheats`, so a bot held in a crease leaves through the
  team menu (`BotWorld::respawn`). The menu thread waits on one `menuresponse`
  at a time: a second `mr` in one frame is lost.

### CoD4 tests

- The live tests' clock, `run_held` and memory: `docs/dev/testing.md`, "CoD4
  live tests".
- `tools/run_probe_cod4_gsc.sh` installs the probe as `war.gsc`, so no
  `_gameobjects` pass runs and every `script_gameobjectname` entity (the
  S&D bomb objectives among them) stands. A test replaying such a take
  loads the probe as the gametype (`Cod4Server::set_script_overrides`),
  not stock `war`, or a trace meets the floor under a deleted model
  (`cod4-collision.md` 3.4.1).
