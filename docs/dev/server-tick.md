# The server tick

Read this before moving work inside a server frame. Moving a step across this
order makes a snapshot or a later round read a frame-old field.

## One skeleton for every game

`Server` is `engine::Engine<Cod1Game>`, `Cod2Server` is
`engine::Engine<Cod2Game>`, `Cod4Server` is `engine::Engine<Cod4Game>`. Each
is an `engine::EngineCore` (`core`) beside the game. `engine::tick`
(`engine/game.rs`) is retail's `SV_Frame` order, calling the game's
`GameModule` hooks:

1. `frame_head` (CoD1's `Cbuf_Execute`, its `quit` and `killserver` stop).
   Then, when a frame runs: with `svs.time` past 0x70000000 (21.7 days) the
   server shuts down, its clock restarts at 0 (`EngineCore::restart_clock`),
   `map <the running map>` is queued and the tick ends. Else `HEAD`'s order
   of configstrings 0/1 with the cvar mirror, the bots and the pings, each once.
2. Per owed frame (at least `MIN_FRAMES`: CoD1 1, CoD2 and CoD4 0): the
   clock, the queued cmds under `ThinkTiming::InFrame` (CoD1's
   `replay_moves`; CoD2 and CoD4 think each cmd as its packet arrives,
   `OnArrival`), `run_frame`,
   the archive between frames, `frame_out`.
3. `SV_CheckTimeouts` on the advanced clock (the stale zombies freed there),
   then `engine::send_messages`, the one `SV_SendClientMessages` pump:
   `snapshots_begin` once, then in slot order each slot `message_due` gets
   `next_fragment` if one is left, else `send_client_snapshot`, then
   `snapshots_end`. The pump serves every state on its own slot's turn: a
   zombie's message and a client not in the world's bare one go out between
   their neighbours' snapshots (`cod11-server-handshake.md`, "The order of a
   frame's messages").
4. The last frame's archive under `ARCHIVE_AFTER_MESSAGES` (CoD1's
   `snapshots_end` archives its own), then the heartbeat.

What a round shares between its clients lives in the round's `Snapshots` and
dies with it:

