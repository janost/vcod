#!/usr/bin/env bash
# Runs a retail Windows client headless under Wine: CoD4 1.7's iw3mp.exe, or
# with WINE_GAME=cod1 CoD 1.1's CoDMP.exe, cod15 1.5's CoDMP.exe, uo United
# Offensive 1.51's CoDUOMP.exe, cod2 CoD2 1.3's CoD2MP_s.exe. No network (its own net namespace),
# no host display (a KWin --virtual compositor of its own) and no host audio
# (ALSA's null PCM only). docs/dev/retail.md, "The CoD4 Windows client" and
# "The CoD1 Windows clients" and "The CoD2 Windows client".
#
#   WINE_GAME      cod4 (default), cod1, cod15, uo or cod2
#   COD4_DIR       CoD4 1.7 install holding iw3mp.exe, zone/ and main/ (cod4;
#                  required, only ever read)
#   COD2_DIR       cod2: CoD2 1.3 install holding CoD2MP_s.exe and main/iw_*.iwd
#                  (required, only ever read)
#   COD_DIR        cod1: CoD 1.1 install holding CoDMP.exe and main/pak0.pk3;
#                  cod15: the 1.5 main/; uo: 1.5's main/ and UO's uo/ (the
#                  paks; required, only ever read)
#   COD_EXE_DIR    cod1, cod15, uo: the install holding the exe, its DLLs and
#                  main/'s (uo/'s) module DLLs (default COD_DIR), for a paks-only
#                  COD_DIR
#   COD4_WINE_DIR  state (default <repo>/tmp/cod4_wine; cod1: COD1_WINE_DIR,
#                  default <repo>/tmp/cod1_wine; cod15: COD15_WINE_DIR,
#                  <repo>/tmp/cod15_wine; uo: CODUO_WINE_DIR,
#                  <repo>/tmp/coduo_wine; cod2: COD2_WINE_DIR,
#                  <repo>/tmp/cod2_wine): prefix/ the Wine prefix,
#                  made on the first run; root/ the game root the client runs
#                  in, the install's files copied or linked; run/ this run's logs
#   SECS           seconds the client runs before teardown (default 120)
#   GDB_PY         a gdb python script attached to the client once it starts
#                  (tools/re/cod4_*_gdb.py); its end, or the client's exit, ends
#                  the run early
#   UNTIL          ERE: end the run once the console log has a matching line,
#                  SETTLE seconds later (default 0)
#   DVARS_OFF      cod4: addresses that hold a bool dvar's pointer, each cleared
#                  in the client's memory once UNTIL's line is in, for a cheat
#                  dvar in a demo (which turns no cheats on)
#   SHOTS          1: screenshot each window just before teardown into run/
#   FILM           1: the client's window, a picture a frame of a `+set cl_avidemo` run,
#                  into run/film/NNNN.ppm (film_window.py)
#   PROFILE        the player profile (default vcod)
#   PROBE_GSC      a probe gsc run as the listen server's war.gsc, packed into
#                  root/mods/vcodprobe as tools/run_probe_cod4_gsc.sh packs it,
#                  with `+set fs_game mods/vcodprobe` ahead of the args (cod4)
#   DEMOS          cod1, cod15, cod2: demo files copied into root/main/demos/ before
#                  the run; uo: root/uo/demos/
#
#   tools/cod4_wine/run.sh [game args...]
#     e.g. SECS=60 tools/cod4_wine/run.sh +devmap mp_crash
#          WINE_GAME=cod1 DEMOS=tmp/x.dm_1 tools/cod4_wine/run.sh +timedemo 1 +demo x
# The client gets `+set logfile 2 +set r_fullscreen 0` and then the args. Its
# console log lands in run/console_mp.log, the gdb script's in run/gdb.log.
# The client's pid goes to run/pid once it is found.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
WINE_GAME=${WINE_GAME:-cod4}
PROFILE=${PROFILE:-vcod}
# CoD1 and its later builds: GL, paks, the exe apart from them
COD1=
[[ $WINE_GAME == cod1 || $WINE_GAME == cod15 || $WINE_GAME == uo ]] && COD1=1
# GAMEDIR: the dir the client writes (its config, console log and demos) and
# loads its module DLLs from
case $WINE_GAME in
cod4) D=${COD4_WINE_DIR:-$REPO/tmp/cod4_wine} SRC=${COD4_DIR:-} EXE=iw3mp.exe GAMEDIR=main ;;
cod1) D=${COD1_WINE_DIR:-$REPO/tmp/cod1_wine} SRC=${COD_DIR:-} EXE=CoDMP.exe GAMEDIR=main CFG=config_mp.cfg ;;
cod15) D=${COD15_WINE_DIR:-$REPO/tmp/cod15_wine} SRC=${COD_DIR:-} EXE=CoDMP.exe GAMEDIR=main CFG=config_mp.cfg ;;
uo) D=${CODUO_WINE_DIR:-$REPO/tmp/coduo_wine} SRC=${COD_DIR:-} EXE=CoDUOMP.exe GAMEDIR=uo CFG=uoconfig_mp.cfg ;;
cod2) D=${COD2_WINE_DIR:-$REPO/tmp/cod2_wine} SRC=${COD2_DIR:-} EXE=CoD2MP_s.exe GAMEDIR=main CFG=players/$PROFILE/config_mp.cfg ;;
*) echo "${0##*/}: WINE_GAME must be cod4, cod2, cod1, cod15 or uo" >&2; exit 2 ;;
esac
XDIR=$SRC
[[ -n $COD1 ]] && XDIR=${COD_EXE_DIR:-$SRC}
# the marker brings up "Run In Safe Mode?"
MARKER=__${EXE%.exe}
SECS=${SECS:-120}
. "$REPO/tools/lib.sh"

