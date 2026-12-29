# Reverse engineering

Which retail binary answers which question, the scripts in `tools/re/`, and
the disassembly traps. What a binary says goes into the subsystem's research
doc with its address and an evidence label (`docs/research/README.md`,
"Evidence labels"). A branch or an instruction order read at a named address
range is VERIFIED (the instructions); which function it is, unless a string
names it, is INFERRED.

## The binaries

| Game | Module | Role |
|---|---|---|
| CoD1 1.1 | `main/cgame_mp_x86.dll` | MP client game: event dispatch, effects. The authority for the client. Image base `0x30000000`. |
| CoD1 1.1 | `main/game_mp_x86.dll` | MP server game. Image base `0x20000000`. |
| CoD1 1.1 | `game.mp.i386.so` (1.1d Linux) | the same as `game_mp`, with full symbols |
| CoD1 1.1 | `cod_lnxded` (1.1d Linux) | the dedicated server engine (`docs/protocol-1.1.md`) |
| CoD1 1.1 | `CoDMP.exe` | client netfield tables, sound system, efx renderer. Image base `0x00400000`. |
| CoD1 1.1 | `cgamex86.dll` | single-player. Its `EV_*` ids diverge from 173 up: wrong module for MP. |
| CoD1 1.5, UO | `game.mp.i386.so` (1.5b), `game.mp.uo.i386.so` (UO 1.51b) | read by the same `dump_*` scripts as 1.1d |
| CoD2 1.3 | `cod2_lnxded` | stripped, links the game in |
| CoD2 1.3 | Mac 1.3 MP binary (i386 slice) | keeps its symbols: the names for `cod2_lnxded` |
| CoD4 1.7 | `cod4_lnxded` (md5 `bf8448740b3f4cb74c2254f01af14cdd`) | the server; stripped, read with `objdump` |
| CoD4 1.7 | `cod4_lnxded-bin` (md5 `6b9995fa2e800664644da1c067779414`) | an earlier build beside it (`May 20 2008`); it shares code addresses with `cod4_lnxded` over much of the server but not data addresses (see the trap below); `cod4-fastfile.md`'s `Load_*` addresses are its, every other doc cites `cod4_lnxded` |
| CoD4 1.7 | `iw3mp.exe` | the client: menu commands, vision fields, default stats |
| CoD4x 21.3 | `cod4x18_dedrun` (md5 `543d59bdc5109556460d4562a7481681`) | the CoD4x server release, unstripped PIE; the binary only, never its source (`cod4x-protocol.md`) |

The md5s of the CoD1 modules are in `docs/research/cod11-events-and-fx.md`.
CoD4 1.7 is the only CoD4 target. Its sources are the 1.7 binaries
(`objdump`, `tools/re`), live captures, the research docs and the A/B gates.

## tools/re

Each script's header has its command, its variables and the research section
it serves: `head -40`. A `*_gdb.py` or `gdb_*.py` script runs through the
`GDB_PY` of a server's or the Windows client's runner ([retail.md](retail.md)).

| Question | Script |
|---|---|
| One function of a PIC ELF with its calls and cvars resolved. Run it first: a plain `objdump` of `game.mp.i386.so` hides them behind relocations | `annotate_func.py` |
| Who uses an address in a PE | `xref.py` |
| Netfield tables, and what differs between two | `netfields.py`, `netfield_diff.py`, `dump_field_table.py`, `cod4_netfields.py` |
| Event names by id | `evtab.py` (CoD1), `cod4_events.py` |
| Script builtins, fields and spawn classnames | `dump_builtins.py`, `dump_script_fields.py`, `dump_cod2_gsc.py`, `cod4_builtins.py` |
| Cvars and dvars | `dump_cvars.py`, `cod2_dvars.py`, `cod4_dvars.py` |
| Items and weapon file fields | `dump_itemlist.py`, `dump_cod2_weapon_fields.py`, `cod4_weapon_fields.py` |
| Other CoD4 tables: Huffman tree, menu commands, vision file, default stats, create-a-class items | `cod4_huffman.py`, `cod4_menu_commands.py`, `cod4_vision_fields.py`, `cod4_default_stats.py`, `cod4_cac_items.py` |
| CoD2's map format and shaders | `d3dbsp_census.py`, `cod2_macarb.py` |
| A D3D9 pixel shader | `d3d9dis.py` |
| What a leaf function returns, to the bit: an x87 interpreter and the scripts that run retail code in it | `x87emu.py`; `cod1_*_vectors.py`, `cod4_*_vectors.py`, `cod4_kernel_server_random.py`, `cod4_gun*_client.py` |
| What a CoD1 or UO server does live: anim trees, bullets, blasts, missiles, muzzles, corpses, triggers, teams, vehicles, a restart's order, a crash | `gdb_*.py` |
| What `cod2_lnxded` does live: traces, skeletons, anim trees; each `rand()` | `cod2_*_gdb.py`, `cod2_gdb_all.py`, `cod2_trace_trim.py`; `cod2_rand_trace.c` (`RAND_TRACE=1`) |
| What `cod4_lnxded` does live: script traces, a body's stance and tag reads | `cod4_trace_gdb.py`, `cod4_body_stance_gdb.py`, `cod4_tagread_gdb.py` |
| What `iw3mp.exe` does live: ragdolls, dynents and FX models, its own trace | `cod4_ragdoll_gdb.py`, `cod4_phys_gdb.py`, `cod4_ragdoll_summary.py`, `cod4_phys_summary.py`, `cod4_trace_client_gdb.py` |
| Names for the stripped `cod2_lnxded`, off the Mac build | `ExportFuncGraph.java`, `symmap.py`, `merge_zk.py`, `check_zk.py`, `ApplySyms.java` |
| Decompiled C | `ExportDecomp.java` (a whole program), `DecompAt.java <hex addr>...` |

The `dump_*` scripts read 1.1d, 1.5b and UO alike through `gameso.py`, which
resolves the relocations: a pointer stored in `.data` reads as 0 in the file.
Run a Ghidra script with `-scriptPath` on a real directory: Ghidra refuses one
found through a symlink.

## Disassembly traps

- `cod4_lnxded` and the older `cod4_lnxded-bin` share their code addresses
  over much of the server but not their data: at `SV_UserMove` and
  `SV_ClientThink` the strings sit 0xe0 lower in `-bin` and `svs.time`
  reads 0x90b4004 there, 0x90b4204 in `cod4_lnxded`. Check the md5 above
  before citing an address; the docs cite `cod4_lnxded`
  (cod4-netfields.md 14.3.3).

- Ghidra prints a `fistp` under a `| 0xc00` control word as `ROUND`, and that
  store truncates toward zero. Read the `fldcw` before porting one: the bob
  cycle and every `delta_angles` push are such stores.
- A float times a float constant feeding a `fistp` stays unrounded on the x87
  stack, so an `f32` product in Rust can land a step off. Widen it to `f64`.
- One operation on two floats, then a store: write it in `f32`. Go wide only
  for two or more operations between stores.
- Find CoD1 dispatch code by string: `CG_EntityEvent:%s`,
  `CG_EntityPreEvent:%s` (bullet impacts live in the pre-event),
  `fx/impacts/`. Sound-system entry points are catalogued in
  `docs/research/cod11-sound-system.md`.
- 1.5b and UO are an unoptimized gcc build that stores every float; 1.1d keeps
  them on the stack. A port takes the version's `Arith`
  ([traps.md](traps.md#movement-and-collision)).
