#!/usr/bin/env bash
# cod4_perf_kit.sh: a self-contained CoD4 frame-time kit for another Linux
# box with a real card. It answers one question: does the CPU's command
# recording (`encode` + `finish`) hold the frame there, or the GPU
# (cod4-client-perf.md 38, 38.1)?
#
#   cod4_perf_kit.sh build <bindir>          release vcod and vcod-server built
#                                            in an ubuntu:22.04 container (podman),
#                                            so they need glibc 2.35, not the host's
#   cod4_perf_kit.sh pack <bindir> <out.tar.gz>
#                                            the kit: the binaries, this script,
#                                            cod4_perf.sh and its helpers, run.sh
#   cod4_perf_kit.sh run <outdir>            on the target box (the kit's run.sh):
#                                            the scenarios, a verdict, <outdir>.tar.gz
#
# build env: RUST (rustup toolchain, default stable), JOBS (cargo -j, default
# 5), IMAGE (default docker.io/library/ubuntu:22.04). It builds a `git archive`
# of HEAD under tmp/perfkit/ and needs network for apt and rustup.
#
# run env: COD4_DIR (the 1.7 install, required), SECS (each scenario's
# measured seconds after the 10 s skip, default 30), SIZE (default
# 1920x1080), SCENARIOS (default "fight fight turn mg60"), PORT (default
# 28970). Each scenario is a `SESSION=1 tools/cod4_perf.sh` run with the
# server on 127.0.0.1:
#   fight  12 bots, dm on mp_crossfire, following a bot (38)
#   turn   the same with the view yawing 180 degrees a second (36)
#   mg60   60 bots, war on mp_carentan, the client on the window MG (44)
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/.." && pwd)

die() { echo "${0##*/}: $*" >&2; exit 2; }

# glibc_floor <binary>: the newest GLIBC_x.y symbol version it needs.
glibc_floor() {
	objdump -T "$1" 2> /dev/null | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1
}

cmd_build() {
	local bin=${1:?bindir}
	command -v podman > /dev/null || die "podman not found"
	local w=$ROOT/tmp/perfkit
	rm -rf "$w/src"
	mkdir -p "$w/src" "$w/cargo" "$w/rustup" "$bin"
	git -C "$ROOT" archive HEAD | tar -x -C "$w/src"
	git -C "$ROOT" rev-parse --short HEAD > "$w/src/VERSION"
	podman run --rm --user 0:0 -v "$w/src:/src" -v "$w/cargo:/cargo" -v "$w/rustup:/rustup" \
		-e CARGO_HOME=/cargo -e RUSTUP_HOME=/rustup -e RUST="${RUST:-stable}" -e JOBS="${JOBS:-5}" \
		-w /src "${IMAGE:-docker.io/library/ubuntu:22.04}" bash -ec '
			export DEBIAN_FRONTEND=noninteractive PATH=/cargo/bin:$PATH
			apt-get update -qq
			apt-get install -y -qq --no-install-recommends ca-certificates curl build-essential pkg-config libasound2-dev > /dev/null
			[ -x /cargo/bin/rustup ] || curl -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal --default-toolchain "$RUST"
			rustup toolchain install --profile minimal "$RUST"
			cargo +"$RUST" build --release -p vcod -p vcod-server -j "$JOBS"' || die "container build failed"
	cp "$w/src/target/release/vcod" "$w/src/target/release/vcod-server" "$w/src/VERSION" "$bin/"
	echo "built $(cat "$bin/VERSION") into $bin: vcod needs $(glibc_floor "$bin/vcod"), vcod-server $(glibc_floor "$bin/vcod-server")"
}

