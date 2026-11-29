# gdb python for the CoD4 1.7 Windows client (iw3mp.exe) under
# tools/cod4_wine/run.sh: cod4_trace_gdb.py's job on the client's own trace.
# The listen server's `playerPhysicsTrace` (0x4d1160) calls G_TraceCapsule
# (0x537d70, at 0x4d11ca), which runs the world through the client's
# CM_Trace (0x4f4d30, at 0x537da8). Each call a probe runs is one line into
# $TRACE_OUT: the trace_t it filled, the kernel that changed its fraction last
# and the point the builtin returns (cod4-collision.md 3.6). Every float is
# its f32 bits in hex:
#
#   b <arm> <start x y z> <end x y z> <fraction> <normal x y z>
#     <flags> <contents> <surface flags> <point x y z> <last store>
#
# as cod4_trace_gdb.py's `b` lines, with the last store's address after the
# point. The arm comes off a hardware watchpoint on the fraction, which gdb
# reports only when a store changes the value (a 0 stored over a 0 is not
# seen): the function the last such store lies in, and for the edge kernel
# (0x4eff70) and the corner kernel (0x4f0370), which the triangle arm
# (0x4f05c0) and the border sphere (0x4f19f0) both call, the return address
# of its last entry.
#
#   COD4_DIR=<1.7 install> TRACE_OUT=$PWD/tmp/traces.txt TRACE_N=400 \
#       GDB_PY=$PWD/tools/re/cod4_trace_client_gdb.py \
#       PROBE_GSC=crates/cod4/tests/fixtures/gsc/border_take/probe.gsc \
#       tools/cod4_wine/run.sh +set g_gametype war +devmap mp_crash
#
# The map loads and the probe runs before gdb is attached, so once the
# client is in the game (frame RESTART_AT) the script writes `map_restart`
# into the command buffer and the probe runs again under the watch.
#
#   TRACE_OUT   the log (default trace-client-gdb.txt in the game root)
#   TRACE_N     the calls after which the script detaches (default 400)
#   RESTART_AT  the in-game frame of the `map_restart` (default 30)
#   TRACE_WRITES  1: also watch the normal's x and follow each row with a
#               `# writes` line: every store that changed the fraction (f)
#               or the normal's x (n), in order, as `tag:<address after>:<return
#               address of the edge or corner kernel, or 0>:<value>`
import os
import struct

import gdb

OUT = open(os.environ.get("TRACE_OUT", "trace-client-gdb.txt"), "w", buffering=1)
N = int(os.environ.get("TRACE_N", "400"))
RESTART_AT = int(os.environ.get("RESTART_AT", "30"))
WRITES = os.environ.get("TRACE_WRITES") == "1"
FRAME = 0x4FFCE0  # Com_ModifyMsec, once a frame
CL_INGAME = 0xC5F8F0  # dvar_t*, bool value at +0xc
CBUF = 0x1410BD4  # local client 0: data, maxsize, cursize
CALL, RET, POINT = 0x4D11CA, 0x4D11CF, 0x4D121E
EDGE, CORNER = 0x4EFF70, 0x4F0370
# return address of each edge and corner call -> the caller's name
BSPHERE_CALLS = {0x4F1A9E: "bsphere_edge", 0x4F1AB5: "bsphere_corner", 0x4F1AD2: "bsphere_corner"}
# [start, end) of each kernel, by address
FUNCS = [
    (0x4EFCE0, 0x4EFF70, "point"),
    (0x4EFF70, 0x4F0370, "edge"),
    (0x4F0370, 0x4F05C0, "corner"),
    (0x4F05C0, 0x4F19F0, "face"),
    (0x4F19F0, 0x4F1AE0, "bsphere"),
    (0x4F1AE0, 0x4F2000, "border"),
    (0x4F37E0, 0x4F3C40, "brush"),
    (0x537D70, 0x537FF0, "none"),  # G_TraceCapsule's clear to 1
]
inf = None
st = {"frames": 0, "n": 0, "w": [], "tr": None, "wps": [], "ret": {EDGE: 0, CORNER: 0}, "done": False}


def mem(a, n):
    return bytes(inf.read_memory(a, n))


def u32(a):
    return struct.unpack("<I", mem(a, 4))[0]


