# film_window.py <game pid> <screenshots dir> <film dir>: the game's window once a frame, as NNNN.ppm,
# while `cl_avidemo` writes its shotNNNN.tga, black under wined3d. A shot comes at the head of a frame,
# when the window still holds the one before: the game is stopped there and its window read.
import os
import signal
import subprocess
import sys
import time

pid, shots, film = int(sys.argv[1]), sys.argv[2], sys.argv[3]
win, n = None, 0
while os.path.exists(f"/proc/{pid}"):
    if not os.path.exists(f"{shots}/shot{n + 1:04d}.tga"):
        time.sleep(0.001)
        continue
    os.kill(pid, signal.SIGSTOP)
    if win is None:
        ids = subprocess.run(["xprop", "-root", "_NET_CLIENT_LIST"], capture_output=True, text=True).stdout
        win = [w for w in ids.replace(",", " ").split() if w.startswith("0x")][-1]
    subprocess.run(["import", "-window", win, f"{film}/{n:04d}.ppm"])
    os.kill(pid, signal.SIGCONT)
    os.remove(f"{shots}/shot{n:04d}.tga")
    n += 1
