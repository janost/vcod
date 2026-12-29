//! The script object table: one flat table of gentities and HUD elements,
//! numbered as the wire numbers them. Layout and numbering facts are in
//! docs/research/cod11-gsc-object-model.md.

/// `MAX_GENTITIES` on CoD 1.1; the object table's gentity range is
/// `0..MAX_GENTITIES` and HUD elements start above it.
pub const MAX_GENTITIES: u32 = vcod_common::net::protocol::MAX_GENTITIES as u32;

/// `G_SpawnEntitiesFromString` runs `SP_worldspawn` on the first block directly, so the allocator
/// never hands this number out.
pub use vcod_common::net::protocol::ENTITYNUM_WORLD;

/// `G_InitGame` sets `level.num_entities` to 72, so the first entity the map
/// load creates is number 72 whatever `sv_maxclients` is. `MAX_CLIENTS` is 64
/// and slots 64..71 are the body queue (`crate::game::bodies`).
pub const FIRST_MAP_ENTITY: u32 = 72;

/// `EntId(FIRST_HUD_ELEM..)` is a HUD element, which has its own field table,
/// so `getEntityNumber` on one is an error rather than a number.
pub const FIRST_HUD_ELEM: u32 = MAX_GENTITIES;

/// `g_hudelems`: 1024 records of 124 bytes (`GScr_NewHudElem` 0x4b184, `HudElem_Alloc` 0x4c470,
/// `Scr_GetHudElemField` 0x4c003).
pub const MAX_HUDELEMS: u32 = 1024;

use crate::game::fields::{
    CLIENT_FIELDS, COD2_HUD_FIELDS, COD4_HUD_FIELDS, FieldType, HUD_FIELDS, HUD_WHITE, Route,
    client_index, engine_slot_count, hud_slot_count_any, route_hud, route_hud_cod2, route_hud_cod4,
};
use crate::server::MAX_CLIENTS;
use vcod_common::game::Game;
use vcod_common::pmove::cmd::EventRing;
use vcod_gsc::{Atom, Cx, EntId, ErrorKind, StructId, Value};

/// One script-visible object. `engine` is indexed by the slot `fields::route_entity` returns, so
/// two aliased names hit one cell. Liveness is the `Option` in `ObjectTable::ents`.
pub struct GEntity {
    pub engine: Vec<Value>,
    /// The `gclient_t` fields by `CLIENT_FIELDS` position, a store of its own so the two tables'
    /// index spaces cannot alias. `Some` only on an entity `spawn_client` made.
    pub client: Option<Vec<Value>>,
    /// Script-defined fields, including every radiant key. There is exactly
    /// one key-value store per object and it is the VM's.
    pub script: StructId,
    pub solid: bool,
    /// `r.clientMask`: a set bit `n` keeps the entity out of client `n`'s snapshots. `hide` sets
    /// them all, `showToPlayer` clears one.
    pub hidden_from: u64,
    /// CoD1's `disableGrenadeBounce` (`flags` 0x10000).
    pub grenades_pass: bool,
    /// `(model, tag)` pairs from `attach`, in call order; `getAttachSize`
    /// and friends index into this.
    pub attachments: Vec<(Atom, Atom)>,
    /// 1.5's `attach(.., ignoreCollision)`, one bit per attachment
    /// (`gentity+0x17a`, 1.5 game.mp `G_EntAttach` 0x6b9b9).
    pub attach_ignore_collision: u32,
    /// The half of a `g_hudelems` record no script field reaches: what the
    /// hudelem methods write, and who the element is drawn for. `Some` only
    /// for a record `spawn_hud_elem` made, the same test `client` is.
    pub hud: Option<HudState>,
    /// What runs when `nextthink` comes due, or `None` for no think armed.
    pub think: Option<ThinkFn>,
    /// On `GameHost::level_time_ms`'s clock. 0 means "no think", not "due immediately" (object
    /// model doc 14).
    pub nextthink: i32,
    /// `es.events` of an entity that is not a client (sound doc 9). State, not a per-frame queue:
    /// every snapshot carries it and the client fires each slot once, off the sequence.
    pub events: EventRing,
    /// `es.loopSound` (sound doc 9), an index counted from `CS_SOUNDS`, not a configstring number.
    /// A client entity's state is built from its playerstate and does not carry this.
    pub loop_sound: i32,
    /// `es.constantLight` (offset 128, 32 bits), what `InitMover` and
    /// `InitMoverRotate` pack off a `light` or `color` key
    /// (docs/research/cod11-movers.md 26.7); 0 for everything else.
    pub constant_light: i32,
    /// `r.svFlags & SVF_BROADCAST`, which `playSound` sets (0x5d957; sound doc 9): from then on
    /// every snapshot carries the entity unculled, until the slot is freed or a restart's
    /// `ClientConnect`.
    pub broadcast: bool,
    /// CoD2's `s.apos.trBase` where a link's snap moved the `angles` field off it: the wire carries
    /// the unsnapped write (cod2-protocol.md 15.6). Cleared by an `angles` write.
    pub apos_base: Option<[f32; 3]>,
    /// 1.5's and UO's `r.broadcastTime` (sound doc 9): the entity goes out unculled while it is
    /// negative or the network clock has not passed it; 0 is unset. `playSound` and `stopLoopSound`
    /// write the level time plus 300, `playLoopSound` -1.
    pub broadcast_time: i32,
    /// The `bg_itemlist` half of an item entity (`crate::game::item`);
    /// `None` for everything else.
    pub item: Option<crate::game::item::ItemState>,
    /// `s.index` of an entity whose BSP `model` key is a `*N` submodel; `.model` then reads ""
    /// (movers doc 11).
    pub brush_model: Option<u32>,
    /// `s.dmgFlags` (`ent+0xdc`, CoD4 +0xd8): the cursor hint `setCursorHint` gave it, a
    /// [`crate::game::trigger::HINT_ACTIVATE`] on a use trigger from its spawn, 0 for none.
    pub cursor_hint: i32,
    /// What a link of this entity hands the area tree; `None` for one whose `r.contents` is 0,
    /// which a link takes out. A client's link is `GameHost::link_client`.
    pub link: Option<LinkShape>,
    /// `delete()`'s `trap_UnlinkEntity` (game.mp 0x5da81): off every
    /// snapshot from the call, though the slot is freed 100 ms later.
    pub unlinked: bool,
    /// `s.groundEntityNum` of an entity nothing else drives it on (a script
    /// model, a turret, a brush model): `G_Spawn`'s zeroed 0 until
    /// `G_FreeEntity` frees entity 0 (`GameHost::free_ground_refs`).
    pub ground: i32,
    /// `G_FindTeams`' links (`crate::game::teams`).
    pub team: crate::game::teams::TeamLinks,
}

