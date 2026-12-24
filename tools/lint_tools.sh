#!/usr/bin/env bash
# lint_tools.sh: the scripts under tools/ parse, shellcheck finds no warning in
# the shell ones, and their unit tests pass. A CI step, and one of
# tools/gate.sh's. Without shellcheck it says so and runs the rest; CI fails.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2
status=0
mapfile -t scripts < <(git ls-files 'tools/*.sh' tools/hooks)
if command -v shellcheck > /dev/null; then
	shellcheck -S warning -x "${scripts[@]}" || status=1
elif [[ -n ${CI:-} ]]; then
	echo "lint_tools: no shellcheck" >&2
	status=1
else
	echo "lint_tools: no shellcheck, only parsed the shell scripts"
	for s in "${scripts[@]}"; do bash -n "$s" || status=1; done
fi
python3 -m compileall -q tools || status=1
python3 -m unittest discover -s tools/capture/retail-client || status=1
exit $status
