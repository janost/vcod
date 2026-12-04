# gdb python for cod4_lnxded 1.7, the `body_passed_poses` and `clone_melee`
# probes' driver (cod4-collision.md 3.4.1.7, 3.4.1.8): it holds a test
# client's stance and buttons and logs the box the passed traces meet it as
# and what a swing or a round meets.
#
# - A `logPrint` (the builtin's call at 0x80bd227) of `PROBE body stance
#   <stand|crouch|prone>` sets the stance; from then on every test client's
#   cmd (`SV_BotUserMove` 0x81753f6, its `SV_ClientThink` call at 0x8175460)
#   holds that stance's button (prone 0x100, crouch 0x200) and no other, with
#   no move and no turn, so pmove takes the stance as it would a player's.
# - A `PROBE body press <client> <buttons>` line (the `clone_melee` probe's,
#   after a stance line) adds those buttons (melee 0x4, attack 0x1) to that
#   test client's cmds from then on, each such cmd logged as `cmd <client>
#   <buttons>`.
# - The melee contact (0x80a2794) writes `melee <attacker> swing` on entry and
#   `melee <attacker> hit <id> <fraction> <surfaceFlags> <+0x14>` once
#   `Trace_GetEntityHitId` (0x811a870, its return at 0x80a2805) names what the
#   swing met, then for an entity `melee ent <id> <origin> <contents>
#   <svFlags> model <index> script_model <0|1>`; `Bullet_Trace` (0x8089f14) writes `round <start> <end>
#   <fraction> <hitType>` after its trace (0x8089f83) and `round ent <number>`
#   for a hit (0x8089fbf; 1022 the world).
# - With CLONE_ANIMS set: each `PROBE clone` log line goes out as `log <level.time>
#   <line>`, each `round` line ends in ` at <level.time>`, and `round ent` names
#   what it met: `clone <legsAnim> <torsoAnim> <eFlags> <r.currentOrigin bits>
#   <apos.trBase>` for a non-client, `client <legsAnim> <torsoAnim> <origin bits>`
#   for a client. `corpse <level.time> <entity> <legsAnim> <torsoAnim> <origin
#   bits>` comes from `G_RunCorpse`'s `BG_PlayerAnimation` call (0x80ba1e5)
#   whenever a clone's two anims differ from the last it logged, and every
#   frame from a `PROBE clone row round` line until the next row or `done`
#   (cod4-collision.md 3.4.1.8.1). Then `cloned <level.time> <entity> <ps.origin bits>
#   <client r.currentOrigin bits> <ps.velocity>` at `PlayerCmd_ClonePlayer`'s link
#   (0x80ad1e5), and for the first 150 ms of each clone `move pre|post <level.time>
#   <entity> <pos.trType> <pos.trTime> <pos.trBase bits> <pos.trDelta>
#   <r.currentOrigin bits> <apos.trBase>` around `G_RunCorpse`'s `G_RunCorpseMove`
#   call (0x80ba12e). `level.time` is 0x836f8ac; the clone's anims are
#   `entityState_t` +0xcc and +0xd0 (`PlayerCmd_ClonePlayer`'s copies,
#   0x80ad1b6..0x80ad1c8).
# - With CLONE_TREE set too, each clone's XAnim tree as `tree <where> <level.time>
#   <entity>` and one `info` line per node, depth first in child order: `info
#   <depth> <index> <animIndex> <name|-> <time> <oldTime> <loops> <blend left>
#   <goal weight> <weight> <rate> <instant>`, the floats as bit patterns
#   (`XAnimInfo`, 0x38 bytes from 0x140df040: +0xa next sibling, +0xc first
#   child, +0x10 the anim index, +0x14 the leaf's parts, whose +0 is the clip's
#   name; +0x18..+0x34 the state; the tree's +4 its root info). `where` is
#   `live` and `clone` at `PlayerCmd_ClonePlayer` (0x80ad113, past
#   `XAnimCloneAnimTree` 0x81c0ffc copying the client's server DObj tree into
#   the corpse slot's), `pre` and `post` around `G_RunCorpse`'s
#   `BG_PlayerAnimation` (0x80ba1e5, 0x80ba1ea; the corpse slot's `clientInfo_t`
#   in ebx, its tree at +0x4a8) for the clone's first 300 ms, and `round` at a
#   round's hit on a clone (0x8089fbf; the entity's server DObj, `SV_` 0x8125e12's
#   table: 0x88e7780 by entity, 100-byte DObjs from 0x88e7fa0, the tree at +0).
#   `ClientEndFrame`'s `BG_PlayerAnimation` call (0x80a6f52) writes `end <level.time>
#   <entity> <legsAnim> <torsoAnim>` for a client whose anims changed or whose last
#   call was not the frame before, and dumps its tree as `end` then and on the
#   next two calls. Its spectator arm's `SpectatorClientEndFrame` call (0x80a70c9)
#   writes `spec <level.time> <entity>` on a client's first such frame after any
#   other, and a `PROBE clone tree <entity> ...` log line dumps that entity's
#   server DObj tree as `log` (cod4-collision.md 3.4.1.8.2.1).
# - `SV_TracePassed`'s temp box arm (the `CM_TempBoxModel` call at 0x817d9b5)
#   writes `box <entity> <mins x y z> <maxs x y z> <contents> <svFlags>
#   <origin x y z>` to $BOX_OUT when an entity's box or origin
#   (`r.currentOrigin`, its f32 bits in hex) differs from the last it logged.
#
#   GDB_PY=$PWD/tools/re/cod4_body_stance_gdb.py BOX_OUT=$PWD/tmp/boxes.txt \
#       tools/run_probe_cod4_gsc.sh <probe.gsc> [map]
import os
import struct

