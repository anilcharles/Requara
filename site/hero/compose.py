#!/usr/bin/env python3
"""Turns a take from record.mjs into the hero media (site/hero/README.md).
    python3 site/hero/compose.py <take-dir> <out-base> [seconds]
writes <out-base>.mp4, <out-base>.webm, <out-base>.vtt, <out-base>-poster.png and <out-base>-still.png.
Each screenshot is held until the next one, with a short cross-fade where the take asks for one;
the timeline is stretched to the given seconds (30) and the end fades back into the first frame, so
the video loops. The mouse pointer is drawn here, from the moves and clicks in the take. The .vtt has
each scene's caption, which the page shows under the video. Poster and still are the 201 Created frame.
    python3 site/hero/compose.py <take-dir> <out-base> [seconds] --readme
writes only <out-base>.webp, the same film for the repository's README (docs/screenshots/demo-*): an
animated WebP, which GitHub plays, at 1920x1200 so that it stays sharp on high-density screens."""
import json, subprocess, sys
from functools import lru_cache
from PIL import Image, ImageDraw

FPS, W, H, LOOPFADE = 30, 1440, 900, 0.6
args = [a for a in sys.argv[1:] if a != "--readme"]
README = len(args) < len(sys.argv) - 1
S = 4 / 3 if README else 1  # pixels written per page pixel (the take's screenshots have 2)
if README:
    FPS = 12
take, out = args[0], args[1]
LENGTH = float(args[2]) if len(args) > 2 else 30.0
log = json.load(open(f"{take}/log.json"))
shots, k = log["shots"], LENGTH / log["end"]
times = [s["t"] * k for s in shots]
RIPPLE = 0.45  # seconds a click's ring takes to spread and fade


def px(v):
    return round(v * S)


@lru_cache(maxsize=6)
def img(i):
    return Image.open(f"{take}/{shots[i]['file']}").convert("RGB").resize((px(W), px(H)), Image.LANCZOS)


def ease(u):
    u = min(1.0, max(0.0, u))
    return u * u * (3 - 2 * u)


@lru_cache(maxsize=2)
def arrow(pressed):
    """The pointer, its tip at (4, 4): a dark arrow with a white edge, a little smaller while pressed."""
    size, s = (1.7 if pressed else 1.95), 4
    shape = [(0, 0), (0, 17), (4, 13.2), (6.6, 19.2), (9.2, 18.1), (6.7, 12.2), (12, 12.2)]
    pts = [((4 + x * size) * s, (4 + y * size) * s) for x, y in shape]
    im = Image.new("RGBA", (40 * s, 52 * s), (255, 255, 255, 0))
    d = ImageDraw.Draw(im)
    d.line(pts + pts[:2], fill="white", width=int(3.6 * s), joint="curve")
    d.polygon(pts, fill=(17, 17, 17, 255))
    return im.resize((px(40), px(52)), Image.LANCZOS)


@lru_cache(maxsize=32)
def ring(step):
    """A click's ring, step of 15."""
    u, s = step / 15, 4
    r, a = 8 + 24 * (1 - (1 - u) ** 2), 1 - u
    im = Image.new("RGBA", (72 * s, 72 * s), (76, 141, 255, 0))
    box = [(36 - r) * s, (36 - r) * s, (36 + r) * s, (36 + r) * s]
    ImageDraw.Draw(im).ellipse(box, fill=(76, 141, 255, int(90 * a)), outline=(76, 141, 255, int(255 * a)), width=3 * s)
    return im.resize((px(72), px(72)), Image.LANCZOS)


def pointer(t):
    """Where the pointer is at t, and how long ago it clicked there (None: it hasn't)."""
    x, y, since = W * 0.62, H * 0.72, None
    for m in log["pointer"]:
        t0, move = m["t"] * k, m["move"] * k
        if t < t0:
            break
        u = ease((t - t0) / move)
        x, y = x + (m["x"] - x) * u, y + (m["y"] - y) * u
        since = t - t0 - move if t >= t0 + move else None
    return round(x), round(y), since


def screen(t):
    """The app at t, as (key, picture): frames with the same key are the same."""
    i = max(j for j, s in enumerate(times) if s <= t + 1e-9)
    fade = shots[i]["fade"] * k
    if i > 0 and fade > 0 and t - times[i] < fade:
        return None, Image.blend(img(i - 1), img(i), ease((t - times[i]) / fade))
    return i, img(i)


def frame(t):
    key, a = screen(t)
    x, y, since = pointer(t)
    step = int(since / RIPPLE * 15) if since is not None and since < RIPPLE else None
    if t > LENGTH - LOOPFADE:
        key, a = None, Image.blend(a, img(0), ease((t - (LENGTH - LOOPFADE)) / LOOPFADE))
    pressed = since is not None and since < 0.14

    def draw():
        f = a.copy()
        if step is not None:
            f.paste(ring(step), (px(x - 36), px(y - 36)), ring(step))
        f.paste(arrow(pressed), (px(x - 4), px(y - 4)), arrow(pressed))
        return f

    return (key, x, y, step, pressed) if key is not None else None, draw


def still(name):
    frame(log["marks"]["still"] * k + 0.4)[1]().save(f"{out}-{name}.png", optimize=True)


def stamp(t):
    return f"00:{int(t) // 60:02d}:{t % 60:06.3f}"


def readme():
    """The same film as an animated WebP. Pillow writes it, not ffmpeg: it can keep a frame of flat
    UI lossless (allow_mixed), where ffmpeg's lossy frames leave ghosts of the screen before."""
    pictures, counts, last = [], [], None
    for n in range(round(LENGTH * FPS)):
        key, draw = frame(n / FPS)
        if key is not None and key == last:
            counts[-1] += 1
        else:
            pictures.append(draw())
            counts.append(1)
        last = key
    ends = [round(sum(counts[:i + 1]) * 1000 / FPS) for i in range(len(counts))]
    pictures[0].save(f"{out}.webp", save_all=True, append_images=pictures[1:], loop=0, quality=90, method=4,
                     allow_mixed=True, duration=[e - s for s, e in zip([0] + ends, ends)])


def video():
    ff = subprocess.Popen(["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{H}", "-r", str(FPS), "-i", "-",
                           "-c:v", "libx264", "-preset", "slow", "-crf", "24", "-pix_fmt", "yuv420p", "-movflags", "+faststart", "-an", f"{out}.mp4",
                           "-c:v", "libvpx-vp9", "-b:v", "0", "-crf", "40", "-row-mt", "1", "-pix_fmt", "yuv420p", "-an", f"{out}.webm"],
                          stdin=subprocess.PIPE)
    last, raw = None, b""
    for n in range(round(LENGTH * FPS)):
        key, draw = frame(n / FPS)
        if key is None or key != last:
            raw = draw().tobytes()
        last = key
        ff.stdin.write(raw)
    ff.stdin.close()
    if ff.wait():
        sys.exit("ffmpeg failed")


if README:
    readme()
else:
    starts = [s["t"] * k for s in log["scenes"]] + [LENGTH]
    with open(f"{out}.vtt", "w") as vtt:
        vtt.write("WEBVTT\n")
        for i, s in enumerate(log["scenes"]):
            vtt.write(f"\n{stamp(starts[i])} --> {stamp(starts[i + 1])}\n{s['caption']}\n")
    video()
    still("poster")
    still("still")
print(out, "done")
