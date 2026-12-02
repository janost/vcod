# gdb script for the retail CoD1 dedicated servers (1.1d `cod_lnxded`,
# 1.5b `cod_lnxded`, UO 1.51b `coduo_lnxded`): the order of the game module's
# entry points from a script's `setCvar("g_gametype", x)` to the next
# gametype script load, read-only (cod11-map-cycle.md 5.5.2).
#
#   GDB_OUT=<file> PRE_MAP_ARGS='+set probe_scriptgt_mode samestep' \
#       GDB_PY=tools/re/gdb_restart_order.py \
#       tools/run_probe.sh client-probes/probe_scriptgt mp_pavlov
#
# Every break is on a symbol the game module exports, so one script serves
# all three builds. Lines, only between the set and the load:
#   GDB set <name>          trap_Cvar_Set of g_gametype
#   GDB cmd <text>          trap_SendConsoleCommand
#   GDB update              G_UpdateCvars entry
#   GDB frame +<ms>         G_RunFrame entry, wall-clock ms since the last one
#   GDB shutdown / init     G_ShutdownGame / G_InitGame entry
#   GDB load                GScr_LoadGameTypeScript entry; ends the window
import gdb
import os
import struct
import time

OUT = open(os.environ['GDB_OUT'], 'w', buffering=1)
state = {'on': False, 'last': 0.0}


def u32(a):
    return struct.unpack('<I', bytes(gdb.selected_inferior().read_memory(a, 4)))[0]


def cstr(a):
    return gdb.selected_inferior().read_memory(a, 64).tobytes().split(b'\0')[0].decode('latin-1')


def args():
    # `break <sym>` on a module without debug info may land past the prologue.
    pc = int(gdb.parse_and_eval('$pc')) & 0xffffffff
    entry = int(gdb.parse_and_eval('(unsigned)&%s' % gdb.selected_frame().name())) & 0xffffffff
    if pc == entry:
        return (int(gdb.parse_and_eval('$esp')) & 0xffffffff) + 4
    return (int(gdb.parse_and_eval('$ebp')) & 0xffffffff) + 8


class Break(gdb.Breakpoint):
    def __init__(self, sym, tag):
        super().__init__(sym, internal=True)
        self.tag = tag

    def stop(self):
        if self.tag == 'set':
            name = cstr(u32(args()))
            if name.lower() == 'g_gametype':
                state['on'] = True
                OUT.write('GDB set %s %s\n' % (name, cstr(u32(args() + 4))))
            return False
        if self.tag == 'frame':
            now = time.monotonic()
            gap, state['last'] = now - state['last'], now
        if not state['on']:
            return False
        if self.tag == 'cmd':
            OUT.write('GDB cmd %r\n' % cstr(u32(args() + 4)))
        elif self.tag == 'frame':
            OUT.write('GDB frame +%d\n' % (gap * 1000))
        else:
            OUT.write('GDB %s\n' % self.tag)
        if self.tag == 'load':
            state['on'] = False
        return False


gdb.execute('set breakpoint pending on')
gdb.execute('set pagination off')
gdb.execute('handle SIGPIPE nostop noprint pass')
for sym, tag in (('trap_Cvar_Set', 'set'), ('trap_SendConsoleCommand', 'cmd'),
                 ('G_UpdateCvars', 'update'), ('G_RunFrame', 'frame'),
                 ('G_ShutdownGame', 'shutdown'), ('G_InitGame', 'init'),
                 ('GScr_LoadGameTypeScript', 'load')):
    Break(sym, tag)
