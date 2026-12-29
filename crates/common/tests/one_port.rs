//! One function ports a retail address. Each function's doc is read for the first
//! `` `Name` (0xADDR `` it cites, a build or binary allowed before the address; two functions on
//! one address fail unless `SHARED` says why both exist. Tests are not read.

use std::collections::BTreeMap;

use vcod_common::testing::rust_files;

use crate::doc_names::{from_root, root};

/// Address, the functions that cite it, and why they are more than one.
const SHARED: &[(u32, usize, &str)] = &[
    (
        0x2c74a,
        2,
        "update_sprint_flag calls cooking for its grenade gate",
    ),
    (
        0x2e214,
        2,
        "item_index calls weapon_index, then searches the static items",
    ),
    (
        0x2e5bc,
        3,
        "fly length unrounded, cmd_scale stores f32, ladder keeps quotient on x87",
    ),
    (
        0x322c8,
        2,
        "one half ticks the bob and step events, the other picks the anim movetype",
    ),
    (
        0x36b78,
        2,
        "take drops one weapon with no table; take_chain also drops altWeapon modes",
    ),
    (
        0x3de94,
        2,
        "script builtin and a Vec3 wrapper both call the one math::vectoangles",
    ),
    (
        0x405b3,
        2,
        "touch_pass is the 1.1 per cmd path around the call touch_triggers makes",
    ),
    (
        0x41e30,
        2,
        "set_view_angle calls prone_view_angle for the prone clamp",
    ),
    (
        0x459c0,
        2,
        "engine side calls the script's scoreboard or sends zero rows without one",
    ),
    (
        0x486d8,
        3,
        "configstring name lookup, script notify and command parse are separate steps",
    ),
    (
        0x4b184,
        2,
        "spawn_hud_elem fills the new record with hud_defaults",
    ),
    (
        0x4df64,
        2,
        "two SND_Update steps over different state: reverb levels and slave lerp",
    ),
    (
        0x4e504,
        3,
        "register_item calls ItemRegistry register, which walks alt_chain",
    ),
    (
        0x51380,
        2,
        "host half relinks in the area tree, sim half moves the playerstate",
    ),
    (
        0x52a9c,
        3,
        "take_turret_mounts and use_by are two entry paths that both call mount",
    ),
    (
        0x53054,
        2,
        "release_turret calls release, the turret record half",
    ),
    (
        0x55904,
        2,
        "door states and sine mover binary states are different arms on different rows",
    ),
    (
        0x55c9c,
        2,
        "door arm and sine mover arm of Reached_BinaryMover",
    ),
    (
        0x560ec,
        2,
        "door rows with teams and sounds against sine mover rows",
    ),
    (
        0x5f7ad,
        2,
        "fire_grenade spawns the missile and calls set_uo_kind for the UO fields",
    ),
    (
        0x61cec,
        2,
        "one reads the ambienttrack key, the other the northyaw key",
    ),
    (
        0x64ef8,
        2,
        "one reads the sound spawn key, the other registers the trigger row",
    ),
    (
        0x65ee8,
        2,
        "precacheShader only registers a name; shader_index returns its 1 based number",
    ),
    (
        0x66ed8,
        2,
        "model_index_base cites G_ModelIndex only for its 1-based offsets",
    ),
    (
        0x67938,
        2,
        "add_temp_entity takes the entity number, build encodes its wire state",
    ),
    (
        0x68c40,
        2,
        "launch calls rocket_aim for the vectors, then kicks and spawns the rocket",
    ),
    (
        0x7a8f4,
        2,
        "CoD2 pmove playerstate ammo against the server host's client ammo",
    ),
    (
        0x7e91f,
        2,
        "muzzle_point_in calls add_muzzle_bob for the bob step",
    ),
    (
        0x149856,
        2,
        "client command checks and opens the file, cod2 builds its first message",
    ),
    (
        0x14c096,
        2,
        "the client demo_over calls the session demo_over and adds the report line",
    ),
    (
        0x14c288,
        2,
        "play_cod2_demo calls Cod2Session play_demo and does the client side around it",
    ),
    (
        0x14f5e2,
        2,
        "mute_rows reads the snapshot, offer_clients takes those rows on the clock",
    ),
    (
        0x195a06,
        2,
        "cod2_cmds calls the archive lookup and resolves the live client case",
    ),
    (
        0x1a242e,
        2,
        "the HUD method places the rect and calls rotated_pic for the corners",
    ),
    (
        0x1c51b2,
        2,
        "one picks the voice icon, the other shrinks text to fit a column",
    ),
    (
        0x1cd848,
        2,
        "one draws the warning, the other tests whether the link is interrupted",
    ),
    (
        0x1d85cc,
        2,
        "load_rig calls view_anim for each node's clip name",
    ),
    (
        0x1dea06,
        2,
        "brush models are linked into the world, other solids become trace bodies",
    ),
    (
        0x1e3c56,
        2,
        "each resets its own state on respawn: HUD effects and gun motion",
    ),
    (
        0x1e4650,
        2,
        "two arms of the entity event switch: obituary and earthquake",
    ),
    (
        0x40ab60,
        2,
        "the app center_view dispatches by mode and calls the input center_view",
    ),
    (
        0x40ade0,
        2,
        "mouse_frame calls adjust_angles, whose turn math is AngleSpeeds::turn",
    ),
    (
        0x40dc30,
        2,
        "separate CL_KeyEvent branches: key repeats and keys during a demo",
    ),
    (
        0x40fac0,
        2,
        "restart_cgame sends the string pure_command builds",
    ),
    (
        0x40fbe0,
        2,
        "vid_restart calls vid_restart_ui for the UI step",
    ),
    (
        0x419c90,
        2,
        "one reads the bsp off the search path, one builds collision from it",
    ),
    (
        0x42f930,
        2,
        "one draws the interrupted notice, the other tests whether to show it",
    ),
    (
        0x4573f0,
        2,
        "may_cycle_weapon calls weapon_keys_live and adds the cycle gates",
    ),
    (
        0x462870,
        2,
        "force_stance calls set_stance for each forced stance event",
    ),
    (
        0x468960,
        2,
        "client command checks and opens the file, cod4 builds its first message",
    ),
    (
        0x469120,
        2,
        "app half leaves the game and reads the file, session half parses it",
    ),
    (
        0x48d000,
        2,
        "restart_dynents calls DynEnts new and resets the client physics state",
    ),
    (
        0x4ea530,
        2,
        "by_name parses the filter name; set_texture_filter applies a parsed filter",
    ),
    (
        0x4f0780,
        2,
        "two steps: overbrightBits, then identityLight computed from it",
    ),
    (
        0x4fc5c0,
        2,
        "one cuts the skin lookup name, the other loads the skin image",
    ),
    (
        0x5875f0,
        2,
        "viewmodel composes a flat DObj tree, players sample locals off channels",
    ),
    (
        0x5a882c,
        2,
        "box geom against capsule geom, each with its own contact kernels",
    ),
    (
        0x80536ba,
        2,
        "item adds TR_LINEAR_STOP and passes gravity to the missile's Traj::at",
    ),
    (
        0x8056310,
        2,
        "one builds the terrain capsule sweep, the other the trace's end point",
    ),
    (
        0x805987e,
        2,
        "walk_move calls walk_scale, the CmdScale retail inlines in it",
    ),
    (
        0x805bd14,
        2,
        "pmove_single runs fly_move as its spectator step",
    ),
    (
        0x805fcfe,
        2,
        "pmove playerstate against the server builtin, which queues the event only",
    ),
    (
        0x806523e,
        2,
        "view_offsets calls the damage kick step retail inlines",
    ),
    (
        0x80659d0,
        2,
        "weapon_angles calls the damage kick as one of its terms",
    ),
    (
        0x806f530,
        2,
        "list_cvars parses the filter and prints what Cvars::list builds",
    ),
    (
        0x807f320,
        2,
        "one reads the string; the netchan key repeats its byte map over client bytes",
    ),
    (
        0x80827d4,
        2,
        "set_value_for_key calls info_value for the character strip",
    ),
    (0x8084bd0, 2, "the console beat calls Masters force"),
    (
        0x808b680,
        2,
        "send_server_command calls queue_server_command and drops on overflow",
    ),
    (
        0x808bbc4,
        2,
        "server calls the master table half, then sends the status packet",
    ),
    (
        0x808f680,
        3,
        "stamps the ping ring; Client::pace applies link::pace to the client",
    ),
    (
        0x808f844,
        2,
        "send_client_snapshot calls send_unentered for a client not in the world",
    ),
    (
        0x80907cc,
        2,
        "userinfo_changed calls voice::wants for sendVoice",
    ),
    (
        0x80985c8,
        2,
        "engine picks the delta base and flags, the CoD2 half writes the bytes",
    ),
    (
        0x809c2ee,
        2,
        "one parses the packet's frames, the other routes them to listeners",
    ),
    (
        0x809c3c6,
        2,
        "one parses the pregame packet, the other routes each frame",
    ),
    (
        0x80a45fc,
        2,
        "vec3_normalize_to calls the common port and drops the length",
    ),
    (
        0x80a5352,
        2,
        "touch_items calls player_touches for the overlap test",
    ),
    (
        0x80a84b8,
        2,
        "trait method declaration and the x87 fold the CoD2 impl of it calls",
    ),
    (
        0x80b4020,
        2,
        "script point trace passes the owner; missile trace also tests other grenades",
    ),
    (
        0x80cc7ba,
        2,
        "posed_body_tag picks the pose and place, then calls world_tag",
    ),
    (
        0x80e4644,
        2,
        "stance_box rebuilds the box from pm_flags after check_duck's cmd is done",
    ),
    (
        0x80e6eb8,
        3,
        "update_view_angles calls the turret arm and the ladder arm",
    ),
    (
        0x80e8934,
        2,
        "pmove_single calls update_firing_flag for its EF_FIRING part",
    ),
    (
        0x80f52da,
        2,
        "one walks a cmd's event ring, the other names the binocular notifies",
    ),
    (
        0x80f8916,
        2,
        "player_view_origin calls bobbed_eye, then leans and floors it",
    ),
    (
        0x8107216,
        2,
        "gun_keys registers through register_weapon, then reads back the hint indices",
    ),
    (
        0x810bb0a,
        2,
        "turret_end_frame calls turret_think_client for each gunner",
    ),
    (
        0x81150ae,
        2,
        "sweep_edge calls edge_kernel and writes the strike into the trace",
    ),
    (
        0x817d0fe,
        2,
        "world_clear calls Cod4Clip::sees and adds the static models",
    ),
    (
        0x818e910,
        2,
        "turret copy rounds at 80 bit with glibc sinf; axis4 at 53 bit with std sin",
    ),
    (
        0x8190590,
        2,
        "one is the trait declaration, the other 1.7's out of line kept form",
    ),
    (
        0x81915d8,
        4,
        "a z keeping wrapper, the 80 bit 2D and 3D forms, and flight's 53 bit copy",
    ),
    (
        0x8191a72,
        3,
        "pmove takes the 53-bit vectopitch and vectoyaw, the server port is 80-bit",
    ),
    (
        0x81951fe,
        2,
        "rest_angles builds the axis and calls axis_to_angles",
    ),
    (
        0x3001da80,
        2,
        "picked_up_weapon filters the event; picked_up then decides the selection",
    ),
    (
        0x30022f90,
        2,
        "one does CG_Init's cvars and shellshocks, the other rereads the map",
    ),
    (
        0x3002ca60,
        3,
        "each clears a different HUD state on map_restart",
    ),
    (
        0x300382f0,
        2,
        "weapon_slot calls select_allowed, the gate shared with other weapon binds",
    ),
    (
        0x30047d20,
        2,
        "fire_loop calls fire_weapon for the weapon index",
    ),
    (
        0x400085b0,
        2,
        "load_menus calls menu_list to parse the list, then loads each file",
    ),
    (
        0x40011da0,
        2,
        "mouse click arm and key arm of Item_ListBox_HandleKey",
    ),
    (
        0x40013040,
        2,
        "separate steps of Item_HandleKey: which keys an item takes, ending a capture",
    ),
    (
        0x40016b20,
        2,
        "menu_mouse_move calls menu_mouse_move_at with the cursor",
    ),
];

