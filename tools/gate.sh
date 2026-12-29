#!/usr/bin/env bash
# gate.sh [area...]: what a branch passes before it merges, assembled from
# docs/dev/testing.md. fmt, the feature check (tools/feature_drift.sh), the
# copied code count (tools/clones.py), the scripts' own checks
# (tools/lint_tools.sh) and both clippys, then the workspace suite once per
# install the environment names, then the ignored gates of each area.
#
# Installs (each optional; absolute paths, docs/dev/testing.md):
#   COD_DIR       CoD1 1.1: the workspace suite runs here, with COD2_DIR
#                 and COD4_DIR, and VCOD_REQUIRE_INSTALL names all three
#   COD_UO_DIR    a stock-only tree with uo/ beside 1.5's main/ (the
#                 stock_tree example links one): the vcod-server suite runs
#                 again here, then the client's, common's and gsc's tests
#                 that uo_tests names, COD2_DIR and COD4_DIR unset (those
#                 tests ran above, and two CoD4 client passes under one
#                 memory cap swap for an hour)
#   COD2_DIR, COD4_DIR
#   With none set the suite runs as CI does: no pak test, no A/B gate.
#
# Areas (the ignored gates, testing.md "Ignored tests"):
#   nav     nav_census at COD_DIR and COD_UO_DIR, nav::memo:: at COD_UO_DIR
#   bots    bots:: at both (not the bas_round tests, free play:
#           testing.md "Bots"); bot_objectives::, bot_vehicles::,
#           bot_scenario_replays and bot_threads:: with its ignored bas test
#           at COD_UO_DIR; cod2::bots:: with COD2_DIR, cod4::bots:: with
#           COD4_DIR, bot_enemy_from:: with both
#   render  tools/render_gate.sh --ignored: the client's tests that draw
#           (needs a Vulkan adapter; LVP_ICD names lavapipe's ICD json to
#           use it); the one on UO's paks with COD_UO_DIR
#   cod2    cod2_gametype_census with COD2_DIR
#   cod4    cod4_every_map_poses_both_teams with COD4_DIR
#
# Env:
#   CARGO_WRAP  a command every cargo run goes through, word split (a
#               memory-capped scope); default none
#   VCOD_BOT_THREADS  the threads of a bots' pass in the tests; default 1,
#               because tests run side by side on every core already
#   DRY=1       print each step's command instead of running it
#   LOG         where cargo's output goes; default a temp file, kept on a
#               failure
#
# A test step passes only when cargo exited 0, with a `test result: ok` line,
# tests run and no FAILED: a build that ran nothing, a skip of an install
# VCOD_REQUIRE_INSTALL names, or a binary that crashed (it prints no result
# line) is not a pass. An area with none of its
# installs set exits 2 before the first build; with some of them set, the
# steps it left out are listed at the end.
# The suite skips the examples without tests (`--lib --bins --tests`):
# clippy's --all-targets already compiles them, and linking them costs a GB.
# The ignored gates run in the dev profile the suite built; --release
# would rebuild the chain for a few seconds a run (testing.md "Ignored
# tests").
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2
read -ra wrap <<< "${CARGO_WRAP:-}"
if [[ ${DRY:-} == 1 ]]; then
	log=/dev/null
else
	log=${LOG:-$(mktemp -t vcod-gate.XXXXXX)}
	: > "$log"
fi
# any <var...>: whether one of them is set.
any() { local v; for v in "$@"; do [[ -n ${!v:-} ]] && return; done; return 1; }
for a in "$@"; do
	needs=
	case $a in
		nav) any COD_DIR COD_UO_DIR || needs="COD_DIR or COD_UO_DIR" ;;
		bots) any COD_DIR COD_UO_DIR COD2_DIR COD4_DIR || needs="COD_DIR, COD_UO_DIR, COD2_DIR or COD4_DIR" ;;
		render) any COD_DIR && any COD2_DIR && any COD4_DIR || needs="COD_DIR, COD2_DIR and COD4_DIR" ;;
		cod2) any COD2_DIR || needs=COD2_DIR ;;
		cod4) any COD4_DIR || needs=COD4_DIR ;;
		*) echo "gate: unknown area $a (nav, bots, render, cod2, cod4)" >&2; exit 2 ;;
	esac
	[[ -z $needs ]] || { echo "gate: area $a needs $needs" >&2; exit 2; }