if [[ -z ${COD4_WINE_INNER:-} ]]; then
	need wine wineserver wineboot kwin_wayland dbus-launch unshare
	[[ -n ${GDB_PY:-} ]] && need gdb
	[[ ${SHOTS:-0} == 1 || ${FILM:-0} == 1 ]] && need import xprop
	if [[ $WINE_GAME == cod4 ]]; then
		[[ -n $SRC && -f $SRC/iw3mp.exe && -d $SRC/zone ]] ||
			{ echo "${0##*/}: COD4_DIR must name a CoD4 1.7 install (iw3mp.exe, zone/)" >&2; exit 2; }
	elif [[ $WINE_GAME == cod2 ]]; then
		[[ -n $SRC && -f $SRC/$EXE && -f $SRC/main/iw_00.iwd ]] ||
			{ echo "${0##*/}: COD2_DIR must name a CoD2 1.3 install ($EXE, main/iw_00.iwd)" >&2; exit 2; }
	else
		[[ -n $SRC && -f $SRC/main/pak0.pk3 && ($WINE_GAME != uo || -f $SRC/uo/pakuo00.pk3) ]] ||
			{ echo "${0##*/}: COD_DIR must name the paks (main/pak0.pk3; uo: uo/pakuo00.pk3)" >&2; exit 2; }
		[[ -f $XDIR/$EXE && -d $XDIR/$GAMEDIR ]] ||
			{ echo "${0##*/}: COD_EXE_DIR (default COD_DIR) must hold $EXE and $GAMEDIR/" >&2; exit 2; }
	fi
	[[ -z ${PROBE_GSC:-} || $WINE_GAME == cod4 ]] || { echo "${0##*/}: PROBE_GSC is CoD4 only" >&2; exit 2; }
	[[ $SRC == /* && $XDIR == /* && $D == /* ]] || { echo "${0##*/}: the install and the state dir must be absolute" >&2; exit 2; }
	for f in ${DEMOS:-}; do [[ -f $f ]] || { echo "${0##*/}: no demo $f" >&2; exit 2; }; done
	mkdir -p "$D"
	# -m: the tmpfs mounts below stay inside; -n: no network but a down lo
	exec unshare -rnm env COD4_WINE_INNER=1 "$0" "$@"
fi
grep -qE '^ *0 +0 +4294967295$' /proc/self/uid_map &&
	{ echo "${0##*/}: the inner half runs only inside its own unshare; unset COD4_WINE_INNER" >&2; exit 1; }
close_names
# CoD 1.1 crashes once the MOTD name resolves; with no line for it the lookup fails
hosts=$(grep -v motd /etc/hosts) && echo "$hosts" > /etc/hosts || exit 1

RUN=$D/run
rm -rf "$RUN"
mkdir -p "$RUN" "$D/prefix" "$D/root"
# a private X socket dir and no sound devices: the client sees ALSA's null PCM only
mount -t tmpfs tmpfs /tmp/.X11-unix || exit 1
mount -t tmpfs tmpfs /dev/snd || exit 1
# short: KWin's sockets under it overflow sun_path from a deep worktree
XDG_RUNTIME_DIR=$(mktemp -d /tmp/cod4wine-XXXXXX) || exit 1
export XDG_RUNTIME_DIR
# or KWin saves its virtual output into the user's kwinoutputconfig.json
export XDG_CONFIG_HOME=$XDG_RUNTIME_DIR/config
unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS PULSE_SERVER PIPEWIRE_REMOTE
eval "$(dbus-launch --sh-syntax 2> /dev/null)" || true
export WINEPREFIX=$D/prefix
export WINEDLLOVERRIDES="mscoree,mshtml=;winepulse.drv,wineoss.drv=d"
export ALSA_CONFIG_PATH=$HERE/alsa-null.conf
export WINEDEBUG=${WINEDEBUG:--all}

KPID='' WPID='' GPID=''
# the game's own writes (its console log among them) go to the mod's dir under fs_game
LOGDIR=$D/root/$GAMEDIR
teardown() {
	[[ -n $GPID ]] && kill "$GPID" 2> /dev/null
	wineserver -k 2> /dev/null
	[[ -n $WPID ]] && wait "$WPID" 2> /dev/null
	[[ -n $GPID ]] && wait "$GPID" 2> /dev/null
	[[ -n $KPID ]] && { kill "$KPID" 2> /dev/null; wait "$KPID" 2> /dev/null; }
	[[ -n ${DBUS_SESSION_BUS_PID:-} ]] && kill "$DBUS_SESSION_BUS_PID" 2> /dev/null
	cp "$LOGDIR/console_mp.log" "$RUN/" 2> /dev/null
	rm -rf "$XDG_RUNTIME_DIR"
}
trap teardown EXIT

kwin_wayland --no-lockscreen --virtual --xwayland --socket wayland-cod4wine --width 1024 --height 768 \
	> "$RUN/kwin.log" 2>&1 &
KPID=$!
for _ in $(seq 100); do compgen -G '/tmp/.X11-unix/X*' > /dev/null && break; sleep 0.2; done
X=$(ls /tmp/.X11-unix | head -1)
[[ -n $X ]] || { echo "${0##*/}: KWin brought up no Xwayland (run/kwin.log)" >&2; exit 1; }
export DISPLAY=:${X#X} WAYLAND_DISPLAY=wayland-cod4wine
# CoDMP.exe's log stops after GL_VERSION on Mesa's whole extension list; the 2003
# cut lets it through. Set past KWin's start: KWin 6.8.4 crashes under it.
[[ -n $COD1 ]] && export MESA_EXTENSION_MAX_YEAR=${MESA_EXTENSION_MAX_YEAR:-2003}

if [[ ! -f $WINEPREFIX/system.reg ]]; then
	echo "making the Wine prefix"
	wineboot -i > "$RUN/wineboot.log" 2>&1 || { echo "${0##*/}: wineboot failed (run/wineboot.log)" >&2; exit 1; }
	# `wineserver -w` never returns here: the prefix's explorer stays up
	wineserver -k
fi

# The game root: the executable and its DLLs copied (Wine takes the game's
# directory from the exe's own path), the data linked, everything the game
# writes (main/console_mp.log, players/, the crash marker) local. A ddraw.dll
# is a third-party hook loaded into the client (none of these games ships one).
R=$D/root
for f in "$XDIR"/*.exe "$XDIR"/*.dll "$XDIR"/*.inf "$XDIR"/localization.txt; do
	[[ ${f##*/} == [dD][dD][rR][aA][wW].dll ]] && continue
	[[ -f $f ]] && cp -u "$f" "$R/"
