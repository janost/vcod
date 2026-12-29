# gdb script for the retail 1.1d, 1.5b and UO 1.51b dedicated servers: what
# `SV_Trace` holds once the world clip returns, before the static models and
# the entities, for every point trace under the bullet mask (a `bulletTrace`,
# whose surfacetype a dedicated server always names "default"). A line, as bits:
# the start, the end, the fraction, the end point, the normal, surfaceFlags.
#
#   GDB_OUT=<file> GDB_PY=tools/re/gdb_worldtrace.py tools/run_probe.sh ...
import gdb, struct, os
# Per COD_VERSION, where the world clip returns to and the trace's offset below ebp.
SITES = {'1.1': (0x809174b, 0x30), '1.5': (0x809a04e, 0x38), 'uo': (0x809b046, 0x38)}
# Without the body bit, which `hitCharacters` adds.
MASK_SHOT = 0x802031
out = open(os.environ['GDB_OUT'], 'w')
def rd(a, n): return bytes(gdb.selected_inferior().read_memory(a, n))
def words(a, n): return struct.unpack('<%dI' % n, rd(a, 4 * n))
class At(gdb.Breakpoint):
    def __init__(self, at, off):
        super().__init__('*0x%x' % at, internal=True)
        self.off = off
    def stop(self):
        e = int(gdb.parse_and_eval('$ebp')) & 0xffffffff
        start, mins, maxs, end = words(e + 0xc, 4)
        if words(e + 0x20, 1)[0] & ~0x2000000 == MASK_SHOT and rd(mins, 12) == rd(maxs, 12) == bytes(12):
            t = words(e - self.off, 8)
            out.write(' '.join('%08x' % w for w in words(start, 3) + words(end, 3) + t) + '\n')
            out.flush()
        return False
At(*SITES[os.environ.get('COD_VERSION') or '1.1'])
