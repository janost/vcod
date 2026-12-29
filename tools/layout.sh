#!/usr/bin/env bash
# layout.sh [crate|word]: each tracked .rs file under crates/*/src with its line
# count and the first sentence of its `//!` header. A crate's folder name lists
# that crate; another word lists the files whose path or header has it, in any
# case.
set -euo pipefail
cd "$(dirname "$0")/.."
word=${1-}
spec='crates/*/src/*.rs'
if [[ -n $word && -d "crates/$word/src" ]]; then
	spec="crates/$word/src/*.rs"
	word=
fi
mapfile -d '' files < <(git ls-files -z -- "$spec")
WORD=$word awk '
function flush(    s, rest, cut) {
	if (file == "") return
	if (word == "" || index(tolower(file " " header), word)) {
		rest = header
		s = ""
		while (match(rest, /\.( |$)/)) {
			cut = substr(rest, 1, RSTART)
			s = s cut
			rest = substr(rest, RSTART + 1)
			if (cut !~ /(e\.g|i\.e)\.$/) { rest = ""; break }
		}
		sub(/^ +/, "", s)
		if (s == "") s = header
		printf "%s\t%d\t%s\n", file, lines, s
	}
}
BEGIN { word = tolower(ENVIRON["WORD"]) }
FNR == 1 { flush(); file = FILENAME; header = ""; state = 0; port = 0 }
{ lines = FNR }
state < 2 && /^\/\/!/ {
	state = 1
	text = $0
	sub(/^\/\/! ?/, "", text)
	if (text ~ /^Contains routines ported/) port = 1
	if (port) { if (text ~ /See NOTICE\./) port = 0; next }
	# A blank line ends a first paragraph that has no full stop.
	if (text == "") { if (header != "" && header !~ /\./) header = header "."; next }
	header = header == "" ? text : header " " text
	next
}
state == 1 { state = 2 }
END { flush() }
' "${files[@]}"