/// The engine fields of a new hudelem of `game` (`GScr_NewHudElem` 0x4b184): all zero, an enum its
/// first name, but for these (object model doc, "What an unwritten field reads").
pub fn hud_defaults(game: Game) -> Vec<Value> {
    let (table, route): (_, fn(&str) -> Route) = match game {
        Game::Cod1 => (HUD_FIELDS, route_hud),
        Game::Cod2 => (COD2_HUD_FIELDS, route_hud_cod2),
        Game::Cod4 => (COD4_HUD_FIELDS, route_hud_cod4),
    };
    let mut engine = vec![Value::Undefined; hud_slot_count_any()];
    for f in table {
        if let Route::Engine { slot, .. } = route(f.name) {
            engine[slot] = match (f.name, f.ty) {
                ("fontscale", _) if game != Game::Cod4 => Value::Float(1.0),
                ("color" | "alpha", _) => Value::Int(HUD_WHITE),
                ("archived", _) => Value::Int(1),
                (_, FieldType::Float) => Value::Float(0.0),
                _ => Value::Int(0),
            };
        }
    }
    engine
}

impl GEntity {
    /// A fresh entity holding `engine`'s fields and script struct `script`,
    /// solid, nothing else set; each spawn path sets what differs.
    pub fn new(engine: Vec<Value>, script: StructId) -> GEntity {
        GEntity {
            engine,
            client: None,
            script,
            solid: true,
            hidden_from: 0,
            grenades_pass: false,
            attachments: Vec::new(),
            attach_ignore_collision: 0,
            hud: None,
            think: None,
            nextthink: 0,
            events: EventRing::default(),
            loop_sound: 0,
            constant_light: 0,
            broadcast: false,
            broadcast_time: 0,
            apos_base: None,
            item: None,
            brush_model: None,
            cursor_hint: 0,
            link: None,
            unlinked: false,
            ground: 0,
            team: Default::default(),
        }
    }

    /// Hidden from every client: retail's own flag for it (`SVF_NOCLIENT`, CoD4 `eFlags` 0x20)
    /// goes on with `hide` and off with the first `showToPlayer`.
    pub fn hidden(&self) -> bool {
        self.hidden_from == u64::MAX
    }
}

/// The `gentity` fields `SV_LinkEntity` reads off an entity with no client
/// (`crate::area`, combat doc 14.7).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinkShape {
    pub kind: LinkKind,
    /// `r.contents`.
    pub contents: i32,
    /// `r.mins`/`r.maxs`, about the origin.
    pub mins: [f32; 3],
    pub maxs: [f32; 3],
}

/// Which spawn function built the entity, which is what decides the box it
/// links with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkKind {
    /// A box with no model behind it: an item's, or a trigger's without a submodel.
    Item,
    Turret,
    /// A trigger's submodel (`r.bmodel`).
    Brush,
    /// A `script_brushmodel`'s, whose contents `solid`/`notSolid` write.
    ScriptBrush,
    /// Filed under its model's bounds once it has a model.
    ScriptModel,
    /// A UO vehicle paired with a collmap: `SetBrushModel` sets `r.bmodel`,
    /// so it links as a brush model (a cube once turned), with no clip of
    /// its own here (coduo-vehicles.md 10.3).
    Vehicle,
}

/// `hudelem_t`'s owner field (`+0x70`) for an element every client is drawn:
/// `ENTITYNUM_NONE`, which `GScr_NewHudElem` writes at 0x4b249.
pub const HUD_OWNER_ALL: u32 = 0x3ff;

/// The `hudelem_t` members no script field covers (cod11-hud-protocol.md 5): what the hudelem
/// methods write, plus the two filters the wire build reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HudState {
    /// `+0x0`, the tagged union's tag: 1 text, 2 value, 3 shader, 4..7 the
    /// four timers, 8/9 the two clocks. 0 is a free record, which is why a
    /// fresh element is 1 and not 0 (`GScr_NewHudElem` 0x4b1b0).
    pub elem_type: i32,
    /// `+0x30`, `+0x34`, `+0x38`: `setShader`'s size and material index.
    pub width: i32,
    pub height: i32,
    pub shader: i32,
    /// `+0x5c`, the timers' absolute end time on the level clock.
    pub time: i32,
    /// `+0x60`, a clock's full face in ms (`setClock`'s second argument).
    pub duration: i32,
    /// UO's `+0x70`, `+0x74`: the shader's right and bottom texture
    /// coordinates, `setShader`'s fourth and fifth arguments (1.0 without).
    pub scoord: f32,
    pub tcoord: f32,
    /// `+0x64`, `setValue`'s number.
    pub value: f32,
    /// `+0x68`, `setText`'s localized-string index.
    pub text: i32,
    /// `+0x70`: the client this is drawn for, or [`HUD_OWNER_ALL`].
    pub owner: u32,
    /// `+0x74`: the `clientState.team` this is drawn for, 0 for every team.
    pub team: i32,
    /// `+0x20`, `fadeOverTime`'s snapshot of the `color` slot it interrupts
    /// (docs/research/cod11-gsc-object-model.md 23.4).
    pub from_color: i32,
    pub fade_start: i32,
    pub fade_ms: i32,
    /// `+0x44`, `+0x48`: `scaleOverTime`'s clock.
    pub scale_start: i32,
    pub scale_ms: i32,
    /// `+0x3c`, `+0x40`: `scaleOverTime`'s snapshot of `width`/`height`
    /// before it writes the new size.
    pub from_width: i32,
    pub from_height: i32,
    /// `+0x54`, `+0x58`: `moveOverTime`'s clock.
    pub move_start: i32,
    pub move_ms: i32,
    /// `+0x4c`, `+0x50`: `moveOverTime`'s snapshot of the `x`/`y` slots it
    /// interrupts.
    pub from_x: i32,
    pub from_y: i32,
    /// CoD4's `setPulseFX`: `fxBirthTime`, `fxLetterTime`,
    /// `fxDecayStartTime`, `fxDecayDuration`, and its `soundID`.
    pub pulse: [i32; 4],
    pub sound_id: i32,
    /// CoD4's `targetEntNum` (`setTargetEnt`), [`HUD_OWNER_ALL`]'s
    /// `ENTITYNUM_NONE` for none, and `offscreenMaterialIdx`
    /// (`setWaypoint`'s second argument).
    pub target_ent: u32,
    pub offscreen_material: i32,
}