import gdb

OUT = open(os.environ.get("BOX_OUT", "body-stance-gdb.txt"), "w", buffering=1)
BUTTONS = {"stand": 0, "crouch": 0x200, "prone": 0x100}
inf = None
st = {"stance": None, "boxes": {}, "press": {}, "anims": {}}
CLONE_ANIMS = bool(os.environ.get("CLONE_ANIMS"))
LEVEL_TIME = 0x836F8AC
CLONE_TREE = CLONE_ANIMS and bool(os.environ.get("CLONE_TREE"))
STEP_WATCH = CLONE_TREE and bool(os.environ.get("STEP_WATCH"))
INFOS = 0x140DF040


def f32(a):
    return struct.unpack("<f", mem(a, 4))[0]


def vec(a):
    return " ".join("%g" % v for v in struct.unpack("<3f", mem(a, 12)))


def mem(a, n):
    return bytes(inf.read_memory(a, n))


def u32(a):
    return struct.unpack("<I", mem(a, 4))[0]


def reg(n):
    return int(gdb.parse_and_eval("$" + n)) & 0xFFFFFFFF


class B(gdb.Breakpoint):
    def __init__(self, addr, fn):
        super().__init__("*0x%x" % addr, internal=True)
        self.fn = fn

    def stop(self):
        self.fn()
        return False


def at_log():
    s = mem(u32(reg("esp")), 160).split(b"\0")[0].decode("latin-1")
    if CLONE_ANIMS and s.startswith("PROBE clone"):
        OUT.write("log %d %s\n" % (u32(LEVEL_TIME), s.rstrip("\n")))
        if s.startswith("PROBE clone row ") or s.startswith("PROBE clone done"):
            st["every"] = s.startswith("PROBE clone row round")
    if CLONE_TREE and s.startswith("PROBE clone tree "):
        num = int(s.split()[3])
        tree("log", num, dobj_tree(num))
    if s.startswith("PROBE body stance "):
        st["stance"] = s.split()[3]
    if s.startswith("PROBE body press "):
        _, _, _, client, buttons = s.split()
        st["press"][int(client)] = int(buttons)
        OUT.write("press %s %s\n" % (client, buttons))


def at_bot_cmd():
    if st["stance"] is None:
        return
    press = st["press"].get(reg("ebx"), 0)
    cmd = u32(reg("esp") + 4)
    buttons = BUTTONS[st["stance"]] | press
    inf.write_memory(cmd + 4, struct.pack("<I", buttons))
    # The random cmd (0x817546d, a client not in a killcam) also turns the
    # view and may press attack (`sv_botsPressAttackBtn`): hold all still.
    inf.write_memory(cmd + 8, bytes(12))
    inf.write_memory(cmd + 0x16, b"\0\0")  # forward and right moves
    if press:
        OUT.write("cmd %d %x\n" % (reg("ebx"), buttons))


def at_temp_box():
    ent = reg("esi")
    num = u32(ent)
    v = struct.unpack("<6f", mem(ent + 0x108, 24))
    origin = " ".join("%08x" % w for w in struct.unpack("<3I", mem(ent + 0x13C, 12)))
    box = "%s %08x %02x %s" % (
        " ".join("%g" % f for f in v), u32(ent + 0x120), mem(ent + 0xF6, 1)[0], origin)
    if st["boxes"].get(num) != box:
        st["boxes"][num] = box
        OUT.write("box %d %s\n" % (num, box))


def at_melee():
    OUT.write("melee %d swing\n" % u32(reg("eax")))


