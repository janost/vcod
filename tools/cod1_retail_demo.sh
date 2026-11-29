#!/usr/bin/env bash
# Plays a vcod-written CoD 1.1 demo in the retail Windows client, CoDMP.exe,
# under tools/cod4_wine/run.sh, and reads the verdict off its console log
# (docs/research/cod11-demos.md 9.4).
#
#   COD_DIR  CoD 1.1 install (absolute): vcod-server's data, and CoDMP.exe
#   DEMO     a .dm_1 to play; unset, the script records one first: vcod-server
#            on mp_carentan with 3 bots on 127.0.0.1:28971 and a
#            `vcod --net-probe --save-demo` client recording 40 s, both in a
#            net namespace of their own
#   SECS     run.sh's cap on the retail client (default 180)
#
#   tools/cod1_retail_demo.sh
#   DEMO=tmp/x.dm_1 tools/cod1_retail_demo.sh
# Prints the timedemo line, the record count and every drop or event-leak
# line; exits 1 when retail printed no `frames,` line or dropped the demo.
# Work files land in tmp/cod1_retail_demo/, the client's in tmp/cod1_wine/.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
. "$REPO/tools/lib.sh"
W=$REPO/tmp/cod1_retail_demo
TAG=retaildemo

if [[ ${1:-} == --record-inner ]]; then
	# inside `unshare -rn`: loopback only
	ip link set lo up || exit 1
	cd "$REPO" || exit 1
	target/debug/vcod-server mp_carentan --port 28971 --bots 3 > "$W/server.log" 2>&1 &
	S=$!
	sleep 8
	target/debug/vcod --net-probe 127.0.0.1:28971 --probe-team allies --probe-slope \
		--probe-secs 40 --save-demo --capture-tag $TAG > "$W/probe.log" 2>&1
	rc=$?
	kill "$S"
	wait "$S" 2> /dev/null
	exit $rc
fi

[[ -n ${COD_DIR:-} && $COD_DIR == /* ]] || { echo "${0##*/}: COD_DIR must be absolute" >&2; exit 2; }
mkdir -p "$W"
if [[ -z ${DEMO:-} ]]; then
	need unshare ip
	need_built "$REPO/target/debug/vcod" "cargo build -p vcod --bins"
	need_built "$REPO/target/debug/vcod-server" "cargo build -p vcod-server --bins"
	F=$REPO/crates/common/tests/fixtures/net
	rm -f "$REPO/tmp/probe-$TAG.dm_1"
	unshare -rn "$0" --record-inner || { echo "${0##*/}: recording failed ($W/probe.log)" >&2; exit 1; }
	# --save-demo also writes a fixture pair; this run keeps neither
	mv -f "$F/gamestate-$TAG.bin" "$F/snapshots-$TAG.bin" "$W/" 2> /dev/null
	mv -f "$REPO/tmp/probe-$TAG.dm_1" "$W/vcod.dm_1" || exit 1
	DEMO=$W/vcod.dm_1
fi
[[ -f $DEMO ]] || { echo "${0##*/}: no demo $DEMO" >&2; exit 2; }
NAME=$(basename "$DEMO" .dm_1)
DEMO=$(cd "$(dirname "$DEMO")" && pwd)/$NAME.dm_1

WINE_GAME=cod1 SECS=${SECS:-180} DEMOS=$DEMO "$HERE/cod4_wine/run.sh" \
	+set developer 1 +set timedemo 1 +set nextdemo quit +demo "$NAME" > "$W/wine.log" 2>&1
LOG=$REPO/tmp/cod1_wine/run/console_mp.log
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
leaks=$(grep -c 'just for client' "$LOG")
((leaks)) && echo "$leaks lines: Event ... just for client N was sent to other clients"
grep -E 'ERROR|Demo file was truncated|CL_ParseServerMessage|demoMsglen' "$LOG" && exit 1
grep -qE 'frames, .* seconds' "$LOG" || { echo "${0##*/}: no timedemo line ($LOG)" >&2; exit 1; }