impl HudState {
    /// Whether client `slot` of `clientState.team` `team` may see the element.
    pub fn shown_to(&self, slot: usize, team: i32) -> bool {
        (self.team == 0 || self.team == team)
            && (self.owner == HUD_OWNER_ALL || self.owner == slot as u32)
    }
}

impl Default for HudState {
    /// `GScr_NewHudElem`'s non-zero defaults for the fields it covers
    /// (0x4b184): a text element owned by nobody in particular.
    fn default() -> Self {
        HudState {
            elem_type: 1,
            width: 0,
            height: 0,
            shader: 0,
            time: 0,
            duration: 0,
            scoord: 0.0,
            tcoord: 0.0,
            value: 0.0,
            text: 0,
            owner: HUD_OWNER_ALL,
            team: 0,
            from_color: 0,
            fade_start: 0,
            fade_ms: 0,
            scale_start: 0,
            scale_ms: 0,
            from_width: 0,
            from_height: 0,
            move_start: 0,
            move_ms: 0,
            from_x: 0,
            from_y: 0,
            pulse: [0; 4],
            sound_id: 0,
            target_ent: HUD_OWNER_ALL,
            offscreen_material: 0,
        }
    }
}

impl HudState {
    /// The block every value-setting method clears before it writes its own. It holds the scale
    /// tween's four fields too, so a new value cancels a running `scaleOverTime`; the fade and the
    /// move survive (object model doc 23.4).
    pub fn clear_payload(&mut self) {
        self.width = 0;
        self.height = 0;
        self.shader = 0;
        self.time = 0;
        self.duration = 0;
        self.value = 0.0;
        self.text = 0;
        self.from_width = 0;
        self.from_height = 0;
        self.scale_start = 0;
        self.scale_ms = 0;
    }
}

/// What an entity's `think` runs when `nextthink` comes due. Script-side timing goes through
/// `thread`/`wait`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ThinkFn {
    Free,
    /// `DroppedItemClearOwner` (0x4efb4): the dropper may take its own drop
    /// again (docs/research/cod11-items.md, section 8).
    ClearOwner,
    /// `RespawnItem` (0x4ec7c): a taken item comes back. Run by
    /// `crate::game::item::run_items` inside the item's own `G_RunItem`, not
    /// by [`ObjectTable::run_thinks`] (docs/research/cod11-items.md 14).
    RespawnItem,
    /// CoD1's `FinishSpawningItem` (1.1d 0x4e284), a map item's think 200
    /// ms after the load spawned it: run, as `RespawnItem` is, inside the
    /// item's `G_RunItem` (`crate::game::spawn::finish_spawning_item`).
    FinishSpawningItem,
    /// `Concussive_think` (0x54808): re-arms 100 ms on until `level.time`
    /// passes the stored end, then swaps itself for `G_FreeEntity` 100 ms
    /// on (combat doc 13.2). It does nothing else.
    Concussive(i32),
    /// `multi_wait` (1.1d 0x65870): clears `nextthink`, nothing else. A
    /// `trigger_damage` takes no damage while it is armed
    /// (`crate::game::damage_trigger`).
    MultiWait,
    /// `hurt_think` (1.1d 0x65b5c): re-arms 100 ms on and frees the hurt on
    /// the spot once the level time passes the float `hurt_use` stored.
    HurtLife(f32),
    /// `misc_spawner_think` (1.1d 0x533fc): `Drop_Item` of the spawner's
    /// `spawnitem`, which needs the script context, so the entity pass runs
    /// it (`crate::game::item::misc_spawner_think`).
    MiscSpawner,
}

impl ThinkFn {
    /// Run inside the item's `G_RunItem` (`crate::game::item::run_item`),
    /// not by the think pass.
    pub fn item_pass(self) -> bool {
        matches!(self, ThinkFn::RespawnItem | ThinkFn::FinishSpawningItem)
    }
}

/// `misc_spawner_use`'s `nextthink`, `level.time + 100` (1.1d 0x53468).
pub const MISC_SPAWNER_THINK_MS: i32 = 100;

/// `hurt_use`'s first `nextthink`, `level.time + 50` (0x65bdd).
pub const HURT_LIFE_FIRST_THINK_MS: i32 = 50;

/// `Concussive_think`'s re-arm and the first think `G_ExplodeMissile` arms
/// (0x54833, 0x53fa8).
pub const CONCUSSIVE_THINK_MS: i32 = 100;

pub struct ObjectTable {
    ents: Vec<Option<GEntity>>,
    /// The HUD elements, `EntId(FIRST_HUD_ELEM..)`: a vector of their own so `iter_inuse`, and
    /// through it `getEntArray`, cannot see one.
    huds: Vec<Option<GEntity>>,
    /// `g_entities[ENTITYNUM_WORLD]`, once something has handed it to
    /// script. Kept out of `ents` so no walk bounded by
    /// `level.num_entities`, `getEntArray`'s or the snapshot's, reaches it.
    world: Option<GEntity>,
    /// Each slot's generation, the `.1` of every handle to it, bumped at the free so no handle
    /// outlives its object (language doc 9). It survives the slot's `None`.
    ent_gens: Vec<u32>,
    hud_gens: Vec<u32>,
    num_entities: u32,
    /// `level.firstFreeEnt`/`level.lastFreeEnt` (level+0x10, level+0x14): a
    /// FIFO of freed slots that `G_Spawn` drains before it bumps the counter.
    /// Each slot carries the clock it was freed on.
    free_list: std::collections::VecDeque<(u32, i32)>,
    /// Numbers [`Self::queue_number`] put on the free list ahead of the
    /// entity's own free, which then leaves the list alone.
    queued: std::collections::HashSet<u32>,
    /// The entities, clients and HUD elements freed since the frame's last thread pass, with the
    /// script objects they left ([`Self::take_removed`]); `None` where those go with the free.
    removed: Option<Vec<(EntId, StructId)>>,
    /// How long a freed slot waits before `G_Spawn` hands it out again:
    /// `None` on CoD1, 500 ms on CoD2 (`G_Spawn` 0x811e9d6 asks 0x811e988,
    /// cod2-protocol.md 15.1).
    reuse_after_ms: Option<i32>,
    /// `level.time` as the allocator sees it, for `reuse_after_ms`.
    clock_ms: i32,
    /// Bumped by every spawn, free and [`Self::get_mut`] of a slot `iter_inuse` walks: a cache over
    /// those slots' `engine` fields is current while this reads what it was built on
    /// (`GameHost::placed_script_models`, `GameHost::ent_arrays`).
    edits: u64,
    /// Per engine slot, the writes to that slot alone ([`Self::get_mut_slot`]).
    slot_edits: Vec<u64>,
}

