# gdb python for cod4_lnxded 1.7, the `body_passed_poses` probe's driver
# (cod4-collision.md 3.4.1.7): it holds a test client's stance and logs the
# box the passed traces meet it as.
#
# - A `logPrint` (the builtin's call at 0x80bd227) of `PROBE body stance
#   <stand|crouch|prone>` sets the stance; from then on every test client's
#   cmd (`SV_BotUserMove` 0x81753f6, its `SV_ClientThink` call at 0x8175460)
#   holds that stance's button (prone 0x100, crouch 0x200) and no other, with
#   no move, so pmove takes the stance as it would a player's.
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
st = {"stance": None, "boxes": {}}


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
    s = mem(u32(reg("esp")), 64).split(b"\0")[0].decode("latin-1")
    if s.startswith("PROBE body stance "):
        st["stance"] = s.split()[3]


def at_bot_cmd():
    if st["stance"] is None:
        return
    cmd = u32(reg("esp") + 4)
    inf.write_memory(cmd + 4, struct.pack("<I", BUTTONS[st["stance"]]))
    inf.write_memory(cmd + 0x16, b"\0\0")  # forward and right moves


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


gdb.execute("set pagination off")
gdb.execute("set confirm off")
gdb.execute("handle SIGPIPE nostop noprint pass")
gdb.execute("starti")
inf = gdb.selected_inferior()
B(0x80BD227, at_log)
B(0x8175460, at_bot_cmd)
B(0x817D9B5, at_temp_box)
gdb.execute("continue")
