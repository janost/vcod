#!/usr/bin/env bash
# Shoots one frame of a CoD 1.1 demo in the retail client (under Wine, through
# tools/cod4_wine/run.sh) and in vcod, windowed at the same size, and diffs
# the two TGAs with tools/shot_diff.py. docs/dev/retail.md, "Retail
# screenshot diffs".
#
#   COD_DIR        the 1.1 install (absolute; run.sh reads its paks and exe)
#   COD1_WINE_DIR  run.sh's state (default <repo>/tmp/cod1_wine); its root/ is
#                  also vcod's install for the run, so both read the same paks
#                  and demo and write their shots to root/main/screenshots/
#   DEMO           a .dm_1 (default the retail-server fixture
#                  crates/common/tests/fixtures/net/demo.dm_1); both clients
#                  hold its first frame under cl_freezeDemo 1
#   MODE           r_mode and the matching vcod window (default "4 800x600")
#   CVARS          more `+set name value` pairs for both clients, e.g.
#                  "r_intensity 1.5" (default none)
#   OUT            where the shots and the diff land (default <repo>/tmp/shot_diff)
#   VCOD           the vcod binary (default <repo>/target/debug/vcod)
#
#   tools/retail_shot_diff.sh [shot_diff.py options...]
#     e.g. COD_DIR=/abs/CoD11 tools/retail_shot_diff.sh \
#              --mask 280,505,560,600 --mask 330,0,470,70
# Exits with shot_diff.py's status: 0 within the threshold, 1 past it.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
. "$REPO/tools/lib.sh"
[[ -n ${COD_DIR:-} && $COD_DIR == /* ]] || { echo "${0##*/}: COD_DIR must name the 1.1 install, absolute" >&2; exit 2; }
W=${COD1_WINE_DIR:-$REPO/tmp/cod1_wine}
DEMO=${DEMO:-$REPO/crates/common/tests/fixtures/net/demo.dm_1}
read -r RMODE SIZE <<< "${MODE:-4 800x600}"
OUT=${OUT:-$REPO/tmp/shot_diff}
VCOD=${VCOD:-$REPO/target/debug/vcod}
need_built "$VCOD" "cargo build -p vcod --bin vcod"
[[ -f $DEMO && $DEMO == *.dm_1 ]] || { echo "${0##*/}: DEMO must be a .dm_1" >&2; exit 2; }
DEMO=$(cd "$(dirname "$DEMO")" && pwd)/$(basename "$DEMO")
NAME=$(basename "$DEMO" .dm_1)
SETS=() EXECS=()
read -ra CV <<< "${CVARS:-}"
for ((i = 0; i + 1 < ${#CV[@]}; i += 2)); do
	SETS+=(+set "${CV[i]}" "${CV[i + 1]}")
	EXECS+=(--exec "set ${CV[i]} ${CV[i + 1]}")
done
mkdir -p "$OUT"
SHOTS=$W/root/main/screenshots
rm -f "$SHOTS/shotdiff_retail.tga" "$SHOTS/shotdiff_vcod.tga"

# retail: a cfg's waits count frames, and the frozen demo keeps drawing them;
# 1000 frames is past the load at retail's 85 fps cap
COD1_WINE_DIR=$W WINE_GAME=cod1 SECS=${SECS:-150} DEMOS=$DEMO "$HERE/cod4_wine/run.sh" \
	+set r_mode "$RMODE" +set r_gamma 1 "${SETS[@]}" +set cl_freezeDemo 1 +demo "$NAME" \
	+wait 250 +wait 250 +wait 250 +wait 250 +screenshot shotdiff_retail +wait 50 +quit \
	> "$OUT/retail.log" 2>&1
cp "$W/run/console_mp.log" "$OUT/retail_console.log" 2> /dev/null
[[ -f $SHOTS/shotdiff_retail.tga ]] || { echo "${0##*/}: retail wrote no shot ($OUT/retail_console.log)" >&2; exit 2; }

# vcod on the same root, windowed, so the shot is the framebuffer before the
# ramp on both sides (cod11-demos.md 10.4)
COD_DIR=$W/root "$VCOD" --window "$SIZE" --no-audio --exec "set r_gamma 1" "${EXECS[@]}" \
	--exec "set cl_freezeDemo 1" --exec "demo $NAME" \
	--exec-after "20 screenshot shotdiff_vcod" --exec-after "3 quit" > "$OUT/vcod.log" 2>&1
[[ -f $SHOTS/shotdiff_vcod.tga ]] || { echo "${0##*/}: vcod wrote no shot ($OUT/vcod.log)" >&2; exit 2; }

mv -f "$SHOTS/shotdiff_retail.tga" "$OUT/retail.tga"
mv -f "$SHOTS/shotdiff_vcod.tga" "$OUT/vcod.tga"
echo "retail $OUT/retail.tga, vcod $OUT/vcod.tga"
python3 -I "$HERE/shot_diff.py" "$OUT/retail.tga" "$OUT/vcod.tga" --out "$OUT/diff.png" "$@"
