# Loading assets

Every asset is found by type and name through `vcod_common::asset_source`,
one `Asset` impl per type: `load::<T>` for a `Cached` type, `T::find` for the
rest. A reader that only reads takes
`&dyn AssetSource`, not `&Pk3Fs`. Scripts, `default_mp.cfg`, `.stype`
templates and other text read as `RawFile`.

Kinds so far: weapons, localized strings, sound aliases, raw files, images,
CoD1's shader library, CoD2's compiled materials, xmodels, xanims, effects,
impact tables, menu files, maps. CoD4's source is `vcod_cod4::source`
(`Cod4Source`): zones over the iwds.

## Caching and the referenced flag

A load is cached until `Pk3Fs::clear_references` (or an `overlay`) drops the
cache, so within a level only its first load marks the pak it read.

| Kind | Cached | Who owns it |
|---|---|---|
| `Image` (by path, extension included) | no | the client's texture caches. A load decodes them in runs `assets::decode_chunks` bounds to 512 MiB decoded, by the files' headers. `assets::DecodedImages` keeps `&Pk3Fs` for its unflagged prefetch and `mark_read`, and stops keeping images past `DECODED_BUDGET` (2 GiB). The first take moves an image read ahead out of it. The renderer's model image cache holds one upload batch's (a level prewarm's, a view model preload's) and empties at its end and with the map. |
| `ShaderLib::load` | yes, one parse per source; a `.shader` read marks no pak | |
| `vcod_cod2::materials::load_lib` (`Compiled`) | no | the renderer's `MaterialLib` |
| `Model` (v14 or v20, by its `xmodel/` name; `model::load` is `Model::find`) | no | the client's model caches, the server's hit rigs. The renderer's `upload_dynamic_model` and the multicore prop load keep `&Pk3Fs`. |
| `XAnim` (CoD1's or CoD2's, by its `xanim/` name; `xanim::load` is `XAnim::find`) | no | every reader keeps its own clip cache (`xanim::load_cached`, `PlayerAnimSet`, `HitRigs::clip`, the view weapons) |
| `fx::efx::Effect` (by `fx/` path; a CoD2 source parses through `vcod_cod2::efx::Effect`), both games' impact tables | no | `FxSystem`, the impact table static, `Cod2Fx` |
| `ui_menu::MenuFile` (by path, parsed in the source's game's grammar, `#include`s read) | no | the UI and both HUDs |
| CoD1 map `MapWorld` (`mapworld::find`: `maps/mp/` then `maps/`, as `Pk3Fs::resolve_map`) | no | the level |
| CoD2 weapon file `vcod_cod2::weapon::WeaponDef` (`weapons/mp/<name>`, `weapon::load`, `load_all` for a list) | no | a CoD2 session's `play::cod2_weapons::LevelWeapons`: CS 7's files, built once off its text in a `PakCache`, dropped at a gamestate; the prediction, effects, sounds, view, recoil, view weapon, bodies, entities and HUD read it. Add no other table. |
| CoD2 map `vcod_cod2::map::MapFile` (`maps/mp/<name>.d3dbsp`; `LoadedMap::find` builds both halves) | no | the level |

What a client keeps over frames of a pak's files lives in an
`asset_source::PakCache`: `of(fs)` drops all of it once `fs` is another
search path, so it needs no reset at a reopen. The CoD2 HUD's fonts, menu
items, arenas and game types, the CoD2 session's weapon files and gun tags and
the CoD2 view weapons' models, clips and rigs are in one. The renderer's caches
and the sounds
(`AudioSystem::reopen`, which stops the voices and frees the decoded sounds
at once) are dropped by hand: add no other such list.

Exceptions that keep `&Pk3Fs`:

- `ui_menu::game_types`, for `file_list`'s search-path order.
- `SoundBank::measure`, for `read_head`, which marks no pak referenced.
- The client's CoD2 window load (`load_cod2_map`) reads the bytes itself for
  `Com_LoadBsp`'s error and the parse's panic guard.

A CoD4 level load walks its zones through the client's zone cache
(`cod4_fly::ZONES`): `common_mp`, the sound zones, the map's zone and
`mod.ff`, each kept as the `Arc<Assets>` of its walk under its path,
length, modification time and `Keep`. A load takes what the cache holds
and walks the rest; once its zones are in hand the cache keeps those alone,
so between loads it holds one level's zones, about 210 MB of heap on a
stock map. The level's `Cod4Source` shares the same `Arc`s, its search path
the loaded sounds' samples. Beside the cache `cod4_fly::STOCK_HUD` keeps the
HUD assets of the stock zones while their walks hold: about 30 MB between
loads, 2 MB in a level, which shares its menus. The `_load`
zone is walked each time, and the front end's zones when the menu first
comes up and when its mod changes. The cache is off in the client's unit
tests (cod4-client-perf.md 34.7).

Every loader walks a zone file through `vcod_cod4::walk::walk_file`. In a
test build it hands out one walk a process of the five stock zones under
every level and of mp_crash (`vcod_cod4::testing::shared_walk`, keyed as the
cache is); a test only reads them. `client_tools` turns that off
(`SHARE_ZONES`), so its loads stay cold.

A CoD2 `.d3dbsp` is parsed once (`MapFile`) into the `MapWorld` and the
`ClipMap`, built side by side (`LoadedMap`). `ClipMap::build` reads
`ClipLumps`, never the `D3dBsp`. The server's collision and combat share one
`Arc<ClipMap>` per load, as the client's prediction, light grid and snow do
(`MapWorld::clip`).

The read-ahead and referenced-flag rule for CoD2 loads is in
[traps.md](traps.md#assets).