/// Address and count of the ports that are still to become one.
const UNMERGED: &[(u32, usize)] = &[
    (0x3dccc, 2),
    (0x1de5b8, 2),
    (0x561690, 2),
    (0x562980, 3),
    (0x80659cc, 2),
    (0x8065a38, 2),
    (0x80a3774, 2),
    (0x80a4424, 2),
    (0x80a9558, 2),
    (0x80df5d4, 3),
    (0x8190540, 3),
];

/// The address of the first `` `Name` (0xADDR `` in `doc`.
fn cited(doc: &str) -> Option<u32> {
    let parts: Vec<&str> = doc.split('`').collect();
    // Odd parts are inside backticks.
    (1..parts.len().saturating_sub(1)).step_by(2).find_map(|i| {
        let name = parts[i];
        let is_name = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_:".contains(c));
        if !is_name {
            return None;
        }
        address(parts[i + 1..].join("`").trim_start().strip_prefix('(')?)
    })
}

/// `0xADDR`, behind at most three words that name the build or binary.
fn address(mut s: &str) -> Option<u32> {
    for _ in 0..4 {
        if let Some(hex) = s.strip_prefix("0x") {
            let len = hex
                .find(|c: char| !c.is_ascii_hexdigit())
                .unwrap_or(hex.len());
            return (5..=8)
                .contains(&len)
                .then(|| u32::from_str_radix(&hex[..len], 16).unwrap());
        }
        let (word, rest) = s.split_once(' ')?;
        if word.contains(['(', ')', ',', ';']) {
            return None;
        }
        s = rest;
    }
    None
}

