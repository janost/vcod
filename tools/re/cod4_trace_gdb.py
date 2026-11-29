# gdb python for cod4_lnxded 1.7: each script `physicsTrace` (0x80be7e0),
# `playerPhysicsTrace` (0x80c1e98) and `bulletTrace` (0x80c65fa) a probe
# runs, the trace_t its G_TraceCapsule (0x80b408a) or G_LocationalTrace
# (0x80b4020) filled, the kernel arm that changed its fraction last and the
# point the builtin returns, one line a call into $TRACE_OUT
# (cod4-collision.md 3.4, 3.4.1). Every float is its f32 bits in hex:
#
#   <kind> <arm> <start x y z> <end x y z> <fraction> <normal x y z>
#     <flags> <contents> <surface flags> <point x y z> [<normal x y z>]
#
# kind `p` (a point), `b` (the player's box) or `l` (bulletTrace, which
# adds the normal its array returns: the trace's on a hit, the segment's
# direction on a miss); flags the word at trace_t
# +0x28 (allsolid, startsolid, walkable a byte each, LSB first). The arm
# comes off a hardware watchpoint on the fraction, which gdb reports only
# when a store changes the value: the instruction after the last such write
# and, for the edge kernel 0x81150ae, its return address, looked
# up in ARMS; a write the table does not name prints `pc<eip>:<caller>`.
#
#   GDB_PY=$PWD/tools/re/cod4_trace_gdb.py TRACE_OUT=$PWD/tmp/traces.txt \
#       tools/run_probe_cod4_gsc.sh <probe.gsc> [map]
import os
import struct

import gdb

OUT = open(os.environ.get("TRACE_OUT", "trace-gdb.txt"), "w", buffering=1)
EDGE = {0x8115310, 0x8115417}  # 0x81150ae's two fraction stores
# (eip after the store, caller or 0) -> arm; the AABB trace walk 0x811673a
# inlines all but the edge kernel and the border sphere 0x811626a.
ARMS = {
    0x8117290: "face",  # 0x811728e
    0x811770F: "corner",  # 0x811770d, the swept sphere's root
    0x8117A8A: "corner_reach",  # within reach, fraction 0
    0x8117720: "border",  # 0x811771e, the straight part
    0x811796D: "border_reach",  # a corner within reach, fraction 0
    0x8117AF4: "border_reach",
    0x811661A: "bsphere_corner",  # 0x8116614.., the swept root
    0x81166B2: "bsphere_reach",  # 0x81166ac
    0x81179CA: "point",  # 0x81179c8, the point sweep's crossing
    0x811B37E: "brush",  # the brush walk's enter fraction
}
EDGE_CALLERS = {0x811631A: "bsphere_edge"}  # else the triangle arm's edges
inf = None
st = {"w": [], "tr": None, "wps": [], "kind": None, "s": None, "e": None}


def mem(a, n):
    return bytes(inf.read_memory(a, n))


def u32(a):
    return struct.unpack("<I", mem(a, 4))[0]


def words(a, n):
    return " ".join("%08x" % w for w in struct.unpack("<%dI" % n, mem(a, 4 * n)))


def reg(n):
    return int(gdb.parse_and_eval("$" + n)) & 0xFFFFFFFF


class B(gdb.Breakpoint):
    def __init__(self, addr, fn):
        super().__init__("*0x%x" % addr, internal=True)
        self.fn = fn

    def stop(self):
        self.fn()
        return False


class W(gdb.Breakpoint):
    def __init__(self, addr):
        super().__init__("*(int*)0x%x" % addr, gdb.BP_WATCHPOINT, gdb.WP_WRITE, internal=True)

    def stop(self):
        st["w"].append((reg("eip"), u32(reg("ebp") + 4)))
        return False


def arm(w):
    if not w:
        return "none"
    pc, caller = w[-1]
    if pc in EDGE:
        return EDGE_CALLERS.get(caller, "edge")
    return ARMS.get(pc, "pc%x:%x" % (pc, caller))


def at_call(kind):
    def f():
        esp = reg("esp")
        tr, s, _, _, e = (u32(esp + 4 * i) for i in range(5))
        st.update(kind=kind, tr=tr, w=[], s=words(s, 3), e=words(e, 3))
        st["wps"] = [W(tr)]
    return f


def at_locational():
    # G_LocationalTrace(trace, start, end, pass, mask, priority)
    esp = reg("esp")
    tr, s, e = (u32(esp + 4 * i) for i in range(3))
    st.update(kind="l", tr=tr, w=[], s=words(s, 3), e=words(e, 3), n=None)
    st["wps"] = [W(tr)]


def at_bullet_point():
    st["pt"] = words(reg("ebp") - 0x30, 3)


def at_bullet_miss():
    st["n"] = words(reg("ebp") - 0x3C, 3)


def at_bullet_end():
    n = st["n"] or words(st["tr"] + 4, 3)
    OUT.write("l %s %s %s %s %s %s\n" % (arm(st["w"]), st["s"], st["e"], st["t"], st["pt"], n))


def at_ret():
    for w in st["wps"]:
        w.delete()
    st["wps"] = []
    t = st["tr"]
    st["t"] = "%s %s %08x %s %s" % (
        words(t, 1), words(t + 4, 3), u32(t + 0x28) & 0xFFFFFF, words(t + 0x14, 1), words(t + 0x10, 1))


def at_point():
    OUT.write("%s %s %s %s %s %s\n" % (
        st["kind"], arm(st["w"]), st["s"], st["e"], st["t"], words(reg("ebp") - 0x2C, 3)))


gdb.execute("set pagination off")
gdb.execute("set confirm off")
gdb.execute("handle SIGPIPE nostop noprint pass")
gdb.execute("starti")
inf = gdb.selected_inferior()
B(0x80BE80E, at_call("p"))
B(0x80BE813, at_ret)
B(0x80BE849, at_point)
B(0x80C1EC6, at_call("b"))
B(0x80C1ECB, at_ret)
B(0x80C1F01, at_point)
B(0x80C667E, at_locational)
B(0x80C6683, at_ret)
B(0x80C66D2, at_bullet_point)  # after the position's three stores
B(0x80C67A0, at_bullet_miss)  # after the miss normal's
B(0x80C67C9, at_bullet_end)  # both arms' normal added
gdb.execute("continue")