def at_melee_hit():
    tr, hit = reg("ebx"), reg("eax") & 0xFFFF
    OUT.write("melee %d hit %d %g %x %x\n" % (
        u32(reg("esi")), hit, f32(tr), u32(tr + 0x10), u32(tr + 0x14)))
    if hit < 1022:
        # g_entities (0x841f260, 628 bytes each): `r.currentOrigin`,
        # `r.contents`, `svFlags`, the model index and whether the classname
        # is `script_model` (its string id at 0x836f110).
        ent = 0x841F260 + 628 * hit
        cls = struct.unpack("<H", mem(ent + 0x170, 2))[0]
        sm = struct.unpack("<H", mem(0x836F110, 2))[0]
        OUT.write("melee ent %d %s %x %02x model %d script_model %d\n" % (
            hit, vec(ent + 0x13C), u32(ent + 0x120), mem(ent + 0xF6, 1)[0],
            struct.unpack("<H", mem(ent + 0x168, 2))[0], int(cls == sm)))



def at_round():
    bp, tr = reg("ebx"), reg("edi")
    at = " at %d" % u32(LEVEL_TIME) if CLONE_ANIMS else ""
    OUT.write("round %s %s %g %d%s\n" % (
        vec(bp + 0x1C), vec(bp + 0x28), f32(tr), u32(tr + 0x1C), at))


def bits(a):
    return " ".join("%08x" % w for w in struct.unpack("<3I", mem(a, 12)))


def u16(a):
    return struct.unpack("<H", mem(a, 2))[0]


def name_at(pp):
    """The string a pointer at `pp` names, or `-`."""
    try:
        return mem(u32(pp), 64).split(b"\0")[0].decode("latin-1") or "-"
    except gdb.MemoryError:
        return "-"


def info_lines(i, depth):
    a = INFOS + 0x38 * i
    leaf = u16(a + 0xC) == 0 and u32(a + 0x14) > 0x10000
    name = name_at(u32(a + 0x14)) if leaf else "-"
    t, ot = u32(a + 0x18), u32(a + 0x1C)
    loops = struct.unpack("<HH", mem(a + 0x20, 4))
    rest = struct.unpack("<5I", mem(a + 0x24, 20))
    OUT.write("info %d %d %d %s %08x %08x %d/%d %s\n" % (
        depth, i, u16(a + 0x10), name, t, ot, loops[0], loops[1],
        " ".join("%08x" % w for w in rest)))
    child = u16(a + 0xC)
    while child:
        info_lines(child, depth + 1)
        child = u16(INFOS + 0x38 * child + 0xA)


def tree(where, num, t):
    if not t:
        OUT.write("tree %s %d %d none\n" % (where, u32(LEVEL_TIME), num))
        return
    OUT.write("tree %s %d %d\n" % (where, u32(LEVEL_TIME), num))
    root = u16(t + 4)
    if root:
        info_lines(root, 0)


def dobj_tree(num):
    k = struct.unpack("<h", mem(0x88E7780 + 2 * num, 2))[0]
    return u32(0x88E7FA0 + 100 * k) if k else 0


def fresh(num):
    born = st.get("born", {}).get(num)
    return born is not None and u32(LEVEL_TIME) - born <= 300


def at_corpse_tree(where):
    num = u32(reg("esi"))
    if fresh(num):
        t = u32(reg("ebx") + 0x4A8)
        tree(where, num, t)
        if where == "post":
            watch_leaf("corpse%d" % num, t, "pb_stand_alert")


def at_end_frame():
    ent = reg("esi")
    num, now = u32(ent), u32(LEVEL_TIME)
    anims = (u32(ent + 0xCC), u32(ent + 0xD0))
    last = st.setdefault("end", {}).get(num)
    left = 0
    if last is None or last[0] != anims or now - last[1] != 50:
        OUT.write("end %d %d %d %d\n" % (now, num, anims[0], anims[1]))
        left = 3
    elif last[2]:
        left = last[2]
    if left:
        tree("end", num, dobj_tree(num))
    st["end"][num] = (anims, now, max(left - 1, 0))
    if num == 1 and last is not None and last[0][0] == 0 and anims[0] & 0x1FF == 185:
        st["idle_at"] = now
    if num == 1 and st.get("idle_at") and now - st["idle_at"] == 50:
        watch_leaf("live%d" % st["idle_at"], dobj_tree(num), "pb_stand_alert")


def at_spectator_end_frame():
    num, now = u32(reg("eax")), u32(LEVEL_TIME)
    last = st.setdefault("spec", {}).get(num)
    if last is None or now - last != 50:
        OUT.write("spec %d %d\n" % (now, num))
    st["spec"][num] = now