impl Default for ObjectTable {
    fn default() -> Self {
        Self::new()
    }
}

impl ObjectTable {
    pub fn new() -> Self {
        ObjectTable {
            ents: (0..MAX_GENTITIES).map(|_| None).collect(),
            huds: (0..MAX_HUDELEMS).map(|_| None).collect(),
            world: None,
            ent_gens: vec![0; MAX_GENTITIES as usize],
            hud_gens: vec![0; MAX_HUDELEMS as usize],
            num_entities: FIRST_MAP_ENTITY,
            free_list: std::collections::VecDeque::new(),
            queued: std::collections::HashSet::new(),
            removed: None,
            reuse_after_ms: None,
            clock_ms: 0,
            edits: 0,
            slot_edits: Vec::new(),
        }
    }

    /// Unchanged means that no slot was spawned, freed or handed out by [`Self::get_mut`] since the
    /// last read.
    pub fn edits(&self) -> u64 {
        self.edits
    }

    /// CoD2's `G_Spawn`: a freed slot is handed out again only `ms` after
    /// its free, or once the counter is at the table's end.
    pub fn set_reuse_after(&mut self, ms: i32) {
        self.reuse_after_ms = Some(ms);
    }

    /// CoD4 1.7's `Scr_FreeEntityNum` (0x8156fbe): from here on a free leaves the script
    /// object behind until [`Self::take_removed`].
    pub fn keep_removed_objects(&mut self) {
        self.removed = Some(Vec::new());
    }

    /// The object `id` left at its free.
    pub fn removed_object(&self, id: EntId) -> Option<StructId> {
        let mut left = self.removed.as_ref()?.iter();
        left.find(|r| r.0 == id).map(|r| r.1)
    }

    /// The freed entities but those `keep` names, whose objects are gone from here on.
    pub fn take_removed(&mut self, keep: impl Fn(EntId) -> bool) -> Vec<EntId> {
        let Some(removed) = &mut self.removed else {
            return Vec::new();
        };
        let gone = removed.extract_if(.., |r| !keep(r.0));
        gone.map(|r| r.0).collect()
    }

    fn leave_object(&mut self, id: EntId, e: Option<GEntity>) {
        if let (Some(removed), Some(e)) = (&mut self.removed, e) {
            removed.push((id, e.script));
        }
    }

    /// `level.time`, for [`Self::set_reuse_after`]'s rule.
    pub fn set_clock(&mut self, ms: i32) {
        self.clock_ms = ms;
    }

    pub fn num_entities(&self) -> u32 {
        self.num_entities
    }

    /// `G_Spawn` (0x667e0): the head of the free list, else `level.num_entities`, incremented.
    /// Retail calls `G_Error` when the counter reaches `ENTITYNUM_WORLD`; this raises.
    pub fn spawn(&mut self, cx: &mut Cx) -> Result<EntId, ErrorKind> {
        let n = self.take_number()?;
        Ok(self.place(cx, n))
    }

    /// [`Self::spawn`] and [`Self::free`] at once, for a map entity whose spawn function only frees
    /// it: no script runs between the two, so only the number's move shows.
    pub fn spawn_freed(&mut self) -> Result<(), ErrorKind> {
        let n = self.take_number()?;
        self.release(n);
        Ok(())
    }

    fn take_number(&mut self) -> Result<u32, ErrorKind> {
        // 0x811e988: `level.time - freetime > 499`, or the counter at `ENTITYNUM_WORLD`.
        let reusable = |&(_, at): &(u32, i32)| match self.reuse_after_ms {
            None => true,
            Some(ms) => {
                self.clock_ms.wrapping_sub(at) >= ms || self.num_entities >= ENTITYNUM_WORLD
            }
        };
        // A queued number whose entity has not gone yet is not free: only a full table gets that
        // far, and takes the next one.
        let next = (self.free_list.iter())
            .take_while(|h| reusable(h))
            .position(|h| self.ents[h.0 as usize].is_none());
        match next.and_then(|i| self.free_list.remove(i)) {
            Some((n, _)) => Ok(n),
            None => {
                if self.num_entities >= ENTITYNUM_WORLD {
                    return Err(ErrorKind::BadType("entity table full"));
                }
                self.num_entities += 1;
                Ok(self.num_entities - 1)
            }
        }
    }

    /// A fresh entity at `n`, with `G_Spawn`'s zero `origin` and `angles`.
    fn place(&mut self, cx: &mut Cx, n: u32) -> EntId {
        self.edits += 1;
        let id = EntId(n, self.ent_gens[n as usize]);
        let script = cx.new_struct();
        let mut engine = vec![Value::Undefined; engine_slot_count()];
        // `r.currentOrigin` and `r.currentAngles` are vectors on every entity: without a key both
        // read `(0, 0, 0)` (movers doc 11).
        for name in ["origin", "angles"] {
            if let crate::game::fields::Route::Engine { slot, .. } =
                crate::game::fields::route_entity(name)
            {
                engine[slot] = Value::Vector([0.0; 3]);
            }
        }
        self.ents[id.0 as usize] = Some(GEntity::new(engine, script));
        id
    }

    /// `G_SpawnPlayerClone` (0x67888; combat doc 5.2): body-queue entity `n` (64..71), its previous
    /// occupant freed first, classname `noclass`. The queue picks the number, so no free list is
    /// touched.
    pub fn spawn_body(&mut self, cx: &mut Cx, n: u32) -> EntId {
        let i = n as usize;
        if self.ents[i].take().is_some() {
            self.ent_gens[i] = self.ent_gens[i].wrapping_add(1);
        }
        let id = self.place(cx, n);
        if let (Some(e), Route::Engine { slot, .. }) = (
            self.ents[i].as_mut(),
            crate::game::fields::route_entity("classname"),
        ) {
            e.engine[slot] = Value::String(cx.intern_exact("noclass"));
        }
        id
    }

