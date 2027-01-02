# shellcheck shell=bash
# Sourced by the scripts beside it: preflight checks that name what is
# missing and exit 2, before a run waits on something that will never come.

# need <command...>: each must be on PATH.
need() {
	local t
	for t; do
		command -v "$t" > /dev/null || { echo "${0##*/}: $t not found on PATH" >&2; exit 2; }
	done
}

# need_built <path> <how>: a binary the script runs, and the command that
# builds it.
need_built() {
	[[ -x $1 ]] || { echo "${0##*/}: $1 missing; build it with: $2" >&2; exit 2; }
}

# usage: the script's header comment, to stderr, and exit 2.
usage() {
	sed -n '2,/^set -/{/^#/s/^# \{0,1\}//p}' "$0" >&2
	exit 2
}

# in_ns <command...>: becomes the command, as the init of its own user, net,
# mount and pid namespace. When it ends, or the PID a caller captured is
# killed, every process of the run goes with it; TERM and INT reach its trap.
in_ns() {
	exec unshare -rn --pid --fork --kill-child --mount-proc --forward-signals "$@"
}

# close_names: in the script's own mount namespace, the retail games' server
# names answer 127.0.0.2 and systemd-resolved's socket is gone: without a
# network of its own a lookup still leaves through it (cod4-handshake.md 7).
# A failed mount ends the script.
close_names() {
	local dir
	dir=$(mktemp -d) && mount -t tmpfs tmpfs "$dir" || exit 1
	{
		echo '127.0.0.1 localhost'
		printf '127.0.0.2 %s.activision.com\n' {cod,coduo,cod2,cod4}{master,authorize,update,motd} \
			au2cod{1..5} cod2update{2..5}
		printf '127.0.0.2 %s\n' cod4master.cod4x.ovh cod4update.cod4x.ovh cod4x.ovh raw.githubusercontent.com
	} > "$dir/hosts"
	mount --bind "$dir/hosts" /etc/hosts || exit 1
	# detached, not deleted: a second call cannot mount over a deleted file
	umount -l "$dir" && rmdir "$dir" || exit 1
	[[ ! -d /run/systemd/resolve ]] || mount -t tmpfs tmpfs /run/systemd/resolve || exit 1
}

# nested_kwin <width> <height> <log>: inside in_ns, a virtual KWin that the
# programs started from here on draw into. Its sockets are in a runtime folder
# only this run sees: two runs do not meet, and a killed one leaves none.
nested_kwin() {
	mount -t tmpfs tmpfs /run/user && mkdir -m 700 /run/user/vcod || exit 1
	export XDG_RUNTIME_DIR=/run/user/vcod
	unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
	# KWin saves its outputs in the config folder
	XDG_CONFIG_HOME=$XDG_RUNTIME_DIR dbus-run-session -- kwin_wayland --no-lockscreen --virtual --socket wayland-0 --width "$1" --height "$2" > "$3" 2>&1 &
	for _ in $(seq 200); do
		[[ -S $XDG_RUNTIME_DIR/wayland-0 ]] && break
		sleep 0.1
	done
	export WAYLAND_DISPLAY=wayland-0
}

# own_install <install> <dir>: <dir> made new as a game folder that holds only
# links to <install>'s data files, so whatever vcod saves (settings, stats,
# logs, shots) lands in <dir> and it starts on its defaults. vcod's files
# in the user's own folder go to <dir>/config.
own_install() {
	local src dst=${2:?} f
	src=$(realpath "$1") || exit 2
	rm -rf "$dst"
	mkdir -p "$dst/config" || exit 1
	while IFS= read -r -d '' f; do
		mkdir -p "$dst/$(dirname "$f")"
		ln -s "$(readlink -f "$src/$f")" "$dst/$f"
	done < <(find -L "$src" -type f \( -iname '*.pk3' -o -iname '*.iwd' -o -iname '*.ff' \
		-o -iname '*.bik' -o -iname '*.exe' -o -iname '*.dll' -o -iname localization.txt \) -printf '%P\0')
	# the first for the folder older vcods kept CD keys in
	export XDG_CONFIG_HOME=$dst/config XDG_DATA_HOME=$dst/config
}

# wait_server <host> <port> <pid> <secs> <log>: until the server answers
# getinfo, its map loaded. Ends the script with the log's end when <pid> is
# gone or <secs> are over.
wait_server() {
	python3 -I -c '
import socket, sys, time
host, port, pid, secs = sys.argv[1], int(sys.argv[2]), sys.argv[3], int(sys.argv[4])
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.settimeout(1)
end = time.monotonic() + secs
while time.monotonic() < end:
    try:
        # a zombie still has its /proc entry
        if open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[0] == "Z":
            sys.exit("the server exited")
    except OSError:
        sys.exit("the server exited")
    try:
        s.sendto(b"\xff\xff\xff\xffgetinfo boot", (host, port))
        if b"infoResponse" in s.recv(4096):
            sys.exit(0)
    except OSError:
        pass
    time.sleep(0.2)
sys.exit("the server never answered getinfo")
' "$1" "$2" "$3" "$4" || { tail -n 20 "$5" >&2; exit 1; }
}

# offlan_inner: refuse to run an off-LAN script's inner half outside the
# unshare its outer half starts.
offlan_inner() {
	if grep -qE '^ *0 +0 +4294967295$' /proc/self/uid_map; then
		echo "offlan: the inner half runs only inside its own unshare; unset OFFLAN_INNER" >&2
		exit 1
	fi
}

# offlan_server <binary>: which server this run measures, into $OUT/run.txt.
offlan_server() {
	echo "server: $KIND $1 $(md5sum < "$1" | cut -d' ' -f1)" > "$OUT/run.txt"
}

# offlan_veth: inside the off-LAN scripts' own net namespace, the server's
# side at 203.0.113.1 and a child net namespace at 198.51.100.2 (BPID, the
# pid of the sleep that holds it), joined by a veth pair. Neither address is
# private or shares three octets with the other, so no server sees a LAN.
offlan_veth() {
	ip link set lo up
	unshare -n sleep 3600 & BPID=$!
	sleep 0.5
	ip link add veth0 type veth peer name veth1 netns $BPID
	ip addr add 203.0.113.1/24 dev veth0; ip link set veth0 up
	ip route add 198.51.100.0/24 dev veth0
	nsenter -t $BPID -n sh -c 'ip link set lo up; ip addr add 198.51.100.2/24 dev veth1;
	    ip link set veth1 up; ip route add 203.0.113.0/24 dev veth1'
}
