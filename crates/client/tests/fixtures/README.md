# vcod client test fixtures

`kick-1.1-retail-client.txt` and `uo_fdc_retail.txt` are retail-client
recordings cut from captures; each `#` header names its capture.

| File | Written by | Read by |
|---|---|---|
| `kick-1.1-retail-client.txt` | `tools/capture/retail-client/analyze.py kick-fixture` (docs/dev/retail.md, "Retail client captures") | `src/play/view.rs`, `the_retail_clients_kick_rides_its_cmds` |
| `uo_fdc_retail.txt` | `tools/capture/retail-client/analyze.py fdc-fixture` on a retail-client capture's `client.log` | `src/fx/flame.rs`, `the_report_replays_a_retail_clients_flag_and_fdc_frames` |

The `retail-client-*.txt` files are cut from retail client captures
(`docs/dev/retail.md`, "Retail client captures"); each names its capture
in a `#` header.

| File | Capture | Read by |
|---|---|---|
| `retail-client-intermission.txt` | 2026-11-24 `2-intermission` (1.1) | `src/hud/mod.rs`, `the_intermission_capture_draws_no_hudelems` |
| `retail-client-hint.txt` | 2026-11-24 `3-hint` (1.1), `4-hint-uo` (UO) | `src/hud/player.rs`, `the_hint_capture_draws_wide_only_an_unowned_weapon` |