done
for v in COD_DIR COD_UO_DIR COD2_DIR COD4_DIR; do
	p=${!v:-}
	if [[ -n $p && $p != /* ]]; then
		echo "gate: $v=$p is relative; tests run in their crate's directory" >&2
		exit 2
	fi
done

fail() {
	echo "RED: $1 (log: $log)"
	grep -E "^test .*FAILED|panicked at" "$log" | head -20
	# A crash has no FAILED line: the binary's last test, and how it died.
	awk '/^test /{t = $0} /process didn.t exit successfully/{print "last: " t; print}' "$log"
	exit 1
}

# run <name> <env...> -- <cargo args...>: one cargo step.
run() {
	local name=$1 envs=()
	shift
	while [[ $1 != -- ]]; do envs+=("$1"); shift; done
	shift
	if [[ ${DRY:-} == 1 ]]; then
		echo "$name: env ${envs[*]} ${wrap[*]} cargo $*"
		return 0
	fi
	env VCOD_BOT_THREADS="${VCOD_BOT_THREADS:-1}" "${envs[@]}" "${wrap[@]}" cargo "$@" >> "$log" 2>&1
}

# check <name> <env...> -- <cargo test args...>: a test step held to the
# rule in the header.
check() {
	local name=$1 from st
	[[ ${DRY:-} == 1 ]] && { run "$@"; return; }
	from=$(wc -l < "$log")
	run "$@"
	st=$?
	local results passed
	results=$(tail -n +"$((from + 1))" "$log" | grep "^test result")
	passed=$(echo "$results" | awk '{s += $4} END {print s + 0}')
	if ((st != 0)) || ! grep -q "test result: ok" <<< "$results" \
		|| grep -q FAILED <<< "$results" || ((passed == 0)); then
		fail "$name"
	fi
	echo "$name: $passed passed"
}

# with <var> <check's arguments...>: a check that needs that install.
skipped=()
with() {
	local var=$1
	shift
	if any "$var"; then check "$@"; else skipped+=("$1: skipped, $var unset"); fi
}

# The installs the 1.1 pass holds the suite to.
req=()
[[ -n ${COD_DIR:-} ]] && req+=(cod1 cod11)
[[ -n ${COD2_DIR:-} ]] && req+=(cod2)
[[ -n ${COD4_DIR:-} ]] && req+=(cod4)
require=$(IFS=,; echo "${req[*]}")
base=(VCOD_REQUIRE_INSTALL="$require")

run fmt -- fmt --all --check || fail fmt
if [[ ${DRY:-} == 1 ]]; then
	echo "feature-drift: tools/feature_drift.sh"
	echo "clones: tools/clones.py"
	echo "tools: tools/lint_tools.sh"
else
	tools/feature_drift.sh >> "$log" 2>&1 || fail feature-drift
	tools/clones.py >> "$log" 2>&1 || fail clones
	tools/lint_tools.sh >> "$log" 2>&1 || fail tools
fi
run clippy -- clippy --workspace --all-targets --features vcod/testing -- -D warnings || fail clippy
# The crates with a `testing` feature, built without it as a release is.
run clippy-release -- clippy -p vcod-common -p vcod-cod4 -p vcod-server -p vcod --lib --bins -- -D warnings ||
	fail clippy-release
[[ ${DRY:-} == 1 ]] || echo "fmt, clippy: ok"
check suite "${base[@]}" -- test --workspace --lib --bins --tests --no-fail-fast
uo=(COD_DIR="${COD_UO_DIR:-}" COD2_DIR= COD4_DIR= VCOD_REQUIRE_INSTALL="cod1,uo")
# The other crates' tests on the UO or 1.5 paks, as libtest filters.
# common's ignored_tests_named fails on one these do not reach.
uo_tests=(uo:: play::loopback:: play::replay::)
if [[ -n ${COD_UO_DIR:-} ]]; then
	check "suite (UO)" "${uo[@]}" -- test -p vcod-server --features testing --lib --bins --tests --no-fail-fast
	check "uo_tests" "${uo[@]}" -- \
		test -p vcod -p vcod-common -p vcod-gsc --lib --tests --no-fail-fast -- "${uo_tests[@]}"
fi

srv=(test -p vcod-server --features testing --test server --)
# Each bot and nav test holds a server with its map and nav graph, up to
# 1.2 GB: as many at once as the memory limit of this shell holds, at most 8.
# Under CARGO_WRAP the limit is the wrapper's, and so is the thread count.
bot=("${base[@]}") bot_uo=("${uo[@]}")
if ((${#wrap[@]} == 0)); then
	mb=$(cat "/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup 2>/dev/null)/memory.max" 2>/dev/null)
	if [[ $mb =~ ^[0-9]+$ ]]; then
		mb=$((mb / 1048576))
	else
		mb=$(awk '/^MemTotal/ {print int($2 / 1024)}' /proc/meminfo 2>/dev/null)
	fi
	n=${RUST_TEST_THREADS:-8}
	((n <= 8)) || n=8
	((n <= ${mb:-9600} / 1200)) || n=$((mb < 1200 ? 1 : mb / 1200))
	bot+=(RUST_TEST_THREADS="$n") bot_uo+=(RUST_TEST_THREADS="$n")
fi
for area in "$@"; do
	case $area in
		nav)
			with COD_DIR "nav_census" "${bot[@]}" -- "${srv[@]}" --ignored nav_census::
			with COD_UO_DIR "nav_census (UO)" "${bot_uo[@]}" -- "${srv[@]}" --ignored nav_census::
			with COD_UO_DIR "nav memo (UO)" "${bot_uo[@]}" -- \
				test -p vcod-server --features testing --lib -- --ignored nav::memo::
			;;
		bots)
			with COD_DIR "bots" "${bot[@]}" -- "${srv[@]}" --ignored bots::
			with COD_UO_DIR "bots (UO)" "${bot_uo[@]}" -- "${srv[@]}" --ignored bots:: --skip bas_round
			with COD_UO_DIR "bot_objectives (UO)" "${bot_uo[@]}" -- "${srv[@]}" --ignored bot_objectives::
			with COD_UO_DIR "bot_vehicles (UO)" "${bot_uo[@]}" -- "${srv[@]}" --ignored bot_vehicles::
			with COD_UO_DIR "bot_scenarios (UO)" "${bot_uo[@]}" -- "${srv[@]}" --ignored bot_scenario_replays
			if any COD2_DIR || any COD4_DIR; then
				check "bot_enemy_from" "${bot[@]}" -- "${srv[@]}" --ignored bot_enemy_from::
			else
				skipped+=("bot_enemy_from: skipped, COD2_DIR and COD4_DIR unset")
			fi
			check "bot_threads" "${bot[@]}" -- "${srv[@]}" bot_threads::
			with COD_UO_DIR "bot_threads (UO)" "${bot_uo[@]}" -- "${srv[@]}" --ignored bot_threads::
			with COD2_DIR "cod2 bots" "${bot[@]}" -- \
				test -p vcod-server --features testing --lib -- --ignored cod2::bots::
			with COD4_DIR "cod4 bots" "${bot[@]}" -- \
				test -p vcod-server --features testing --lib -- --ignored cod4::bots::
			;;
		render)
			if [[ ${DRY:-} == 1 ]]; then
				echo "render: env ${base[*]} tools/render_gate.sh --ignored"
			else
				env "${base[@]}" tools/render_gate.sh --ignored >> "$log" 2>&1 || fail render
				grep -E '^(live |cod2 live )?render: ' "$log"
			fi
			lvp=()
			[[ -n ${LVP_ICD:-} ]] && lvp=(VK_DRIVER_FILES="$LVP_ICD" WGPU_BACKEND=vulkan)
			with COD_UO_DIR "render (UO)" "${uo[@]}" VCOD_REQUIRE_GPU=1 "${lvp[@]}" -- \
				test -p vcod --lib -- renderer::pipeline_check::uo::
			;;
		cod2)
			with COD2_DIR "cod2_gametype_census" "${base[@]}" -- \
				test -p vcod-server --features testing --lib -- --ignored cod2_gametype_census
			;;
		cod4)
			with COD4_DIR "cod4 hit boxes" "${base[@]}" -- \
				test -p vcod-server --features testing --lib -- --ignored cod4_every_map_poses_both_teams
			;;
	esac
done
((${#skipped[@]} == 0)) || printf '%s\n' "${skipped[@]}"
[[ ${DRY:-} == 1 ]] && exit 0
echo "ALL GREEN $(git rev-parse --short HEAD)"
[[ -n ${LOG:-} ]] || rm -f "$log"
