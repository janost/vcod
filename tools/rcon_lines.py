#!/usr/bin/env python3
"""Sends rcon commands to a local server, one at a time, and prints each
reply: a `# rcon <command>` line, then the reply's lines as `< <line>`.

    tools/rcon_lines.py <port> <password> '<command>|<command>|...'

A `sleep:<seconds>` item sends nothing and waits, for a command that
reloads the map. An `oob:<packet>` item sends `<packet>` connectionless
(`oob:getstatus`) and prints it as `# oob <packet>`, then the reply's
lines. Loopback only. For `tools/run_probe_cod2_gsc.sh`'s `RCON`.
"""
import socket
import sys
import time

HEADER = b"\xff\xff\xff\xff"


def ask(port, packet, skip):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(0.3)
    s.sendto(HEADER + packet, ("127.0.0.1", port))
    out = b""
    try:
        while True:
            d, _ = s.recvfrom(65536)
            out += d[len(HEADER) + skip:]
    except socket.timeout:
        pass
    return out.decode("latin1")


def rcon(port, pw, cmd):
    packet = b"rcon " + pw.encode() + b" " + cmd.encode("latin1")
    return ask(port, packet, len(b"print\n"))


def main():
    port, pw, cmds = int(sys.argv[1]), sys.argv[2], sys.argv[3].split("|")
    for cmd in cmds:
        if cmd.startswith("sleep:"):
            time.sleep(float(cmd[len("sleep:"):]))
            continue
        if cmd.startswith("oob:"):
            packet = cmd[len("oob:"):]
            print(f"# oob {packet}")
            reply = ask(port, packet.encode("latin1"), 0)
        else:
            print(f"# rcon {cmd}")
            reply = rcon(port, pw, cmd)
        for line in reply.splitlines():
            print(f"< {line}")
        # Spaced past any per-address rcon limit.
        time.sleep(0.6)


main()