- CoD1 links an entity (`SV_LinkEntity`'s clusters) for the first client
  that asks, in a table beside the live frame and one beside each archived
  frame a client replays (`archive::FrameCull`). CoD2's is `Culled`.
- CoD1's `snapshots_begin` builds each client's own playerstate once
  (`ClientSim::end_frame_wire`); its snapshot, its followers and the archive
  copy it. `archive_between` runs without one and builds its own.
- With only bots connected nobody reads the world: CoD1 and CoD2 then
  archive a frame without entities (`FrameRing::push_unread`). The game's own
  writes stay in that arm: the newborn bodies' re-read and the expiry of
  `r.broadcastTime`. Bots' killcams read the clients' views and the
  archive's length, which every frame keeps. A client's own killcam is
  trimmed to the frames since a client was there, as one on a young level is
  (`FrameRing::lookup`'s `reader`).
- CoD4's round has one roster and one world (`Cod4Level::world_round`), which
  is also the killcams' archived frame. The `archive` hook builds it in a
  frame no client was due in, while anyone but bots is connected.

CoD4 1.7 sets two more consts (`cod4-server-frame.md`):

- `POST_EACH_FRAME`: the timeouts, messages, archive and heartbeat follow
  every owed frame instead, so a hitch sends one message per frame.
- `FRAGMENTS_FIRST`: the pump sends every due slot's fragment before any new
  message.

| Const | CoD1 | CoD2 | CoD4 |
|---|---|---|---|
| `THINK` | `InFrame` | `OnArrival` | `OnArrival` |
| `HEAD` | `CsBotsPings` | `CsBotsPings` | `PingsBotsCs` |
| `MIN_FRAMES` | 1 | 0 | 0 |
| `ARCHIVE_AFTER_MESSAGES` | false | true | true |
| `POST_EACH_FRAME` | false | false | true |
| `FRAGMENTS_FIRST` | false | false | true |

A tick is one `SV_Frame`: every frame the wall clock owes runs back to back
with only the archive between them, then one round of timeouts and messages.

`main.rs`'s `serve<G: GameModule>` is the loop for all three games. It
queues the stdin console's lines (`stdin_console`, read on their own thread)
and runs `drain_console` before it counts what is owed, so a slow
`map_restart` is caught up with a single snapshot (`cod11-map-cycle.md` 4.7). It hands each
socket packet to `Engine::packet_read` with its `engine::Arrival` (CoD1
stamps the move acks there, `Server::ack_stamp`). `engine::packet` checks
`accepts_packets`, then splits `SV_PacketEvent` on `is_connectionless` into
the game's `connectionless` and `client_packet`.

A step whose order differs between games is one of the consts or hooks,
never a branch on the game.

## CoD1's frame

`Server::game_frame` and `Cod1Module::run_frame_cod1` (`server/cod1_frame.rs`)
follow `G_RunFrame` / `ClientThink_real` / `ClientEndFrame`. The comments at
each step cite the section that measured it. In order:

1. Every packet's cmds in arrival order, each one a `ClientThink_real` with
   its shots traced and their callbacks run inside the cmd
   (`cod11-combat.md` 16).
2. Menu responses, the script threads.
3. Spawns, weapon, link and sim ops.
4. The entity pass, one entity at a time by number: items, links, movers,
   missiles, thinks, temp entity frees and linked clients. Each blast is
   walked on its grenade's turn and each mover's push on its own (14.7).
5. Every slot's end frame, then per slot the aim trace, `commit_pose` and
   that slot's turret, whose rounds deliver inside its turn.
6. Outgoing commands.

A silent client goes on its sixth stale frame. A zombie is freed in
`SV_CheckTimeouts`.

CoD2's order is in `cod2-protocol.md` 14.1. CoD4's is in
`cod4-server-frame.md`.

## What may wait

Nothing that can wait on the network, a child process or a person runs on the
tick thread or the client's window thread. Start a thread, poll it each frame,
and let its owner's `Drop` call it off. clippy refuses `to_socket_addrs` where
no `#[expect]` names the thread it runs on. The one wait left is
`gameCompleteStatus`, whose reply names the address it looked up.

Nor does a line of a log wait on the disk: a write sleeps until the file
system's commit while another program fills the disk. The server log on stderr
and `games_mp.log` go through `log_writer`, one thread for both and for every
server in the process. A line is stamped and formatted on the thread that logs
it. At `log_writer::BOUND` bytes not yet written the caller waits. A write
that logs would wait for itself, so `GameLog` logs the writer's errors at its
next line. These still wait on the disk:

- the end of a level, which closes `games_mp.log` behind its last line, and the
  next level's open;
- `ban.txt`, a script's own files, `--client-log` and `VCOD_TICK_TRACE`.

An end of the process waits for the last line, but for a Ctrl-C before the
first level is up or a second one: those wait a second at most.

## Panics

`vcod-server` contains a panic at the boundary where one input owns the
work (`vcod_common::contain`, `engine::contain`), so a bug costs that input and not every
player's game. `serve` turns the boundaries on for its thread once the
level is up; an in-process server (the client's) and the tests leave them
off and see a panic unwind as before.

| Panic in | Costs |
|---|---|
| a connectionless packet's handler | the packet; one log line a second at most |
| a client's netchan packet (`client_packet`) | the client: `GameModule::drop_sender` drops the slot holding the packet's address and qport with the reason `server error` |
| a script builtin | the script thread that called it, as `ErrorKind::Panic` (the VM's other terminal errors end a thread the same way); the frame runs on |
| the frame (`tick_frames`), the loop's console drain (`exec_console`), a command run over rcon, or a panicking client's drop | the level: the loop queues `map <mapname>` (CS 0's), the console's own map change. On CoD1 that is a `map_restart` (cod11-map-cycle.md 4.2). With no level up the panic came inside a load: the last map that ran, under its gametype (`rotation::Loads::good`). An rcon command still gets the output it had |

- The fourth level panic inside 60 s, or one with no map named, ends the
  process through `Engine::fatal`, as a server with no map left to load
  does (cod11-map-cycle.md 5.4.1): a panic the load itself repeats then
  stops instead of looping.
- `Engine::fatal` runs `GameModule::shutdown` before the process ends, as
  `quit` and `killserver` do: each client is told and sent his last message
  whole, the log takes its last lines, the masters their flatline.
- Retail's `Com_Error(ERR_DROP)` path is not recorded for these servers;
  loading the map again is vcod's choice. Exiting would end every player's
  game for one bad input, and the reload replaces the level's state, the
  part a panic leaves unknown.
- What a caught handler had changed stays. The drop and the reload
  replace the client's slot and the level; a connectionless handler holds
  little, though a `connect` that panics after taking a slot leaves that
  slot to its timeout. A builtin's partial work on the script heap stays.
- The binary's panic hook logs a panic that does not end the process and
  leaves the tty console alone: one a boundary catches, and one on a helper
  thread (the nav build, a bots' worker, a load's), which the log names. A
  helper's owner does without it or raises the panic again on the ticking
  thread. An uncaught panic on the main thread restores the tty and unwinds;
  one on the tty console's own thread restores the tty too, as it may hold
  the lock the log writer takes.
- A test arms a panic at a boundary through `engine::contain::inject` (`cfg(test)`
  only).

## Engine state

`EngineCore` is the engine state every game drives: transport, slot table,
configstrings, console queue, challenges, query limiter, bans, masters,
rcon limiter, `games_mp.log`, the game clock and `rand()`. A time on that
clock that outlives a level goes into `EngineCore::run`. A slot's netchan,
acks, ping ring, pacing, fragments and timeout clock are its `link`
(`engine::slot::Link`). What a gamestate starts anew is its `gamestate`, and
CoD1's keep what a level ends in `level` and a life in `sim`: each is
replaced whole.

- What every server answers alike over it (`tick_frames`, `handle_packet`,
  `push_console`, `take_outgoing`) is one `impl<G: GameModule> Engine<G>`.
- CoD2's and CoD4's slots are one `engine::slot::Conn`, and what the two
  engines run alike between a datagram and the level (the netchan's
  acceptance, the client commands, downloads, moves, drops and timeouts,
  the reliable ring, `transmit`'s pacing, `message_due`, `next_fragment`,
  `flush_game_commands`) is one
  `impl<G: ConnGame> Engine<G>` (`engine/conn.rs`); a step that differs
  is a `ConnGame` hook.
- The frame writers are the wire's (each wire's own `write_gamestate`;
  `WireGame::write_snapshot`, which `engine::conn::write_snapshot` calls).
  A game builds its frame in its own numbering (CoD1 maps 1.1's once a
  snapshot).
- `getinfo` and `getstatus` reply through `engine::answer_status`: the
  game's `GameModule::status` text framed by `WireGame::oob_packet`.
- `Cod1Game` (`server/cod1_game.rs`) still holds the engine state CoD1 keeps
  itself (zombies, pure check, rcon password and redirect, the killcam
  archive, `cfg`) beside its game module, `Cod1Game::module` (`Cod1Module`).
  `Lend` is what the engine lends the module for one call.

## The bots' threads

The bots' pass stays where `HEAD` puts it, on the ticking thread, and
every write it makes stays there, in slot order but for pass 3's loop.
After a tick that spent the plan budget its turns go by the wait for a
plan (`driver::plan_turns`), and the yells, respawns and seat changes that
come out of them land in that order. The cmds land by slot. Inside the pass
(`bots::driver::step`) two kinds of per-bot work run on worker threads
over `&` reads of the driver and the world:

- each bot's cover look (`cover::find`), taken after every bot's sense;
- each bot's plan (`driver::plan`): the retreat's cover, the hunt's
  vantage, the way given, the goal, the route (A*, the follower's walks
  and traces) and the drop and wall probes, over the state pass 3 starts
  with, the game's own hooks (`pre_route`, `pre_think`) left out.

Pass 3's loop then runs as on one thread and takes a planned part only
where its reads match: a route's game reads (`RouteIn`), view, goal, the
bodies it gave way to and, when it asked for a plan, a budget that covers
what its search used (the workers walk the routes in the loop's order, each
on what the ones before it left, so a bot with no budget to come searches
nothing); a
probe's feet and the creases it felt (`Creases::merge`). Anything an
earlier bot's turn or a hook changed fails the check and is worked out
there and then, so the bots move as on one thread: `bot_threads::`
(testing.md) runs one seeded match per game both ways and compares every
tick. What stays on the ticking thread: the commands, the enemy sight
(the games' levels are not `Sync`), the objective deal, the hooks, the
lob probe, `think` and the cmds (`bots/moves`).

CoD4's end frame keeps each playing body's pose inputs
(`Cod4Level::posed_bodies`, for the next frame's script tag reads) and
poses a body on its first read, on the ticking thread: few bodies are
read in a frame (cod4-server-frame.md 14.3). `bot_threads::` hashes those
poses too.

The workers are a pool per ticking thread (`driver::par`), woken after
the nav tick so they are on a core by the plans, spinning until the plans
are in, parked between ticks. `VCOD_BOT_THREADS=<n>` sets the threads, the
ticking one among them (default the cores up to 4; `1` runs the pass as
before it had workers).

## Tracing a tick

- `VCOD_TICK_TRACE=<path>` on `vcod-server` writes the tick's step log
  (`tick_trace`): a line per `SV_Frame` step, named after the retail
  function, with the slot it ran for, in execution order.
- `VCOD_TICK_PROFILE_MS=<ms>` logs each tick past `<ms>` with its phases'
  times and its wall time split into run, queued and asleep
  (`tick_profile`). The CoD4 soak's `VCOD_SOAK_TICK_LOG_MS` and
  `bot_match`'s `SPIKE_MS` print the same (cod4-server-frame.md 9).