    /// The world as a script value, the attacker `radiusDamage` passes (combat doc 14.2). Made on
    /// first use, its classname `worldspawn` (cod4-gsc.md 3.5).
    pub fn world(&mut self, cx: &mut Cx) -> EntId {
        if self.world.is_none() {
            let mut engine = vec![Value::Undefined; engine_slot_count()];
            if let Route::Engine { slot, .. } = crate::game::fields::route_entity("classname") {
                engine[slot] = Value::String(cx.intern_exact("worldspawn"));
            }
            self.world = Some(GEntity::new(engine, cx.new_struct()));
        }
        EntId(ENTITYNUM_WORLD, 0)
    }

    /// A client's entity, its number the slot; the allocator starts at 72 whatever `sv_maxclients`
    /// is (object model doc 2). A second call on a held slot replaces it. `pers` is what the last
    /// level kept (map-cycle doc 1).
    pub fn spawn_client(
        &mut self,
        cx: &mut Cx,
        slot: usize,
        pers: Option<&vcod_gsc::ArrayCarry>,
    ) -> Result<EntId, ErrorKind> {
        if slot >= MAX_CLIENTS {
            return Err(ErrorKind::BadType("client slot out of range"));
        }
        self.edits += 1;
        // 1.1's reconnect keeps the player's script object with its threads and fields
        // (cod11-server-handshake.md, "A reconnect into a held slot").
        let script = match self.ents[slot].as_ref() {
            Some(e) if e.client.is_some() => e.script,
            _ => cx.new_struct(),
        };
        // `ClientConnect` zeroed the numbers, so stock `self.deaths++` runs before any write;
        // `sessionstate` reads "spectator" (object model doc, "Client fields").
        let mut client: Vec<Value> = CLIENT_FIELDS
            .iter()
            .map(|f| match (f.name, f.ty) {
                ("sessionstate", _) => Value::String(cx.intern_exact("spectator")),
                // `ClientConnect` writes `sessionTeam` 3 (0x42516), which
                // the getter (0x418fc) reads as "spectator".
                ("sessionteam", _) => Value::String(cx.intern_exact("spectator")),
                // `ClientConnect` writes -1 after the zeroing (0x42534).
                ("spectatorclient", _) => Value::Int(-1),
                (_, crate::game::fields::FieldType::Int) => Value::Int(0),
                (_, crate::game::fields::FieldType::Float) => Value::Float(0.0),
                _ => Value::Undefined,
            })
            .collect();
        // Defined from the connect on (`ClientConnect` 0x4250f; object model doc, "Client fields"),
        // refilled from the carry.
        let pers_id = cx.new_array();
        if let Some(carry) = pers {
            cx.install_array(pers_id, carry);
        }
        client[client_index("pers")] = Value::Array(pers_id);
        let mut engine = vec![Value::Undefined; engine_slot_count()];
        // "noclass" (0x6783c) until `ClientSpawn`, so `getentarray("player", ..)` skips a client
        // still connecting (cod11-gametypes-re-bel.md 8.3).
        if let crate::game::fields::Route::Engine { slot: cs, .. } =
            crate::game::fields::route_entity("classname")
        {
            engine[cs] = Value::String(cx.intern_exact("noclass"));
        }
        self.ents[slot] = Some(GEntity {
            client: Some(client),
            ..GEntity::new(engine, script)
        });
        Ok(EntId(slot as u32, self.ent_gens[slot]))
    }

    /// Not onto the free list: `spawn` must never hand out a client's number. The Connect path
    /// resets `HostClient`.
    pub fn free_client(&mut self, slot: usize) {
        self.edits += 1;
        if slot < MAX_CLIENTS
            && let Some(e) = self.ents[slot].take()
        {
            self.leave_object(EntId(slot as u32, self.ent_gens[slot]), Some(e));
            self.ent_gens[slot] = self.ent_gens[slot].wrapping_add(1);
        }
    }

    /// `GScr_NewHudElem` (0x4b184): the first free record with `game`'s [`hud_defaults`], or an
    /// error with all 1024 taken.
    pub fn spawn_hud_elem(&mut self, cx: &mut Cx, game: Game) -> Result<EntId, ErrorKind> {
        let Some(i) = self.huds.iter().position(|h| h.is_none()) else {
            return Err(ErrorKind::BadType("out of hudelems"));
        };
        let script = cx.new_struct();
        self.huds[i] = Some(GEntity {
            hud: Some(HudState::default()),
            ..GEntity::new(hud_defaults(game), script)
        });
        Ok(EntId(FIRST_HUD_ELEM + i as u32, self.hud_gens[i]))
    }

    /// `G_FreeEntity` (0x66948): onto the tail of the free list, but only above the reserved range
    /// (0x66bb1). `HudElem_Free` (0x4c570) only clears the record. A stale `id` frees nothing.
    pub fn free(&mut self, id: EntId) {
        if self.get(id).is_none() || id.0 == ENTITYNUM_WORLD {
            return;
        }
        if id.0 >= FIRST_HUD_ELEM {
            let i = (id.0 - FIRST_HUD_ELEM) as usize;
            let e = self.huds[i].take();
            self.leave_object(id, e);
            self.hud_gens[i] = self.hud_gens[i].wrapping_add(1);
            return;
        }
        self.release(id.0);
    }

    fn release(&mut self, num: u32) {
        let n = num as usize;
        self.edits += 1;
        let e = self.ents[n].take();
        self.leave_object(EntId(num, self.ent_gens[n]), e);
        self.ent_gens[n] = self.ent_gens[n].wrapping_add(1);
        if num >= FIRST_MAP_ENTITY && !self.queued.remove(&num) {
            self.free_list.push_back((num, self.clock_ms));
        }
    }

    /// `Scr_FreeEntityNum` on an entity that stays (UO's `freeVehicle`, coduo-vehicles.md 17):
    /// every handle out goes dead and the script fields go with the object. Returns the new handle.
    pub fn reissue(&mut self, cx: &mut Cx, id: EntId) -> Option<EntId> {
        if self.get(id).is_none() || id.0 >= FIRST_HUD_ELEM || id.0 == ENTITYNUM_WORLD {
            return None;
        }
        let n = id.0 as usize;
        self.edits += 1;
        self.ent_gens[n] = self.ent_gens[n].wrapping_add(1);
        self.ents[n].as_mut()?.script = cx.new_struct();
        Some(EntId(id.0, self.ent_gens[n]))
    }