done
for f in zone miles; do [[ -e $XDIR/$f && ! -e $R/$f ]] && ln -s "$XDIR/$f" "$R/$f"; done
mkdir -p "$R/main"
if [[ $WINE_GAME == cod4 ]]; then
	mkdir -p "$R/players/profiles/$PROFILE"
	for f in "$SRC"/main/*.iwd "$SRC"/main/video; do
		[[ -e $R/main/${f##*/} ]] || ln -s "$f" "$R/main/${f##*/}"
	done
	echo -n "$PROFILE" > "$R/players/profiles/active.txt"
	P=$R/players/profiles/$PROFILE/config_mp.cfg
	[[ -f $P ]] || printf 'seta r_fullscreen "0"\nseta r_mode "800x600"\nseta ragdoll_enable "1"\nseta cl_punkbuster "0"\nseta com_introPlayed "1"\n' > "$P"
elif [[ $WINE_GAME == cod2 ]]; then
	for f in "$SRC"/main/iw_*.iwd "$SRC"/main/localized_*.iwd; do
		[[ -e $R/main/${f##*/} ]] || ln -s "$f" "$R/main/${f##*/}"
	done
	P=$R/main/$CFG
	mkdir -p "${P%/*}"
	echo -n "$PROFILE" > "$R/main/players/active.txt"
	# no com_recommendedSet: with it the client asks "Set Optimal Settings?" in a box
	[[ -f $P ]] || printf 'seta r_fullscreen "0"\nseta r_mode "800x600"\n' > "$P"
else
	# the stock paks only, the module DLLs and the key; the config is the run's own
	for g in main uo; do
		[[ $g == uo && $WINE_GAME != uo ]] && continue
		mkdir -p "$R/$g"
		for f in "$SRC"/$g/pak*.pk3 "$SRC"/$g/localized_*.pk3 "$SRC"/$g/uomappack*.pk3; do
			[[ -e $f && ! -e $R/$g/${f##*/} ]] && ln -s "$f" "$R/$g/${f##*/}"
		done
		for f in "$XDIR"/$g/*.dll "$XDIR"/$g/codkey; do [[ -f $f ]] && cp -u "$f" "$R/$g/"; done
	done
	P=$R/$GAMEDIR/$CFG
	[[ -f $P ]] || printf 'seta r_fullscreen "0"\nseta r_mode "4"\nseta name "vcod"\n' > "$P"
fi
MOD=() DEMODIR=$R/$GAMEDIR
# 1.7 opens no loose file under main/: a demo plays from a mod's folder
if [[ $WINE_GAME == cod4 && -n ${PROBE_GSC:-}${DEMOS:-} ]]; then
	M=$R/mods/vcodprobe
	rm -rf "$M"
	mkdir -p "$M"
	MOD=(+set fs_game mods/vcodprobe)
	LOGDIR=$M DEMODIR=$M
fi
for f in ${DEMOS:-}; do mkdir -p "$DEMODIR/demos"; cp "$f" "$DEMODIR/demos/"; done
if [[ -n ${PROBE_GSC:-} ]]; then
	mkdir -p "$M/maps/mp/gametypes"
	awk '/^main\(\)/ { m = 1 } /_callbacksetup::SetupCallbacks/ { next } m && /^\{/ { print "{ level.script = getDvar(\"mapname\");"; m = 0; next } { print }' \
		"$PROBE_GSC" > "$M/maps/mp/gametypes/war.gsc" || exit 1
	(cd "$M" && python3 -I -c 'import sys, zipfile; z = zipfile.ZipFile(sys.argv[1], "w"); z.write(sys.argv[2]); z.close()' \
		z_vcodprobe.iwd maps/mp/gametypes/war.gsc) || exit 1
	rm -r "$M/maps"
fi
rm -f "$R/$MARKER" "$LOGDIR/console_mp.log"

cd "$R" || exit 1
# a token of this run's own, in the environment every process of the run inherits
export COD4_WINE_RUN=$$.$RANDOM$RANDOM
T0=$SECONDS
wine "$EXE" +set logfile 2 +set r_fullscreen 0 "${MOD[@]}" "$@" > "$RUN/wine.out" 2>&1 &
WPID=$! # start.exe, which waits on the game
# the game itself: Wine starts it detached, so find it by name and this run's token
game_pid() {
	local p c
	for p in /proc/[0-9]*; do
		{ read -r c < "$p/comm"; } 2> /dev/null || continue
		[[ ${c,,} == "${EXE,,}" ]] &&
			grep -qaxz "COD4_WINE_RUN=$COD4_WINE_RUN" "$p/environ" 2> /dev/null && echo "${p#/proc/}" && return
	done
}
# until the launcher exits: a loaded machine took over 30 s to start the client
GAME=
while ((SECONDS - T0 < SECS)); do
	GAME=$(game_pid)
	[[ -n $GAME ]] || ! kill -0 "$WPID" 2> /dev/null && break
	sleep 0.2
done
[[ -n $GAME ]] && echo "$GAME" > "$RUN/pid"
echo "$EXE pid ${GAME:-none}, DISPLAY=$DISPLAY"
if [[ -n ${GDB_PY:-} && -n $GAME ]]; then
	# the exe is mapped once its console log opens
	for _ in $(seq 300); do [[ -s $LOGDIR/console_mp.log ]] && break; sleep 0.1; done
	gdb -batch -nx -iex 'set debuginfod enabled off' -p "$GAME" -x "$GDB_PY" > "$RUN/gdb.log" 2>&1 &
	GPID=$!
elif [[ ${FILM:-0} == 1 && -n $GAME ]]; then
	mkdir -p "$RUN/film"
	python3 -I "$HERE/film_window.py" "$GAME" "$R/$GAMEDIR/screenshots" "$RUN/film" &
	GPID=$!
fi
while ((SECONDS - T0 < SECS)); do
	kill -0 "$WPID" 2> /dev/null || break
	[[ -n $GPID ]] && ! kill -0 "$GPID" 2> /dev/null && break
	if [[ -n ${UNTIL:-} ]] && grep -qaE -- "$UNTIL" "$LOGDIR/console_mp.log" 2> /dev/null; then
		# a dvar's current value is at +0xc
		[[ -n ${DVARS_OFF:-} ]] && python3 -I -c '
import sys
with open(f"/proc/{sys.argv[1]}/mem", "r+b", buffering=0) as mem:
    for ptr in sys.argv[2:]:
        mem.seek(int(ptr, 16))
        mem.seek(int.from_bytes(mem.read(4), "little") + 0xC)
        mem.write(b"\0")' "$GAME" $DVARS_OFF
		sleep "${SETTLE:-0}"
		break
	fi
	sleep 0.2
done
if [[ ${SHOTS:-0} == 1 ]]; then
	S=$RUN/shots
	mkdir -p "$S"
	import -window root "$S/root.png" 2> /dev/null
	n=0
	for w in $(xprop -root _NET_CLIENT_LIST | grep -o '0x[0-9a-f]*'); do
		echo "window $w $(xprop -id "$w" WM_NAME 2> /dev/null)"
		import -window "$w" "$S/window-$n.png" 2> /dev/null && n=$((n + 1))
	done
fi
