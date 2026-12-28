#!/usr/bin/env bash
# Shoots one frame of a CoD 1.1 demo in the retail client (under Wine, through
# tools/cod4_wine/run.sh) and in vcod, windowed at the same size, and diffs
# the two TGAs with tools/shot_diff.py, for each spot named. docs/dev/retail.md,
# "Retail screenshot diffs".
#
#   COD_DIR        the 1.1 install (absolute; run.sh reads its paks and exe)
#   COD1_WINE_DIR  run.sh's state (default <repo>/tmp/cod1_wine); its root/ is
#                  also vcod's install for the run, so both read the same paks
#                  and demo and write their shots to root/main/screenshots/
#   MODE           r_mode and the matching vcod window (default "4 800x600")
#   CVARS          more `+set name value` pairs for both clients, e.g.
#                  "r_intensity 1.5" (default none)
#   OUT            where each spot's folder lands (default <repo>/tmp/shot_diff)
#   VCOD           the vcod binary (default <repo>/target/debug/vcod)
#
#   tools/retail_shot_diff.sh [spot | file.dm_1]... [shot_diff.py options...]
#     e.g. COD_DIR=/abs/CoD11 tools/retail_shot_diff.sh harbor_water
# A spot is a demo in crates/common/tests/fixtures/shots/, or carentan_trees,
# the net fixture demo.dm_1; none named runs them all. Both clients hold the
# demo's first frame under cl_freezeDemo 1.
#
# Prints a line a spot: the verdict, the share of blocks off, each shot's mean
# colour (A is retail, B vcod). OUT/<spot>/ gets retail.tga, vcod.tga, side.png
# (retail left, vcod right), diff.png, diff.txt and the logs. Exits 0 when every spot is within the
# threshold, 1 when one is past it, 2 when one has no shot.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
. "$REPO/tools/lib.sh"
[[ -n ${COD_DIR:-} && $COD_DIR == /* ]] || { echo "${0##*/}: COD_DIR must name the 1.1 install, absolute" >&2; exit 2; }
W=${COD1_WINE_DIR:-$REPO/tmp/cod1_wine}
SHOTS=$W/root/main/screenshots
OUT=${OUT:-$REPO/tmp/shot_diff}
VCOD=${VCOD:-$REPO/target/debug/vcod}
FIX=$REPO/crates/common/tests/fixtures
read -r RMODE SIZE <<< "${MODE:-4 800x600}"
read -ra CV <<< "${CVARS:-}"

if [[ ${1:-} == --vcod-inner ]]; then
	# inside in_ns: every spot in vcod on the retail run's root, windowed, so the
	# shot is the framebuffer before the ramp on both sides (cod11-demos.md 10.4)
	shift
	EXECS=()
	for ((i = 0; i + 1 < ${#CV[@]}; i += 2)); do EXECS+=(--exec "set ${CV[i]} ${CV[i + 1]}"); done
	nested_kwin 1024 768 "$OUT/kwin.log"
	export COD_DIR=$W/root XDG_CONFIG_HOME=$XDG_RUNTIME_DIR XDG_DATA_HOME=$XDG_RUNTIME_DIR
	for s; do
		timeout 120 "$VCOD" --window "$SIZE" --no-audio --exec "set r_gamma 1" "${EXECS[@]}" \
			--exec "set cl_freezeDemo 1" --exec "demo $s" \
			--exec-after "20 screenshot shotdiff_vcod" --exec-after "3 quit" > "$OUT/$s/vcod.log" 2>&1
		mv -f "$SHOTS/shotdiff_vcod.tga" "$OUT/$s/vcod.tga" 2> /dev/null
	done
	exit 0
fi

need unshare dbus-run-session kwin_wayland python3
need_built "$VCOD" "cargo build -p vcod --bin vcod"
SPOTS=() DEMO_OF=() TREES=$OUT/carentan_trees.dm_1
mkdir -p "$OUT"
cp "$FIX/net/demo.dm_1" "$TREES" || exit 2
while [[ $# -gt 0 && $1 != -* ]]; do
	case $1 in
	*.dm_1) DEMO_OF+=("$(realpath "$1")") ;;
	carentan_trees) DEMO_OF+=("$TREES") ;;
	*) DEMO_OF+=("$FIX/shots/$1.dm_1") ;;
	esac
	shift
done
[[ ${#DEMO_OF[@]} -gt 0 ]] || DEMO_OF=("$TREES" "$FIX"/shots/*.dm_1)
for d in "${DEMO_OF[@]}"; do
	[[ -f $d ]] || { echo "${0##*/}: no demo $d" >&2; exit 2; }
	SPOTS+=("$(basename "$d" .dm_1)")
done
SETS=()
for ((i = 0; i + 1 < ${#CV[@]}; i += 2)); do SETS+=(+set "${CV[i]}" "${CV[i + 1]}"); done

# retail: a cfg's waits count frames, and the frozen demo keeps drawing them;
# 1000 frames is past the load at retail's 85 fps cap
for i in "${!SPOTS[@]}"; do
	s=${SPOTS[i]}
	rm -rf "${OUT:?}/$s"
	mkdir -p "$OUT/$s"
	# the configs too: both clients archive CVARS there, for the next run to read
	rm -f "$SHOTS/shotdiff_retail.tga" "$SHOTS/shotdiff_vcod.tga" "$W"/root/main/{config,vcod}_mp.cfg
	COD1_WINE_DIR=$W WINE_GAME=cod1 SECS=${SECS:-150} DEMOS=${DEMO_OF[i]} "$HERE/cod4_wine/run.sh" \
		+set r_mode "$RMODE" +set r_gamma 1 "${SETS[@]}" +set cl_freezeDemo 1 +demo "$s" \
		+wait 250 +wait 250 +wait 250 +wait 250 +screenshot shotdiff_retail +wait 50 +quit \
		> "$OUT/$s/retail.log" 2>&1
	cp "$W/run/console_mp.log" "$OUT/$s/retail_console.log" 2> /dev/null
	mv -f "$SHOTS/shotdiff_retail.tga" "$OUT/$s/retail.tga" 2> /dev/null
done
export OUT VCOD COD1_WINE_DIR=$W
(in_ns bash "$0" --vcod-inner "${SPOTS[@]}")

rc=0
for s in "${SPOTS[@]}"; do
	O=$OUT/$s
	for side in retail vcod; do
		[[ -f $O/$side.tga ]] && continue
		echo "$s: no shot from $side ($O/$side.log)"
		rc=2
		continue 2
	done
	# the masks: the spectator HUD, which differs from retail's
	python3 -I "$HERE/shot_diff.py" "$O/retail.tga" "$O/vcod.tga" --out "$O/diff.png" \
		--side "$O/side.png" --mask 270,0,530,70 --mask 280,505,560,600 "$@" > "$O/diff.txt"
	r=$?
	((r > rc)) && rc=$r
	printf '%-18s %s\n' "$s" "$(tail -n 1 "$O/diff.txt")"
done
exit $rc