    /// CoD2's `delete()`: `G_FreeEntity` runs inside the call, so the number joins the free list's
    /// tail now, stamped now; the entity itself goes with the deferred free.
    pub fn queue_number(&mut self, id: EntId) {
        if self.get(id).is_some()
            && (FIRST_MAP_ENTITY..ENTITYNUM_WORLD).contains(&id.0)
            && self.queued.insert(id.0)
        {
            self.free_list.push_back((id.0, self.clock_ms));
        }
    }

    /// `HudElem_ClientDisconnect` (0x4c0ec): free every element drawn for
    /// client `slot` alone, the `newClientHudElem` records whose owner is its
    /// entity number. A team or shared element is left alone.
    pub fn free_client_hud_elems(&mut self, slot: usize) -> Vec<EntId> {
        let owned: Vec<EntId> = self
            .iter_hud_elems()
            .filter(|(_, e)| e.hud.is_some_and(|h| h.owner == slot as u32))
            .map(|(id, _)| id)
            .collect();
        for &id in &owned {
            self.free(id);
        }
        owned
    }

    /// Arms `id`'s think. `at_ms` is on the same clock `run_thinks` reads
    /// (`GameHost::level_time_ms`).
    pub fn schedule(&mut self, id: EntId, think: ThinkFn, at_ms: i32) {
        if let Some(e) = self.get_mut_quiet(id) {
            e.think = Some(think);
            e.nextthink = at_ms;
        }
    }

    /// Takes an armed `ThinkFn::Free` off `id`, returning when it was due:
    /// a missile runs it in its own pool (`Missiles::schedule_free`).
    pub fn take_free_think(&mut self, id: EntId) -> Option<i32> {
        let e = self.get_mut_quiet(id)?;
        if e.think != Some(ThinkFn::Free) || e.nextthink <= 0 {
            return None;
        }
        e.think = None;
        Some(std::mem::take(&mut e.nextthink))
    }

    /// Every due think at once, by entity number: [`ObjectTable::run_think`]
    /// over the table. The server runs each entity's on its own turn in the
    /// entity pass; only tests, which run no pass, call this.
    #[must_use]
    pub fn run_thinks(&mut self, now_ms: i32) -> Vec<(EntId, ThinkFn)> {
        let ids: Vec<EntId> = self.iter_inuse().map(|(id, _)| id).collect();
        ids.into_iter()
            .filter_map(|id| Some((id, self.run_think(id, now_ms)?)))
            .collect()
    }

    /// `G_RunThink` for one entity, `nextthink` cleared first so it fires once. Returns the think
    /// the host has to run. An [`ThinkFn::item_pass`] think is left armed for the item pass.
    #[must_use]
    pub fn run_think(&mut self, id: EntId, now_ms: i32) -> Option<ThinkFn> {
        // Retail's `nextthink` of 0 is "no think", not "due now".
        let e = self.get(id)?;
        e.think.filter(|t| !t.item_pass())?;
        if e.nextthink == 0 || e.nextthink > now_ms {
            return None;
        }
        let e = self.get_mut_quiet(id)?;
        let think = e.think.filter(|t| !t.item_pass())?;
        e.think = None;
        e.nextthink = 0;
        match think {
            ThinkFn::Free
            | ThinkFn::RespawnItem
            | ThinkFn::FinishSpawningItem
            | ThinkFn::MiscSpawner => Some(think),
            ThinkFn::MultiWait => None,
            ThinkFn::ClearOwner => {
                if let Some(item) = e.item.as_mut() {
                    item.owner = None;
                }
                None
            }
            ThinkFn::HurtLife(end) => {
                if end < now_ms as f32 {
                    return Some(ThinkFn::Free);
                }
                e.think = Some(think);
                e.nextthink = now_ms + CONCUSSIVE_THINK_MS;
                None
            }
            ThinkFn::Concussive(end_ms) => {
                e.think = Some(if now_ms > end_ms {
                    ThinkFn::Free
                } else {
                    think
                });
                e.nextthink = now_ms + CONCUSSIVE_THINK_MS;
                None
            }
        }
    }

    /// Whether `id` carries its slot's current generation. The world's stays
    /// 0: `free` refuses it.
    fn current(&self, id: EntId) -> bool {
        let slot_gen = match id.0.checked_sub(FIRST_HUD_ELEM) {
            Some(i) => self.hud_gens.get(i as usize),
            None => self.ent_gens.get(id.0 as usize),
        };
        slot_gen == Some(&id.1)
    }

    /// The object `id` was handed out for, or `None` once it has been freed,
    /// whatever holds the slot now.
    pub fn get(&self, id: EntId) -> Option<&GEntity> {
        if !self.current(id) {
            return None;
        }
        match id.0.checked_sub(FIRST_HUD_ELEM) {
            Some(i) => self.huds[i as usize].as_ref(),
            None if id.0 == ENTITYNUM_WORLD => self.world.as_ref(),
            None => self.ents[id.0 as usize].as_ref(),
        }
    }

    pub fn get_mut(&mut self, id: EntId) -> Option<&mut GEntity> {
        if !self.current(id) {
            return None;
        }
        // A HUD element or the world is no slot `iter_inuse` walks.
        if id.0 < FIRST_HUD_ELEM && id.0 != ENTITYNUM_WORLD {
            self.edits += 1;
        }
        match id.0.checked_sub(FIRST_HUD_ELEM) {
            Some(i) => self.huds[i as usize].as_mut(),
            None if id.0 == ENTITYNUM_WORLD => self.world.as_mut(),
            None => self.ents[id.0 as usize].as_mut(),
        }
    }

    /// The live handle for entity number `n`, for code that holds a number
    /// rather than a handle: a client slot, a trace's hit.
    pub fn handle(&self, n: u32) -> Option<EntId> {
        let id = EntId(n, *self.ent_gens.get(n as usize)?);
        self.get(id).map(|_| id)
    }

