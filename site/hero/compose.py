#!/usr/bin/env python3
"""Turns a take from record.mjs into the hero media (site/hero/README.md).
    python3 site/hero/compose.py <take-dir> <out-base> [seconds]
writes <out-base>.mp4, <out-base>.webm, <out-base>.vtt, <out-base>-poster.png and <out-base>-still.png.
Each screenshot is held until the next one, with a short cross-fade where the take asks for one;
the timeline is stretched to LENGTH seconds and the end fades back into the first frame, so the
video loops. The .vtt has each scene's caption, which the page shows under the video. Poster and
still are the 201 Created frame."""
import json, os, subprocess, sys
import numpy as np
from PIL import Image

FPS, W, H, LOOPFADE = 30, 1440, 900, 0.6
take, out = sys.argv[1], sys.argv[2]
LENGTH = float(sys.argv[3]) if len(sys.argv) > 3 else 30.0
log = json.load(open(f"{take}/log.json"))
shots, k = log["shots"], LENGTH / log["end"]
times = [s["t"] * k for s in shots]
cache = {}


def img(i):
    if i not in cache:
        if len(cache) > 6:
            cache.pop(next(iter(cache)))
        im = Image.open(f"{take}/{shots[i]['file']}").convert("RGB").resize((W, H), Image.LANCZOS)
        cache[i] = np.asarray(im, dtype=np.float32)
    return cache[i]


def ease(u):
    u = min(1.0, max(0.0, u))
    return u * u * (3 - 2 * u)


def frame(t):
    i = max(j for j, s in enumerate(times) if s <= t + 1e-9)
    a = img(i)
    fade = shots[i]["fade"] * k
    if i > 0 and fade > 0 and t - times[i] < fade:
        a = img(i - 1) * (1 - ease((t - times[i]) / fade)) + a * ease((t - times[i]) / fade)
    if t > LENGTH - LOOPFADE:
        u = ease((t - (LENGTH - LOOPFADE)) / LOOPFADE)
        a = a * (1 - u) + img(0) * u
    return a.clip(0, 255).astype(np.uint8)


def still(name):
    Image.fromarray(frame(log["marks"]["still"] * k + 0.6)).save(f"{out}-{name}.png", optimize=True)


def stamp(t):
    return f"00:{int(t) // 60:02d}:{t % 60:06.3f}"


starts = [s["t"] * k for s in log["scenes"]] + [LENGTH]
with open(f"{out}.vtt", "w") as vtt:
    vtt.write("WEBVTT\n")
    for i, s in enumerate(log["scenes"]):
        vtt.write(f"\n{stamp(starts[i])} --> {stamp(starts[i + 1])}\n{s['caption']}\n")

raw = f"{out}-master.mkv"
ff = subprocess.Popen(["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{H}",
                       "-r", str(FPS), "-i", "-", "-c:v", "ffv1", raw], stdin=subprocess.PIPE)
for n in range(int(LENGTH * FPS)):
    ff.stdin.write(frame(n / FPS).tobytes())
ff.stdin.close()
ff.wait()
subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", raw, "-c:v", "libx264", "-preset", "slow", "-crf", "24",
                "-pix_fmt", "yuv420p", "-movflags", "+faststart", "-an", f"{out}.mp4"], check=True)
subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", raw, "-c:v", "libvpx-vp9", "-b:v", "0", "-crf", "40",
                "-row-mt", "1", "-pix_fmt", "yuv420p", "-an", f"{out}.webm"], check=True)
os.remove(raw)
still("poster")
still("still")
print(out, "done")
