#!/usr/bin/env bash
# Plays a vcod-written CoD1 demo in the retail Windows client of its build
# (1.1's or 1.5's CoDMP.exe, UO's CoDUOMP.exe) under tools/cod4_wine/run.sh,
# and reads the verdict off its console log (docs/research/cod11-demos.md 9.4).
#
#   build        1.1 (default), 1.5 or uo: the client, the demo's .dm_<n> and
#                the server's protocol
#   COD_DIR      the install (absolute): vcod-server's data, and the client's
#                paks (1.5: 1.5's main/; uo: main/ and uo/)
#   COD_EXE_DIR  the install holding the client's exe and DLLs (default
#                COD_DIR; run.sh)
#   DEMO         a .dm_<n> to play; unset, the script records one first:
#                vcod-server on mp_carentan (uo: mp_cassino) with 3 bots on
#                127.0.0.1:28971 and a `vcod --net-probe --save-demo` client
#                recording 40 s, both in a net namespace of their own
#   SECS         run.sh's cap on the retail client (default 180)
#
#   tools/cod1_retail_demo.sh [build]
#   DEMO=tmp/x.dm_1 tools/cod1_retail_demo.sh
# Prints the record count, the timedemo line, the cgame's event-leak lines
# counted per event, the WARNING line count and every drop line; exits 1 when
# retail printed no `frames,` line or dropped the demo.
# Work files land in tmp/cod1_retail_demo/<build>/, the client's in run.sh's
# state dir (tmp/cod1_wine/, tmp/cod15_wine/, tmp/coduo_wine/).
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
. "$REPO/tools/lib.sh"
TAG=retaildemo
BUILD=${1:-1.1}
[[ $BUILD == --record-inner ]] && BUILD=$2
case $BUILD in
1.1) WG=cod1 N=1 MAP=mp_carentan MODARG=() STATE=cod1_wine ;;
1.5) WG=cod15 N=2 MAP=mp_carentan MODARG=() STATE=cod15_wine ;;
uo) WG=uo N=3 MAP=mp_cassino MODARG=(--mod-dir uo) STATE=coduo_wine ;;
*) echo "${0##*/}: the build is 1.1, 1.5 or uo" >&2; exit 2 ;;
esac
W=$REPO/tmp/cod1_retail_demo/$BUILD

if [[ ${1:-} == --record-inner ]]; then
	# inside in_ns: loopback only
	ip link set lo up || exit 1
	cd "$REPO" || exit 1
	own_install "$COD_DIR" "$W/sandbox"
	export COD_DIR=$W/sandbox
	target/debug/vcod-server $MAP "${MODARG[@]}" --port 28971 --bots 3 > "$W/server.log" 2>&1 &
	S=$!
	wait_server 127.0.0.1 28971 $S 120 "$W/server.log"
	target/debug/vcod --net-probe 127.0.0.1:28971 "${MODARG[@]}" --probe-team allies --probe-moves \
		--probe-secs 40 --save-demo --capture-tag $TAG > "$W/probe.log" 2>&1
	rc=$?
	kill "$S"
	wait "$S" 2> /dev/null
	exit $rc
fi

[[ -n ${COD_DIR:-} && $COD_DIR == /* ]] || { echo "${0##*/}: COD_DIR must be absolute" >&2; exit 2; }
mkdir -p "$W"
if [[ -z ${DEMO:-} ]]; then
	need unshare ip python3
	need_built "$REPO/target/debug/vcod" "cargo build -p vcod --bins"
	need_built "$REPO/target/debug/vcod-server" "cargo build -p vcod-server --bins"
	F=$REPO/crates/common/tests/fixtures/net
	rm -f "$REPO/tmp/probe-$TAG.dm_$N"
	(in_ns bash "$0" --record-inner "$BUILD") || { echo "${0##*/}: recording failed ($W/probe.log)" >&2; exit 1; }
	# --save-demo also writes a fixture pair; this run keeps neither
	mv -f "$F/gamestate-$TAG.bin" "$F/snapshots-$TAG.bin" "$W/" 2> /dev/null
	mv -f "$REPO/tmp/probe-$TAG.dm_$N" "$W/vcod.dm_$N" || exit 1
	DEMO=$W/vcod.dm_$N
fi
[[ -f $DEMO ]] || { echo "${0##*/}: no demo $DEMO" >&2; exit 2; }
[[ $DEMO == *.dm_$N ]] || { echo "${0##*/}: $BUILD plays a .dm_$N" >&2; exit 2; }
NAME=$(basename "$DEMO" .dm_$N)
DEMO=$(cd "$(dirname "$DEMO")" && pwd)/$NAME.dm_$N

WINE_GAME=$WG COD1_WINE_DIR='' COD15_WINE_DIR='' CODUO_WINE_DIR='' SECS=${SECS:-180} DEMOS=$DEMO "$HERE/cod4_wine/run.sh" \
	+set developer 1 +set timedemo 1 +set nextdemo quit +demo "$NAME" > "$W/wine.log" 2>&1
LOG=$REPO/tmp/$STATE/run/console_mp.log
cp "$LOG" "$W/console_mp.log" 2> /dev/null || { echo "${0##*/}: no console log ($W/wine.log)" >&2; exit 1; }
LOG=$W/console_mp.log

# a record is two longs and its bytes; the trailer is two -1 longs
python3 -I -c '
import struct, sys
d = open(sys.argv[1], "rb").read()
o = n = 0
while o + 8 <= len(d):
    seq, ln = struct.unpack_from("<ii", d, o)
    if ln < 0:
        break
    o += 8 + ln
    n += 1
print(f"{n} records")' "$DEMO"
grep -E 'frames, .* seconds' "$LOG"
# the cgame's line for an event of the single-client list on another
# client's entity (cod11-events-and-fx.md 2.1), counted per event
grep -oE 'Event [A-Z_0-9]+ just for client' "$LOG" | sort | uniq -c |
	sed 's/$/ N was sent to other clients/'
echo "$(grep -c 'WARNING' "$LOG") WARNING lines"
grep -E 'ERROR|Demo file was truncated|CL_ParseServerMessage|demoMsglen' "$LOG" && exit 1
grep -qE 'frames, .* seconds' "$LOG" || { echo "${0##*/}: no timedemo line ($LOG)" >&2; exit 1; }