    /// [`Self::get_mut`] for a write that leaves `engine` alone: a reader of [`Self::edits`] reads
    /// that and which slots are in use, nothing else.
    pub fn get_mut_quiet(&mut self, id: EntId) -> Option<&mut GEntity> {
        if !self.current(id) || id.0 >= FIRST_HUD_ELEM || id.0 == ENTITYNUM_WORLD {
            return self.get_mut(id);
        }
        self.ents[id.0 as usize].as_mut()
    }

    /// [`Self::get_mut`] for a write to engine slot `slot` alone: it moves
    /// [`Self::slot_edits`] of `slot`, not [`Self::edits`].
    pub fn get_mut_slot(&mut self, id: EntId, slot: usize) -> Option<&mut GEntity> {
        if !self.current(id) || id.0 >= FIRST_HUD_ELEM || id.0 == ENTITYNUM_WORLD {
            return self.get_mut(id);
        }
        if self.slot_edits.len() <= slot {
            self.slot_edits.resize(slot + 1, 0);
        }
        self.slot_edits[slot] += 1;
        self.ents[id.0 as usize].as_mut()
    }

    /// How many [`Self::get_mut_slot`] writes engine slot `slot` took: a
    /// cache over that slot is current while this and [`Self::edits`] both
    /// read what it was built on.
    pub fn slot_edits(&self, slot: usize) -> u64 {
        self.slot_edits.get(slot).copied().unwrap_or(0)
    }

    /// Whatever holds entity number `n` now.
    pub fn by_number_mut(&mut self, n: u32) -> Option<&mut GEntity> {
        let id = self.handle(n)?;
        self.get_mut(id)
    }

    /// Ascending `g_hudelems` index, live records only. That is the order
    /// retail copies them to a client in (`HudElem_UpdateClient` 0x4bf00
    /// walks the pool from slot 0), and so the order they take on the wire.
    pub fn iter_hud_elems(&self) -> impl Iterator<Item = (EntId, &GEntity)> {
        self.huds.iter().enumerate().filter_map(|(i, e)| {
            e.as_ref()
                .map(|e| (EntId(FIRST_HUD_ELEM + i as u32, self.hud_gens[i]), e))
        })
    }