fn is_fn(line: &str) -> bool {
    let mut s = line.trim_start();
    if let Some(rest) = s.strip_prefix("pub") {
        s = rest.trim_start();
        if s.starts_with('(') {
            s = s.split_once(')').map_or("", |(_, r)| r).trim_start();
        }
    }
    for word in ["const ", "unsafe ", "async ", "extern \"C\" "] {
        s = s.strip_prefix(word).unwrap_or(s);
    }
    s.starts_with("fn ")
}

/// The line and address of each function of `source` whose doc cites one.
fn ports(source: &str) -> Vec<(usize, u32)> {
    let mut out = Vec::new();
    let (mut doc, mut test, mut open) = (String::new(), false, 0);
    for (at, line) in source.lines().enumerate() {
        let s = line.trim();
        if let Some(text) = s.strip_prefix("///") {
            doc.push_str(text.trim());
            doc.push(' ');
        } else if open > 0 || s.starts_with("#[") {
            test |= s.starts_with("#[test]");
            open += s.matches('[').count() as i32 - s.matches(']').count() as i32;
        } else if !s.is_empty() && !s.starts_with("//") {
            if is_fn(line) && !test {
                out.extend(cited(&doc).map(|a| (at + 1, a)));
            }
            doc.clear();
            test = false;
        }
    }
    out
}

