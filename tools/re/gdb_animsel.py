# gdb script for the retail CoD 1.1d dedicated server, read only: per
# pmove, the weapon going in, the pickup's `ps.weapon` store and each
# continuous selection with the weapon conditions it reads (cod11-movers.md
# 15.8).
#
#   GDB_OUT=<file> gdb -q -batch -ex 'source tools/re/gdb_animsel.py' -ex run \
#       --args <server> ...
#
# tools/run_probe.sh runs the server this way under
# `GDB_PY=tools/re/gdb_animsel.py`. Lines:
#   GDB cmd <serverTime> ps.weapon=<n> cmd.weapon=<n> legs=<n> torso=<n>
#                       PmoveSingle's condition update, the anims the last
#                       cmd left
#   GDB raise <weapon>  the pickup half's `ps.weapon` store (0x37e07)
#   GDB select <movetype> weapons=<bits> class=<n>
#                       BG_AnimScriptAnimation and the two weapon conditions
#                       it reads (`bgs` + 0x9bae4 + client * 0x448)
import gdb
import os
import struct

ANCHOR = 'BG_PlayAnim'
OFF = dict(anchor=0x2c338, conditions=0x2a2ec, select=0x29db0, raise_=0x37e07,
           bgs_conditions=0x9bae4)
OUT = open(os.environ['GDB_OUT'], 'w', buffering=1)
state = {'base': None}


def u32(a):
    return struct.unpack('<I', bytes(gdb.selected_inferior().read_memory(a, 4)))[0]


def u8(a):
    return bytes(gdb.selected_inferior().read_memory(a, 1))[0]


def arg(i):
    return u32((int(gdb.parse_and_eval('$esp')) & 0xffffffff) + 4 + 4 * i)


def s32(v):
    return v - (1 << 32) if v & 0x80000000 else v


class At(gdb.Breakpoint):
    def __init__(self, at, line):
        super().__init__('*0x%x' % at, internal=True)
        self.line = line

    def stop(self):
        OUT.write('GDB %s\n' % self.line())
        return False


def cmd_line():
    # pmove_t: ps at +0, the usercmd at +4 (serverTime, then the weapon
    # byte at +6); ps.weapon at +0xb0.
    pm = arg(0)
    ps = u32(pm)
    return 'cmd %d ps.weapon=%d cmd.weapon=%d legs=%d torso=%d' % (
        s32(u32(pm + 4)), u32(ps + 0xb0), u8(pm + 0xa), u32(ps + 0x70), u32(ps + 0x78))


def select_line():
    ps = arg(0)
    c = state['bgs'] + OFF['bgs_conditions'] + u32(ps + 0xac) * 0x448
    return 'select %d weapons=%08x%08x class=%d' % (s32(arg(2)), u32(c + 4), u32(c), u32(c + 8))


def on_objfile(_ev):
    if state['base'] is not None:
        return
    try:
        a = int(gdb.parse_and_eval('(unsigned int)&%s' % ANCHOR)) & 0xffffffff
    except gdb.error:
        return
    b = a - OFF['anchor']
    state['base'] = b
    state['bgs'] = int(gdb.parse_and_eval('(unsigned int)&bgs')) & 0xffffffff
    At(b + OFF['conditions'], cmd_line)
    At(b + OFF['raise_'], lambda: 'raise %d' % (int(gdb.parse_and_eval('$ebx')) & 0xff))
    At(b + OFF['select'], select_line)


for sig in ('SIGPIPE', 'SIGUSR1', 'SIGUSR2', 'SIGALRM'):
    gdb.execute('handle %s nostop noprint pass' % sig)
gdb.execute('set pagination off')
gdb.events.new_objfile.connect(on_objfile)