class W(gdb.Breakpoint):
    """A write watch on an info's time (+0x18) logging the writer's pc and
    the return addresses up the frame chain, `left` times."""

    def __init__(self, tag, addr, left):
        super().__init__("*(unsigned int *)0x%x" % addr, gdb.BP_WATCHPOINT, gdb.WP_WRITE,
                         internal=True)
        self.tag, self.addr, self.left = tag, addr, left

    def stop(self):
        ebp, rets = reg("ebp"), []
        for _ in range(6):
            try:
                rets.append("%x" % u32(ebp + 4))
                ebp = u32(ebp)
            except gdb.MemoryError:
                break
        OUT.write("step %s %d pc %x time %08x up %s\n" % (
            self.tag, u32(LEVEL_TIME), reg("eip"), u32(self.addr), " ".join(rets)))
        self.left -= 1
        if self.left <= 0:
            self.enabled = False
        return False


def watch_leaf(tag, t, name):
    if not STEP_WATCH or not t or tag in st.setdefault("watched", set()):
        return
    def walk(i):
        a = INFOS + 0x38 * i
        child = u16(a + 0xC)
        if not child and u32(a + 0x14) > 0x10000 and name_at(u32(a + 0x14)) == name:
            return a
        while child:
            found = walk(child)
            if found:
                return found
            child = u16(INFOS + 0x38 * child + 0xA)
        return None
    a = walk(u16(t + 4)) if u16(t + 4) else None
    if a:
        st["watched"].add(tag)
        W(tag, a + 0x18, 6)


def at_cloned_tree():
    num = u32(reg("edi"))
    st.setdefault("born", {})[num] = u32(LEVEL_TIME)
    tree("live", num, u32(reg("ebp") - 0x14))
    tree("clone", num, u32(reg("esi") + 0x4B4))


def at_round_ent():
    ent = reg("edx")
    num = u32(ent) if ent else 1022
    if not CLONE_ANIMS or num >= 1022:
        OUT.write("round ent %d\n" % num)
    elif num < 64:
        OUT.write("round ent %d client %d %d %s\n" % (
            num, u32(ent + 0xCC), u32(ent + 0xD0), bits(ent + 0x13C)))
    else:
        OUT.write("round ent %d clone %d %d %x %s %s\n" % (
            num, u32(ent + 0xCC), u32(ent + 0xD0), u32(ent + 8), bits(ent + 0x13C),
            vec(ent + 60)))
        if CLONE_TREE:
            tree("round", num, dobj_tree(num))


def at_cloned():
    ent, ebp = reg("edi"), reg("ebp")
    ps, client = u32(ebp - 0x18), u32(ebp - 0x10)
    st.setdefault("born", {})[u32(ent)] = u32(LEVEL_TIME)
    OUT.write("cloned %d %d %s %s %s\n" % (
        u32(LEVEL_TIME), u32(ent), bits(ps + 0x1C), bits(client + 0x13C), vec(ps + 0x28)))


def corpse_move(when):
    ent = reg("esi")
    num, now = u32(ent), u32(LEVEL_TIME)
    born = st.get("born", {}).get(num)
    if born is None or now - born > 150:
        return
    OUT.write("move %s %d %d %d %d %s %s %s %s\n" % (
        when, now, num, u32(ent + 0xC), u32(ent + 0x10), bits(ent + 0x18), vec(ent + 0x24),
        bits(ent + 0x13C), vec(ent + 0x3C)))


def at_corpse_anim():
    ent = reg("esi")
    num = u32(ent)
    anims = (u32(ent + 0xCC), u32(ent + 0xD0))
    if st["anims"].get(num) != anims or st.get("every"):
        st["anims"][num] = anims
        OUT.write("corpse %d %d %d %d %s\n" % (
            u32(LEVEL_TIME), num, anims[0], anims[1], bits(ent + 0x13C)))


gdb.execute("set pagination off")
gdb.execute("set confirm off")
gdb.execute("handle SIGPIPE nostop noprint pass")
gdb.execute("starti")
inf = gdb.selected_inferior()
B(0x80BD227, at_log)
B(0x8175460, at_bot_cmd)
B(0x817D9B5, at_temp_box)
B(0x80A2794, at_melee)
B(0x80A2805, at_melee_hit)
B(0x8089F83, at_round)
B(0x8089FBF, at_round_ent)
if CLONE_ANIMS:
    B(0x80BA1E5, at_corpse_anim)
    B(0x80AD1E5, at_cloned)
    B(0x80BA12E, lambda: corpse_move("pre"))
    B(0x80BA133, lambda: corpse_move("post"))
if CLONE_TREE:
    B(0x80AD113, at_cloned_tree)
    B(0x80BA1E5, lambda: at_corpse_tree("pre"))
    B(0x80BA1EA, lambda: at_corpse_tree("post"))
    B(0x80A6F52, at_end_frame)
    B(0x80A70C9, at_spectator_end_frame)
gdb.execute("continue")