def words(a, n):
    return " ".join("%08x" % w for w in struct.unpack("<%dI" % n, mem(a, 4 * n)))


def reg(n):
    return int(gdb.parse_and_eval("$" + n)) & 0xFFFFFFFF


class B(gdb.Breakpoint):
    def __init__(self, addr, fn, enabled=True):
        super().__init__("*0x%x" % addr, internal=True)
        self.fn = fn
        self.enabled = enabled

    def stop(self):
        self.fn()
        return st["done"]


class W(gdb.Breakpoint):
    def __init__(self, addr, tag):
        super().__init__("*(int*)0x%x" % addr, gdb.BP_WATCHPOINT, gdb.WP_WRITE, internal=True)
        self.addr, self.tag = addr, tag

    def stop(self):
        pc = reg("pc")
        ret = 0
        if EDGE <= pc < CORNER:
            ret = st["ret"][EDGE]
        elif CORNER <= pc < 0x4F05C0:
            ret = st["ret"][CORNER]
        if self.tag == "f":
            st["w"].append((pc, ret))
        st["all"].append("%s:%x:%x:%08x" % (self.tag, pc, ret, u32(self.addr)))
        return False


def arm(w):
    if not w:
        return "none", 0
    pc, ret = w[-1]
    for lo, hi, name in FUNCS:
        if lo <= pc < hi:
            return BSPHERE_CALLS.get(ret, name), pc
    return "pc%x" % pc, pc


def on_frame():
    if not mem(u32(CL_INGAME) + 0xC, 1)[0]:
        return
    st["frames"] += 1
    if st["frames"] == RESTART_AT:
        data, size, cur = struct.unpack("<3I", mem(CBUF, 12))
        b = b"map_restart\n"
        assert cur + len(b) < size, "command buffer full"
        inf.write_memory(data + cur, b + b"\0")
        inf.write_memory(CBUF + 8, struct.pack("<I", cur + len(b)))
        OUT.write("# frame %d: map_restart\n" % st["frames"])
        FRAMES.enabled = False


def entered(k):
    def f():
        st["ret"][k] = u32(reg("esp"))
    return f


def at_call():
    esp = reg("esp")
    st.update(tr=reg("edi"), w=[], all=[], s=words(u32(esp), 3), e=words(u32(esp + 8), 3))
    if st["n"] == 0:
        OUT.write("# box %s | %s\n" % (words(reg("eax"), 3), words(u32(esp + 4), 3)))
    st["wps"] = [W(st["tr"], "f")] + ([W(st["tr"] + 4, "n")] if WRITES else [])
    for b in KERNELS:
        b.enabled = True


def at_ret():
    for w in st["wps"]:
        w.delete()
    st["wps"] = []
    for b in KERNELS:
        b.enabled = False
    t = st["tr"]
    st["t"] = "%s %s %08x %s %s" % (
        words(t, 1), words(t + 4, 3), u32(t + 0x28) & 0xFFFFFF, words(t + 0x14, 1), words(t + 0x10, 1))


def at_point():
    name, pc = arm(st["w"])
    OUT.write("b %s %s %s %s %s %x\n" % (name, st["s"], st["e"], st["t"], words(reg("esp") + 8, 3), pc))
    if WRITES:
        OUT.write("# writes %s\n" % " ".join(st["all"]))
    st["n"] += 1
    st["done"] = st["n"] >= N


# displaced stepping would decode the 32-bit code as the 64-bit process's
for c in ("set pagination off", "set confirm off", "set displaced-stepping off"):
    gdb.execute(c)
for sig in ("SIGSEGV", "SIGUSR1", "SIGUSR2", "SIGILL", "SIGBUS", "SIGFPE", "SIGPIPE", "SIGALRM", "SIGIO", "SIGCHLD", "SIGWINCH", "SIGQUIT", "SIGSYS"):
    gdb.execute("handle %s nostop noprint pass" % sig)
inf = gdb.selected_inferior()
KERNELS = [B(EDGE, entered(EDGE), False), B(CORNER, entered(CORNER), False)]
FRAMES = B(FRAME, on_frame)
B(CALL, at_call)
B(RET, at_ret)
B(POINT, at_point)
gdb.execute("continue")
OUT.close()
gdb.execute("detach")
