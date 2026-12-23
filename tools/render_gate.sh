#!/usr/bin/env bash
# render_gate.sh: every client test that needs an adapter, red without one.
# In a suite with no adapter each of them passes as skipped. tools/gate.sh's
# render area.
#
# The headless ones run in one process, then the ones that play a live
# session. Each of those holds a loaded map, up to 3.6 GB, and a process
# plays one at a time, so LIVE_JOBS processes share them out. On 16 cores
# four took 92 s; four sessions at once in one process took 166 s.
#
# Env: the installs (docs/dev/testing.md)
#   LVP_ICD     lavapipe's ICD json, to draw on it
#   LIVE_JOBS   the live sessions at once; default 2
#   CARGO_WRAP  a command every cargo run goes through, word split
#
# Prints cargo's output, then a line a step; exits 1 on a red one.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2
read -ra wrap <<< "${CARGO_WRAP:-}"

# The client modules with such tests, as libtest filters. The client's
# every_test_that_draws_is_in_the_render_gate fails on a module missing here.
gpu_tests=(renderer:: cod2_glow:: cod2_light:: cod4_front:: cod4_sunshadow::
	entity_material:: play::cod4_menus::browser:: post:: screen_blend::
	shadows::)
live_tests=(_live:: cod4_audio:: cod4_client:: cod4_vehicles::
	play::cod4_sweep::)

export VCOD_REQUIRE_GPU=1
if [[ -n ${LVP_ICD:-} ]]; then
	export VK_DRIVER_FILES=$LVP_ICD WGPU_BACKEND=vulkan GALLIVM_PERF=nopt LP_NUM_THREADS=2
fi
out=$(mktemp -d -t vcod-render.XXXXXX) || exit 2
trap 'rm -rf "$out"' EXIT

# client_tests <log> <libtest args...>
client_tests() {
	local log=$1
	shift
	"${wrap[@]}" cargo test -p vcod --lib -- "$@" > "$log" 2>&1
}

# verdict <name> <log...>: green when every log ends in an ok result and
# tests ran.
verdict() {
	local name=$1 ok passed
	shift
	cat "$@"
	ok=$(cat "$@" | grep -c "^test result: ok")
	passed=$(cat "$@" | awk '/^test result/ {s += $4} END {print s + 0}')
	if ((ok != $# || passed == 0)); then
		echo "$name: RED"
		exit 1
	fi
	echo "$name: $passed passed"
}

client_tests "$out/headless" "${gpu_tests[@]}" --skip _live::
verdict render "$out/headless"

jobs=${LIVE_JOBS:-2}
client_tests "$out/list" "${live_tests[@]}" --list
mapfile -t names < <(sed -n 's/: test$//p' "$out/list")
# With no name a process would run every test.
if ((${#names[@]} < jobs)); then
	cat "$out/list"
	echo "live render: RED, ${#names[@]} tests listed"
	exit 1
fi
for ((i = 0; i < jobs; i++)); do
	share=()
	for ((k = i; k < ${#names[@]}; k += jobs)); do share+=("${names[k]}"); done
	RUST_TEST_THREADS=1 client_tests "$out/live$i" --exact "${share[@]}" &
done
wait
verdict "live render" "$out"/live*
