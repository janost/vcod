#!/usr/bin/env bash
# Shoots one frame of a CoD1, UO, CoD2 or CoD4 demo in the retail client of its build (under
# Wine, through tools/cod4_wine/run.sh) and in vcod, windowed at the same size,
# and diffs the two TGAs with tools/shot_diff.py, for each spot named.
# docs/dev/retail.md, "Retail screenshot diffs".
#
#   COD_DIR        the build's paks (absolute): the 1.1 install, 1.5's main/, or
#                  UO's uo/ beside it. cod2: COD2_DIR, the 1.3 install;
#                  cod4: COD4_DIR, the 1.7 install
#   COD_EXE_DIR    the install with the client's exe and DLLs (default COD_DIR)
#   COD1_WINE_DIR  run.sh's state (1.5: COD15_WINE_DIR, uo: CODUO_WINE_DIR,
#                  cod2: COD2_WINE_DIR, cod4: COD4_WINE_DIR; default
#                  <repo>/tmp/{cod1,cod15,coduo,cod2,cod4}_wine). Its root/ is
#                  also vcod's install for the run, so both read the same paks
#                  and demo and write their shots to the same screenshots/
#   MODE           r_mode and the matching vcod window (default "4 800x600",
#                  cod2 and cod4 "800x600 800x600")
#   CVARS          more `+set name value` pairs for both clients, e.g.
#                  "r_intensity 1.5" (default none)
#   OUT            where each spot's folder lands (default
#                  <repo>/tmp/shot_diff/<build>)
#   RETAIL         a folder with retail.tga files of an earlier run on this state, as
#                  <spot>.tga: a spot with one starts no Wine (default none; not for film)
#   VCOD           the vcod binary (default <repo>/target/debug/vcod)
#
#   tools/retail_shot_diff.sh [1.1|1.5|uo|cod2|cod4] [fp] [spot | demo file]... [shot_diff.py options...]
#   tools/retail_shot_diff.sh cod2 film [spot | demo file]...
#     e.g. COD_DIR=/abs/CoD11 tools/retail_shot_diff.sh harbor_water
# A spot is a demo of the build (.dm_1, .dm_2, .dm_3) in
# crates/common/tests/fixtures/shots/, for cod2 (.dm_1) in
# crates/cod2/tests/fixtures/shots/, for cod4 (.dm_1) in
# crates/cod4/tests/fixtures/shots/, or on 1.1 carentan_trees, the net fixture
# demo.dm_1; none named runs them all. CoD2's spectator HUD is masked. With fp the
# spots are a playing client's, in shots/fp/. Both clients hold the demo's first frame
# under cl_freezeDemo 1; CoD4's fp is the 25th picture of a cl_avidemo 20 run. On
# CoD4 neither draws its effects, which start at random, nor the spectator's HUD.
#
# film plays the demos whole, a picture every 50 ms, into OUT/<spot>/{retail,vcod}/NNNN.png,
# and diffs nothing. vcod's film starts a picture early or late now and then.
#
# Prints a line a spot: the verdict, the share of blocks off, each shot's mean
# colour (A is retail, B vcod). OUT/<spot>/ gets retail.tga, vcod.tga, side.png
# (retail left, vcod right), diff.png, diff.txt and the logs. Exits 0 when every
# spot is within the threshold, 1 when one is past it, 2 when one has no shot.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
. "$REPO/tools/lib.sh"
BUILD=1.1
[[ ${1:-} == 1.[15] || ${1:-} == uo || ${1:-} == cod[24] ]] && { BUILD=$1; shift; }
SRC=${COD_DIR:-} FIX=$REPO/crates/common/tests/fixtures
MASKS=()
case $BUILD in
1.1) WG=cod1 N=1 STATE=COD1_WINE_DIR G=main GARGS=() ;;
1.5) WG=cod15 N=2 STATE=COD15_WINE_DIR G=main GARGS=() ;;
uo) WG=uo N=3 STATE=CODUO_WINE_DIR G=uo GARGS=(--game uo) ;;
cod2)
	WG=cod2 N=1 STATE=COD2_WINE_DIR G=main GARGS=(--game cod2)
	SRC=${COD2_DIR:-} FIX=$REPO/crates/cod2/tests/fixtures MODE=${MODE:-800x600 800x600}
	MASKS=(--mask "0,0,110,40" --mask "280,500,560,600")
	;;