cmd_pack() {
	local bin=${1:?bindir} out=${2:?out.tar.gz}
	[[ -x $bin/vcod && -x $bin/vcod-server ]] || die "$bin holds no vcod and vcod-server"
	local ver; ver=$(cat "$bin/VERSION" 2> /dev/null || git -C "$ROOT" rev-parse --short HEAD)
	local name=vcod-perfkit-$ver s; s=$(mktemp -d)
	local k=$s/$name
	mkdir -p "$k/tools" "$k/target/release"
	cp "$bin/vcod" "$bin/vcod-server" "$k/target/release/"
	cp "$HERE/cod4_perf_kit.sh" "$HERE/cod4_perf.sh" "$HERE/cod4_perf.py" "$HERE/lib.sh" "$k/tools/"
	echo "$ver" > "$k/VERSION"
	printf '#!/usr/bin/env bash\nexec "$(dirname "$0")/tools/cod4_perf_kit.sh" run "$@"\n' > "$k/run.sh"
	chmod +x "$k/run.sh"
	local floor; floor=$(glibc_floor "$k/target/release/vcod")
	cat > "$k/README.txt" << EOF
vcod CoD4 perf kit, build $ver

Needs: Linux x86-64 with glibc ${floor#GLIBC_} or newer, a Vulkan driver for
the card, a desktop session (Wayland or X11), python3, and the CoD4 1.7
install (zone/ and main/). The server runs on 127.0.0.1 only.

Before the run: plug in the power, close other games and browsers, and leave
the machine alone until it ends. A game window opens four times. The runs
take about 5 minutes at the default 30 s each.

Run:

    COD4_DIR=/path/to/CoD4-1.7 ./run.sh results

Then send back results.tar.gz. results/verdict.txt holds the answer.
Env: SECS (default 30), SIZE (default 1920x1080), SCENARIOS (default
"fight fight turn mg60"), PORT (default 28970).
EOF
	tar -czf "$out" -C "$s" "$name"
	rm -rf "$s"
	echo "packed $out ($(du -h "$out" | cut -f1)), needs $floor"
}

# sysinfo <file>: what the numbers ran on.
sysinfo() {
	{
		echo "kit $(cat "$ROOT/VERSION" 2> /dev/null || git -C "$ROOT" rev-parse --short HEAD 2> /dev/null)"
		echo "date $(date -Is)"
		uname -srm
		grep -E '^PRETTY_NAME=' /etc/os-release 2> /dev/null
		grep -m1 'model name' /proc/cpuinfo
		echo "threads $(nproc)"
		grep MemTotal /proc/meminfo
		echo "session ${XDG_SESSION_TYPE:-?} wayland=${WAYLAND_DISPLAY:-} display=${DISPLAY:-} desktop=${XDG_CURRENT_DESKTOP:-}"
		command -v lspci > /dev/null && lspci | grep -iE 'vga|3d|display'
		command -v vulkaninfo > /dev/null && vulkaninfo --summary 2> /dev/null |
			grep -E 'apiVersion|driverName|driverInfo|deviceName|deviceType' | sed 's/^[ \t]*//'
		local f
		while IFS= read -r -d '' f; do
			echo "# saved renderer cvars, ${f#"$COD4_DIR"/}"
			grep -E '^seta? +(r_|sm_|com_maxfps|fx_)' "$f"
		done < <(find "$COD4_DIR" -maxdepth 5 -name vcod_mp.cfg -print0 2> /dev/null)
	} > "$1" 2>&1
}

# verdict <outdir>: one block per scenario from its summary.json.
verdict() {
	python3 -I - "$1" << 'EOF'
import json, os, sys
out = sys.argv[1]
lines = []
for d in sorted(os.listdir(out)):
    p = os.path.join(out, d, "summary.json")
    if not os.path.isfile(p):
        continue
    try:
        s = json.load(open(p))[0]
    except (ValueError, IndexError):
        lines.append(f"{d}: no frames")
        continue
    r = s["rows"]
    g = lambda k, f="mean": r.get(k, {}).get(f, 0.0)
    wall, w50, gpu = g("wall"), g("wall", "p50"), g("gpu.total", "p50")
    rec = g("encode") + g("finish")
    # A CPU cut shortens the median frame until the GPU's median holds it.
    gain = max(0.0, min(rec, w50 - gpu))
    bound = "GPU" if gpu >= 0.9 * w50 else "CPU"
    before = 1000.0 / w50 if w50 else 0.0
    after = 1000.0 / (w50 - gain) if w50 > gain else 0.0
    lines += [
        f"{d}: {s['frames']} frames at {s['size']}, {s['fps']:.0f} fps, wall {wall:.2f} ms (p50 {g('wall', 'p50'):.2f})",
        f"  gpu.total p50 {gpu:.2f} ms, acquire {g('acquire'):.2f}: {bound}-bound",
        f"  encode {g('encode'):.2f} + finish {g('finish'):.2f} = {rec:.2f} ms, {100 * rec / wall if wall else 0:.0f}% of the wall",
        f"  submit {g('submit'):.2f}, bodies {g('bodies'):.2f}, draws {s['counts'].get('draws', 0):.0f}, calls {s['counts'].get('calls', 0):.0f}",
        f"  ceiling of a recording cut: {gain:.2f} ms of the median frame, {before:.0f} -> {after:.0f} fps at most",
    ]
open(os.path.join(out, "verdict.txt"), "w").write("\n".join(lines) + "\n")
print("\n".join(lines))
EOF
}

cmd_run() {
	local out; out=$(realpath -m "${1:?outdir}")
	: "${COD4_DIR:?set COD4_DIR to the CoD4 1.7 install}"
	[[ -d $COD4_DIR/zone ]] || die "$COD4_DIR has no zone/: not a CoD4 install"
	[[ -n ${WAYLAND_DISPLAY:-}${DISPLAY:-} ]] || die "run it from a desktop session (no WAYLAND_DISPLAY or DISPLAY)"
	command -v python3 > /dev/null || die "python3 not found"
	"$ROOT/target/release/vcod-server" --help > /dev/null 2>&1 ||
		die "target/release/vcod-server does not start here (glibc too old? see README.txt)"
	mkdir -p "$out/cfg"
	sysinfo "$out/system.txt"
	# The runs set com_maxfps and r_swapInterval, which the client saves: put
	# every vcod_mp.cfg under the install back at exit.
	cfgs=() cfgdir=$out/cfg # global: the EXIT trap reads them after cmd_run returns
	local f n
	while IFS= read -r -d '' f; do cfgs+=("$f"); done < <(find "$COD4_DIR" -maxdepth 5 -name vcod_mp.cfg -print0 2> /dev/null)
	for n in "${!cfgs[@]}"; do cp -p "${cfgs[$n]}" "$out/cfg/$n.cfg"; done
	restore_cfgs() {
		local n
		for n in "${!cfgs[@]}"; do cp -p "$cfgdir/$n.cfg" "${cfgs[$n]}"; done
	}
	trap restore_cfgs EXIT
	local secs=${SECS:-30} size=${SIZE:-1920x1080} i=0 sc
	for sc in ${SCENARIOS:-fight fight turn mg60}; do
		i=$((i + 1))
		local d=$out/$i-$sc env=() map
		case $sc in
		fight) env=(BOTS=12) map=mp_crossfire ;;
		turn) env=(BOTS=12 TURN=180) map=mp_crossfire ;;
		mg60) env=("MG=-526 1913 215 315 3" BOTS=60) map=mp_carentan ;;
		*) die "unknown scenario $sc (fight, turn, mg60)" ;;
		esac
		echo "== $i $sc on $map, $((secs + 10)) s of play"
		env "${env[@]}" SESSION=1 SIZE="$size" SKIP_SECS=10 BIN="$ROOT/target/release" \
			SERVER_ARGS="--set net_ip=127.0.0.1" \
			"$HERE/cod4_perf.sh" "$d" "$map" $((secs + 10)) > "$d.txt" 2>&1 ||
			die "$i $sc failed: $(tail -n 1 "$d.txt")"
		mv "$d.txt" "$d/summary.txt" 2> /dev/null
		python3 -I "$HERE/cod4_perf.py" --json --skip-secs 10 "$d" > "$d/summary.json" 2> /dev/null
	done
	verdict "$out"
	tar -czf "$out.tar.gz" -C "$(dirname "$out")" "$(basename "$out")"
	echo "send back $out.tar.gz"
}

case ${1:-} in
build | pack | run) c=$1; shift; "cmd_$c" "$@" ;;
*) sed -n '2,/^set -u/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 2 ;;
esac
