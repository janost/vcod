#!/usr/bin/env python3
"""Sends rcon commands to a local server, one at a time, and prints each
reply: a `# rcon <command>` line, then the reply's lines as `< <line>`.

    tools/rcon_lines.py <port> <password> '<command>|<command>|...'

A `sleep:<seconds>` item sends nothing and waits, for a command that
reloads the map. Loopback only. For `tools/run_probe_cod2_gsc.sh`'s `RCON`.
"""
import socket
import sys
import time

HEADER = b"\xff\xff\xff\xff"


def rcon(port, pw, cmd):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(0.3)
    s.sendto(HEADER + b"rcon " + pw.encode() + b" " + cmd.encode("latin1"),
             ("127.0.0.1", port))
    out = b""
    try:
        while True:
            d, _ = s.recvfrom(65536)
            out += d[len(HEADER) + len(b"print\n"):]
    except socket.timeout:
        pass
    return out.decode("latin1")


def main():
    port, pw, cmds = int(sys.argv[1]), sys.argv[2], sys.argv[3].split("|")
    for cmd in cmds:
        if cmd.startswith("sleep:"):
            time.sleep(float(cmd[len("sleep:"):]))
            continue
        print(f"# rcon {cmd}")
        for line in rcon(port, pw, cmd).splitlines():
            print(f"< {line}")
        # Spaced past any per-address rcon limit.
        time.sleep(0.6)


main()