cod4)
	WG=cod4 N=1 STATE=COD4_WINE_DIR G=main GARGS=(--game cod4)
	SRC=${COD4_DIR:-} FIX=$REPO/crates/cod4/tests/fixtures MODE=${MODE:-800x600 800x600}
	MASKS=() FPSHOT=25
	# fp keeps the HUD; the inner run has it from the outer one
	export VCOD_SCENE_ONLY=${VCOD_SCENE_ONLY:-1}
	;;
esac
# first person: a playing client's demos, with the whole HUD
SHOTDIR=$FIX/shots
[[ ${1:-} == fp ]] && { shift; SHOTDIR=$FIX/shots/fp MASKS=(); [[ $BUILD == cod4 ]] && VCOD_SCENE_ONLY=hud; }
[[ $BUILD == cod2 && ${1:-} == film ]] && { shift; export FILM=1 SECS=${SECS:-600}; }
[[ $SRC == /* ]] || { echo "${0##*/}: COD_DIR (cod2: COD2_DIR, cod4: COD4_DIR) must name the build's paks, absolute" >&2; exit 2; }
W=${!STATE:-$REPO/tmp/$([[ $BUILD == uo ]] && echo coduo || echo $WG)_wine}
export "$STATE=$W"
SHOTS=$W/root/$G/screenshots
OUT=${OUT:-$REPO/tmp/shot_diff/$BUILD}
VCOD=${VCOD:-$REPO/target/debug/vcod}
read -r RMODE SIZE <<< "${MODE:-4 800x600}"
read -ra CV <<< "${CVARS:-}"

# film <side> <picture>...: a film run's pictures of spot $s, moved to its folder
film() {
	local side=$1 f n
	shift
	mkdir -p "$OUT/$s/$side"
	for f; do n=${f##*/} n=${n#shot} && magick "$f" -crop "$SIZE+0+0" +repage "$OUT/$s/$side/${n%.*}.png"; done
	rm -f "$@"
}

if [[ ${1:-} == --vcod-inner ]]; then
	# inside in_ns: every spot in vcod on the retail run's root, windowed, so the
	# shot is the framebuffer before the ramp on both sides (cod11-demos.md 10.4)
	shift
	EXECS=()
	for ((i = 0; i + 1 < ${#CV[@]}; i += 2)); do EXECS+=(--exec "set ${CV[i]} ${CV[i + 1]}"); done
	nested_kwin 1024 768 "$OUT/kwin.log"
	export COD_DIR=$W/root XDG_CONFIG_HOME=$XDG_RUNTIME_DIR XDG_DATA_HOME=$XDG_RUNTIME_DIR
	for s; do
		hold=(--exec "set cl_freezeDemo 1" --exec "demo $s" --exec-after "20 screenshot shotdiff_vcod" --exec-after "3 quit")
		shot=shotdiff_vcod
		# vcod's picture n - 2 has the moment of retail's n
		[[ ${VCOD_SCENE_ONLY:-} == hud ]] && {
			hold=(--exec "set cl_avidemo 20" --exec "set nextdemo quit" --exec "demo $s") shot=$(printf shot%04d $((FPSHOT - 2)))
			rm -f "$SHOTS"/shot[0-9]*.tga
		}
		[[ ${FILM:-} ]] && {
			hold=(--exec "set cl_avidemo 20" --exec "set nextdemo quit" --exec "demo $s")
			rm -f "$SHOTS"/shot[0-9]*.tga
		}
		timeout "$([[ ${FILM:-} ]] && echo "$SECS" || echo 120)" "$VCOD" "${GARGS[@]}" --window "$SIZE" --no-audio --exec "set r_gamma 1" "${EXECS[@]}" \
			"${hold[@]}" > "$OUT/$s/vcod.log" 2>&1
		mv -f "$SHOTS/$shot.tga" "$OUT/$s/vcod.tga" 2> /dev/null
		[[ ${FILM:-} ]] && film vcod "$SHOTS"/shot[0-9]*.tga
	done
	exit 0
fi

need unshare dbus-run-session kwin_wayland python3
[[ $BUILD == cod[24] ]] && need magick import xprop
need_built "$VCOD" "cargo build -p vcod --bin vcod"
SPOTS=() DEMO_OF=() STOCK=("$SHOTDIR"/*.dm_"$N")
mkdir -p "$OUT" "$SHOTS"
if [[ $BUILD == 1.1 && $SHOTDIR == "$FIX/shots" ]]; then
	TREES=$OUT/carentan_trees.dm_1
	cp "$FIX/net/demo.dm_1" "$TREES" || exit 2
	STOCK=("$TREES" "${STOCK[@]}")
fi
while [[ $# -gt 0 && $1 != -* ]]; do
	case $1 in
	*.dm_$N) DEMO_OF+=("$(realpath "$1")") ;;
	carentan_trees) DEMO_OF+=("${TREES:-carentan_trees (1.1 only)}") ;;
	*) DEMO_OF+=("$SHOTDIR/$1.dm_$N") ;;
	esac
	shift
done
[[ ${#DEMO_OF[@]} -gt 0 ]] || DEMO_OF=("${STOCK[@]}")
for d in "${DEMO_OF[@]}"; do
	[[ -f $d ]] || { echo "${0##*/}: no demo $d" >&2; exit 2; }
	SPOTS+=("$(basename "$d" .dm_$N)")
done
SETS=()
for ((i = 0; i + 1 < ${#CV[@]}; i += 2)); do SETS+=(+set "${CV[i]}" "${CV[i + 1]}"); done

# retail_shot <spot> <demo>: a cfg's waits count frames, and the frozen demo keeps
# drawing them; 1000 frames is past the load at CoD1's 85 fps cap. CoD2 draws from its
# first wait on.
retail_shot() {
	local run=("$HERE/cod4_wine/run.sh" +set r_mode "$RMODE" +set r_gamma 1)
	export WINE_GAME=$WG SECS=${SECS:-150} DEMOS=$2
	case $BUILD in
	cod2)
		# wined3d gives the client's own screenshot a black front buffer, so its log line only
		# says when to grab the window. The sets are what configure_mp.csv gives a current card;
		# Wine's GTX 470 matches its GeForce 4 row.
		run+=(+set r_aaSamples 1 +set r_glow 1 +set r_zFeather 1 +set r_distortion 1 +set sc_enable 1 "${SETS[@]}")
		if [[ ${FILM:-} ]]; then
			rm -f "$SHOTS"/shot[0-9]*.tga
			"${run[@]}" +set com_maxfps 30 +set nextdemo quit +set cl_avidemo 20 +demo "$1"
			film retail "$W"/run/film/*.ppm
			return
		fi
		UNTIL='Wrote screenshots/shotdiff_retail' SHOTS=1 "${run[@]}" +set cl_freezeDemo 1 +demo "$1" \
			+wait 250 +screenshot shotdiff_retail
		;;
	cod4)
		# 1.7's waits run out during the load, so its first frame's log line is the mark. The
		# pointers are fx_draw's and, for a spectator, cg_draw2D's.
		local off=110ceac
		[[ $VCOD_SCENE_ONLY == hud ]] || off+=' 74a8bc'
		# a held first frame of a player's demo shows retail's
		# "Connection Interrupted", so the demo runs, 50 ms a picture
		if [[ $VCOD_SCENE_ONLY == hud ]]; then
			UNTIL='dvar set cl_ingame 1' SETTLE=${SETTLE:-40} DVARS_OFF=$off SECS=300 \
				"${run[@]}" +set r_aaSamples 1 "${SETS[@]}" +set cl_timeout 1800 \
				+set cl_connectTimeout 1800 +set cl_avidemo 20 +demo "$1"
			mv -f "$W/root/mods/vcodprobe/screenshots/$(printf shot%04d "$FPSHOT").tga" "$SHOTS/shotdiff_retail.tga"
			return
		fi
		UNTIL='dvar set cl_ingame 1' SETTLE=${SETTLE:-40} SHOTS=1 DVARS_OFF=$off SECS=300 \
			"${run[@]}" +set r_aaSamples 1 "${SETS[@]}" +set cl_timeout 1800 \
			+set cl_connectTimeout 1800 +set cl_freezeDemo 1 +demo "$1"
		;;
	*)
		# UO's first start under Wine picks r_picmip 1, half the texture size
		"${run[@]}" +set r_picmip 0 +set r_picmip2 0 "${SETS[@]}" +set cl_freezeDemo 1 +demo "$1" \
			+wait 250 +wait 250 +wait 250 +wait 250 +screenshot shotdiff_retail +wait 50 +quit
		return
		;;
	esac
	rm -f "$SHOTS/shotdiff_retail.tga"
	magick "$W/run/shots/window-0.png" -crop "$SIZE+0+0" +repage -type TrueColor -compress none \
		"$SHOTS/shotdiff_retail.tga"
}
for i in "${!SPOTS[@]}"; do
	s=${SPOTS[i]}
	rm -rf "${OUT:?}/$s"
	mkdir -p "$OUT/$s"
	# the configs too: both clients archive CVARS there, for the next run to read
	rm -f "$SHOTS/shotdiff_retail.tga" "$SHOTS/shotdiff_vcod.tga" "$W/root/$G"/{config,uoconfig,vcod}_mp.cfg \
		"$W/root/$G/players/vcod/config_mp.cfg" "$W/root/players/profiles/vcod"/{config,vcod}_mp.cfg
	# run.sh copies the demo for retail only, on CoD4 into a mod folder
	mkdir -p "$W/root/$G/demos" && cp "${DEMO_OF[i]}" "$W/root/$G/demos/"
	[[ -n ${RETAIL:-} ]] && cp "$RETAIL/$s.tga" "$OUT/$s/retail.tga" 2> /dev/null && continue
	retail_shot "$s" "${DEMO_OF[i]}" > "$OUT/$s/retail.log" 2>&1
	cp "$W/run/console_mp.log" "$OUT/$s/retail_console.log" 2> /dev/null
	mv -f "$SHOTS/shotdiff_retail.tga" "$OUT/$s/retail.tga" 2> /dev/null
done
export OUT VCOD
(in_ns bash "$0" "$BUILD" --vcod-inner "${SPOTS[@]}")

rc=0
for s in "${SPOTS[@]}"; do
	O=$OUT/$s
	[[ ${FILM:-} ]] && { echo "$O: $(ls "$O/retail" | wc -l) pictures of retail, $(ls "$O/vcod" | wc -l) of vcod"; continue; }
	for side in retail vcod; do
		[[ -f $O/$side.tga ]] && continue
		echo "$s: no shot from $side ($O/$side.log)"
		rc=2
		continue 2
	done
	python3 -I "$HERE/shot_diff.py" "$O/retail.tga" "$O/vcod.tga" --out "$O/diff.png" \
		--side "$O/side.png" "${MASKS[@]}" "$@" > "$O/diff.txt"
	r=$?
	((r > rc)) && rc=$r
	printf '%-18s %s\n' "$s" "$(tail -n 1 "$O/diff.txt")"
done
exit $rc