#[test]
fn one_function_ports_a_retail_address() {
    let mut by_address: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    let mut files = rust_files(&root().join("crates"));
    files.sort();
    for path in files {
        let rel = from_root(&path);
        if rel.split('/').nth(2) == Some("tests") {
            continue;
        }
        for (line, address) in ports(&std::fs::read_to_string(&path).unwrap()) {
            let place = format!("{rel}:{line}");
            by_address.entry(address).or_default().push(place);
        }
    }
    assert!(by_address.len() > 800, "found only {}", by_address.len());

    let shared = SHARED.iter().map(|&(address, count, _)| (address, count));
    let listed: BTreeMap<u32, usize> = shared.chain(UNMERGED.iter().copied()).collect();
    assert_eq!(
        listed.len(),
        SHARED.len() + UNMERGED.len(),
        "an address is listed twice"
    );

    let mut wrong = Vec::new();
    for (address, places) in &by_address {
        let count = listed.get(address).copied().unwrap_or(1);
        if places.len() != count {
            wrong.push(format!(
                "{address:#x} is cited by {} functions, not {count}: {places:?}",
                places.len()
            ));
        }
    }
    for address in listed.keys() {
        if !by_address.contains_key(address) {
            wrong.push(format!("{address:#x} is listed and nothing cites it"));
        }
    }
    assert!(
        wrong.is_empty(),
        "call the function that is there, or say in SHARED why there are two:\n{}",
        wrong.join("\n")
    );
}