    /// Ascending entity number, live slots only: `Scr_GetEntArray`'s walk.
    pub fn iter_inuse(&self) -> impl Iterator<Item = (EntId, &GEntity)> {
        self.ents
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.as_ref().map(|e| (EntId(i as u32, self.ent_gens[i]), e)))
    }

    /// [`Self::iter_inuse`] for the writes of [`Self::get_mut_quiet`].
    pub fn iter_inuse_quiet(&mut self) -> impl Iterator<Item = &mut GEntity> {
        self.ents.iter_mut().flatten()
    }

    /// Every live object's script struct and the struct and array values in
    /// its engine and client fields, HUD elements and the world included:
    /// the table's part of `Host::roots`.
    pub fn script_roots(&self, out: &mut Vec<Value>) {
        let objects = self.ents.iter().chain(&self.huds).flatten();
        for e in objects.chain(&self.world) {
            out.push(Value::Struct(e.script));
            let fields = e.engine.iter().chain(e.client.iter().flatten());
            out.extend(fields.filter(|v| matches!(v, Value::Struct(_) | Value::Array(_))));
        }
        let removed = self.removed.iter().flatten();
        out.extend(removed.map(|r| Value::Struct(r.1)));
    }

    #[cfg(test)]
    pub fn force_num_entities_for_test(&mut self, n: u32) {
        self.num_entities = n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_gsc::EntId;

    /// Object model doc 11.
    #[test]
    fn spawn_numbers_climb_from_seventy_two() {
        let mut vm = vcod_gsc::Vm::new();
        vm.with_cx(|cx| {
            let mut t = ObjectTable::new();
            assert_eq!(t.spawn(cx).unwrap(), EntId(72, 0));
            assert_eq!(t.spawn(cx).unwrap(), EntId(73, 0));
            assert_eq!(t.num_entities(), 74);
        });
    }

    /// Measured on the retail server (object model doc 14).
    #[test]
    fn a_freed_slot_is_handed_out_again_before_the_counter() {
        let mut vm = vcod_gsc::Vm::new();
        vm.with_cx(|cx| {
            let mut t = ObjectTable::new();
            let a = t.spawn(cx).unwrap();
            let b = t.spawn(cx).unwrap();
            t.free(a);
            assert_eq!(
                t.iter_inuse().map(|(id, _)| id).collect::<Vec<_>>(),
                vec![b]
            );
            assert_eq!(t.spawn(cx).unwrap().0, a.0);
            assert_eq!(t.spawn(cx).unwrap(), EntId(74, 0));
        });
    }

    #[test]
    fn the_free_list_is_first_in_first_out() {
        let mut vm = vcod_gsc::Vm::new();
        vm.with_cx(|cx| {
            let mut t = ObjectTable::new();
            let a = t.spawn(cx).unwrap();
            let b = t.spawn(cx).unwrap();
            let c = t.spawn(cx).unwrap();
            t.free(b);
            t.free(a);
            t.free(a);
            assert_eq!(t.spawn(cx).unwrap().0, b.0);
            assert_eq!(t.spawn(cx).unwrap().0, a.0);
            assert_eq!(t.spawn(cx).unwrap(), EntId(c.0 + 1, 0));
        });
    }

    /// cod4-combat.md 14.
    #[test]
    fn a_queued_number_keeps_the_delete_order() {
        let mut vm = vcod_gsc::Vm::new();
        vm.with_cx(|cx| {
            let mut t = ObjectTable::new();
            t.set_reuse_after(500);
            t.set_clock(1000);
            let a = t.spawn(cx).unwrap();
            let b = t.spawn(cx).unwrap();
            t.queue_number(b);
            t.queue_number(a);
            t.set_clock(1600);
            assert_eq!(t.spawn(cx).unwrap().0, b.0 + 1);
            t.free(a);
            t.free(b);
            assert_eq!(t.spawn(cx).unwrap().0, b.0);
            assert_eq!(t.spawn(cx).unwrap().0, a.0);
            let c = t.spawn(cx).unwrap();
            assert_eq!(c.0, b.0 + 2);
            t.force_num_entities_for_test(ENTITYNUM_WORLD);
            t.queue_number(c);
            t.free(EntId(b.0, 1));
            assert_eq!(t.spawn(cx).unwrap().0, b.0, "a full table");
        });
    }

    /// `G_Spawn` 0x811e988; mp_toujane's script entities start at 617 (cod2-protocol.md 15.1).
    #[test]
    fn a_cod2_slot_waits_500_ms_before_reuse() {
        let mut vm = vcod_gsc::Vm::new();
        vm.with_cx(|cx| {
            let mut t = ObjectTable::new();
            t.set_reuse_after(500);
            t.set_clock(1000);
            let a = t.spawn(cx).unwrap();
            t.free(a);
            assert_eq!(t.spawn(cx).unwrap().0, a.0 + 1);
            t.spawn_freed().unwrap();
            t.set_clock(1499);
            assert_eq!(t.spawn(cx).unwrap().0, a.0 + 3);
            t.set_clock(1500);
            assert_eq!(t.spawn(cx).unwrap(), EntId(a.0, 1));
            assert_eq!(t.spawn(cx).unwrap(), EntId(a.0 + 2, 1), "spawned freed");
        });
    }

    /// Retail's stale handle equals nothing but its own copies (`# probe_stale_handle`).
    #[test]
    fn a_stale_handle_does_not_reach_its_slots_next_object() {
        let mut vm = vcod_gsc::Vm::new();
        vm.with_cx(|cx| {
            let mut t = ObjectTable::new();
            let old = t.spawn(cx).unwrap();
            t.free(old);
            let new = t.spawn(cx).unwrap();
            assert_eq!(new.0, old.0, "the slot was not reused");
            assert_ne!(new, old);
            assert!(t.get(old).is_none());
            assert_eq!(t.handle(old.0), Some(new));
            t.free(old);
            assert!(t.get(new).is_some(), "a stale free took the new object");

            let old = t.spawn_hud_elem(cx, Game::Cod1).unwrap();
            t.free(old);
            let new = t.spawn_hud_elem(cx, Game::Cod1).unwrap();
            assert_eq!(new.0, old.0, "the record was not reused");
            assert!(t.get(old).is_none());
            t.free(old);
            assert!(t.get(new).is_some(), "a stale destroy took the new element");

            let old = t.spawn_client(cx, 2, None).unwrap();
            t.free_client(2);
            let new = t.spawn_client(cx, 2, None).unwrap();
            assert!(t.get(old).is_none());
            assert!(t.get(new).is_some());
        });
    }

    /// `Scr_GetEntArray` 0x61980.
    #[test]
    fn iteration_is_ascending_entity_number() {
        let mut vm = vcod_gsc::Vm::new();
        vm.with_cx(|cx| {
            let mut t = ObjectTable::new();
            let ids: Vec<_> = (0..5).map(|_| t.spawn(cx).unwrap()).collect();
            assert_eq!(t.iter_inuse().map(|(id, _)| id).collect::<Vec<_>>(), ids);
        });
    }

    /// `probe_delete` on retail.
    #[test]
    fn a_scheduled_free_keeps_the_entity_until_the_think_is_due() {
        let mut vm = vcod_gsc::Vm::new();
        let mut ents = ObjectTable::new();
        let id = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        ents.schedule(id, ThinkFn::Free, 100);

        assert!(ents.run_thinks(50).is_empty(), "due before its time");
        assert!(ents.get(id).is_some(), "freed before the think was due");
        assert_eq!(ents.iter_inuse().count(), 1);

        assert_eq!(ents.run_thinks(100), vec![(id, ThinkFn::Free)]);
        ents.free(id);
        assert!(ents.get(id).is_none(), "still live past the think");
        assert_eq!(ents.iter_inuse().count(), 0);

        // The number is back on the free list, so the next spawn reuses it.
        let next = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        assert_eq!(next.0, id.0);
    }

    /// `Concussive_think` re-arms every 100 ms, then `G_FreeEntity` runs 100 ms on.
    #[test]
    fn a_concussive_entity_is_freed_700_ms_after_its_blast() {
        let mut vm = vcod_gsc::Vm::new();
        let mut ents = ObjectTable::new();
        let id = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        ents.schedule(id, ThinkFn::Concussive(500), CONCUSSIVE_THINK_MS);
        for t in (100..=600).step_by(100) {
            assert_eq!(ents.run_think(id, t), None, "at {t}");
        }
        assert_eq!(ents.run_think(id, 650), None, "the free is due at 700");
        assert_eq!(ents.run_think(id, 700), Some(ThinkFn::Free));
    }

    #[test]
    fn a_think_fires_once() {
        let mut vm = vcod_gsc::Vm::new();
        let mut ents = ObjectTable::new();
        let id = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        ents.schedule(id, ThinkFn::Free, 100);
        assert_eq!(ents.run_thinks(100), vec![(id, ThinkFn::Free)]);
        ents.free(id);
        let reused = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        assert_eq!(reused.0, id.0);
        assert!(ents.run_thinks(200).is_empty());
        assert!(
            ents.get(reused).is_some(),
            "the think fired twice and freed the reuse"
        );
    }

    #[test]
    fn a_client_entity_takes_its_slot_number_and_leaves_map_numbering_alone() {
        let mut vm = vcod_gsc::Vm::new();
        let mut ents = ObjectTable::new();
        let before = ents.num_entities();
        let id = vm.with_cx(|cx| ents.spawn_client(cx, 3, None).unwrap());
        assert_eq!(id, vcod_gsc::EntId(3, 0));
        assert_eq!(
            ents.num_entities(),
            before,
            "a client moved the map counter"
        );
        let first_map = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        assert_eq!(first_map, vcod_gsc::EntId(FIRST_MAP_ENTITY, 0));
    }

    #[test]
    fn freeing_a_client_does_not_hand_its_number_to_the_map() {
        let mut vm = vcod_gsc::Vm::new();
        let mut ents = ObjectTable::new();
        vm.with_cx(|cx| ents.spawn_client(cx, 2, None).unwrap());
        ents.free_client(2);
        let first_map = vm.with_cx(|cx| ents.spawn(cx).unwrap());
        assert_eq!(first_map, vcod_gsc::EntId(FIRST_MAP_ENTITY, 0));
    }

    #[test]
    fn the_table_stops_at_entitynum_world() {
        let mut vm = vcod_gsc::Vm::new();
        vm.with_cx(|cx| {
            let mut t = ObjectTable::new();
            t.force_num_entities_for_test(ENTITYNUM_WORLD);
            assert!(t.spawn(cx).is_err());
        });
    }
}
