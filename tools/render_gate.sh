#!/usr/bin/env bash
# render_gate.sh [--ignored]: every client test that needs an adapter, red without one
# and without the installs. In a suite with no adapter each of them passes as
# skipped. tools/gate.sh's render area.
#
# The headless ones run in one process, then the ones that play a live
# session. Each of those holds a loaded map, up to 3.6 GB, and a process
# plays one at a time, so LIVE_JOBS processes share them out. On 16 cores
# four took 92 s; four sessions at once in one process took 166 s.
# --ignored adds the CoD2 sessions (play::cod2_soak::cod2_live_).
#
# Env: COD_DIR, COD2_DIR, COD4_DIR (docs/dev/testing.md); set
#   VCOD_REQUIRE_INSTALL to run with fewer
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
gpu_tests=(renderer:: cod2_glow:: cod2_light:: cod4_front:: cod4_light_tests::
	cod4_sunshadow:: entity_material:: online_frame:: play::cod2::restart_tests::
	play::cod4_menus::browser::
	post:: screen_blend:: shadows::)
live_tests=(_live:: cod4_audio:: cod4_client:: cod4_vehicles::
	play::cod4_sweep::)

export VCOD_REQUIRE_GPU=1
# Without its install a test returns early as passed. Set but empty, it
# requires none.
export VCOD_REQUIRE_INSTALL=${VCOD_REQUIRE_INSTALL-cod1,cod2,cod4}
if [[ -n ${LVP_ICD:-} ]]; then
	export VK_DRIVER_FILES=$LVP_ICD WGPU_BACKEND=vulkan GALLIVM_PERF=nopt LP_NUM_THREADS=2
fi
out=$(mktemp -d -t vcod-render.XXXXXX) || exit 2
pids=()
trap 'rm -rf "$out"' EXIT
# Each live job is a process group of its own, which Ctrl-C does not reach.
trap 'for p in "${pids[@]}"; do kill -TERM -- "-$p" 2>/dev/null; done; exit 130' INT TERM

# client_tests <log> <libtest args...>
client_tests() {
	local log=$1
	shift
	"${wrap[@]}" cargo test -p vcod --lib -- "$@" > "$log" 2>&1
}

# verdict <name> <status> <log...>: green when cargo exited 0, every log has
# an ok result and tests ran. A binary can print its ok line and then die.
verdict() {
	local name=$1 status=$2 ok passed
	shift 2
	cat "$@"
	ok=$(cat "$@" | grep -c "^test result: ok")
	passed=$(cat "$@" | awk '/^test result/ {s += $4} END {print s + 0}')
	if ((status != 0 || ok != $# || passed == 0)); then
		echo "$name: RED (exit $status, $passed passed)"
		exit 1
	fi
	echo "$name: $passed passed"
}

client_tests "$out/list" "${gpu_tests[@]}" "${live_tests[@]}" --list
status=$?
sed -n 's/: test$//p' "$out/list" > "$out/names"
for w in "${gpu_tests[@]}" "${live_tests[@]}"; do
	if ((status != 0)) || ! grep -qF -- "$w" "$out/names"; then
		cat "$out/list"
		echo "render: RED (listing the tests exits $status, none in $w)"
		exit 1
	fi
done

client_tests "$out/headless" "${gpu_tests[@]}" --skip _live::
verdict render $? "$out/headless"

mapfile -t names < <(printf '%s\n' "${live_tests[@]}" | grep -F -f - "$out/names")
jobs=${LIVE_JOBS:-2}
((jobs <= ${#names[@]})) || jobs=${#names[@]}
set -m
for ((i = 0; i < jobs; i++)); do
	share=()
	for ((k = i; k < ${#names[@]}; k += jobs)); do share+=("${names[k]}"); done
	RUST_TEST_THREADS=1 client_tests "$out/live$i" --exact "${share[@]}" &
	pids+=($!)
done
set +m
status=0
for p in "${pids[@]}"; do wait "$p" || status=$?; done
verdict "live render" "$status" "$out"/live*

if [[ ${1:-} == --ignored ]]; then
	client_tests "$out/cod2" --ignored play::cod2_soak::cod2_live_
	verdict "cod2 live render" $? "$out/cod2"
fi
