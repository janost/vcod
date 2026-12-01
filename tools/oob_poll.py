#!/usr/bin/env python3
"""Polls a local CoD1 server with connectionless packets and prints each reply
when it differs from the last one to the same packet, stamped with the ms
since the start. For watching serverinfo or a cvar move while a probe runs.

    tools/oob_poll.py <port> <secs> <packet>...

Each packet is sent bare after the 0xffffffff header every 250 ms, e.g.
`getstatus` or `rcon <password> cvarlist probe_`. Loopback only.
"""
import socket
import sys
import time

HEADER = b"\xff\xff\xff\xff"


def ask(port, packet):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(0.2)
    s.sendto(HEADER + packet.encode("latin1"), ("127.0.0.1", port))
    out = b""
    try:
        while True:
            d, _ = s.recvfrom(65536)
            out += d[len(HEADER):]
    except socket.timeout:
        pass
    return out.decode("latin1")


def main():
    port, secs, packets = int(sys.argv[1]), float(sys.argv[2]), sys.argv[3:]
    start = time.monotonic()
    last = {}
    while time.monotonic() - start < secs:
        for p in packets:
            reply = ask(port, p)
            if reply and reply != last.get(p):
                last[p] = reply
                ms = int((time.monotonic() - start) * 1000)
                print(f"+{ms} {p.split()[0]}: {reply.rstrip()}", flush=True)
        time.sleep(0.25)


if __name__ == "__main__":
    main()
