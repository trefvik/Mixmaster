"""Draws the background of the DMG window: the app on the left, Applications on the right.

Run from the repo root: uv run --with pillow python design/dmg.py
Writes src-tauri/dmg/background.tiff, which holds the picture at 1x and 2x so Finder picks the
sharp one on Retina screens. The icon positions must match bundle > macOS > dmg
in src-tauri/tauri.conf.json, where the window is 600 x 340.

Those 340 points include the title bar, and the path bar too when it is turned on in Finder, so
only 280 to 310 of them show the background. The picture is taller than that so it always fills
the window, and the icons with their labels end high enough that the window never scrolls.

Colours, strokes and type are the ones in ui/style.css: the dashed border is the drop area, the
arrow is the accent and the dotted target line, and the corner is the header of the main window.
"""
import math
import os
import shutil
import subprocess
import tempfile
from PIL import Image, ImageDraw, ImageFont

W, H = 600, 320
APP, APPS = (160, 148), (440, 148)
BG, LINE, INK, ACC = "#dedad2", "#cfcabf", "#1c1c1c", "#ff5a1f"
MONO = "/System/Library/Fonts/SFNSMono.ttf"
OUT = "src-tauri/dmg/background.tiff"


def dashed(d, box, r, fill, width, dash, gap):
    """A rounded rectangle drawn as dashes, like `border: 2px dashed`."""
    x0, y0, x1, y1 = box
    pts = []
    def arc(cx, cy, a0):
        for i in range(17):
            a = math.radians(a0 + 90 * i / 16)
            pts.append((cx + r * math.cos(a), cy + r * math.sin(a)))
    arc(x1 - r, y0 + r, -90)
    arc(x1 - r, y1 - r, 0)
    arc(x0 + r, y1 - r, 90)
    arc(x0 + r, y0 + r, 180)
    pts.append(pts[0])
    # Walk the outline and lay down dashes of equal length all the way round.
    segs = list(zip(pts, pts[1:]))
    total = sum(math.dist(a, b) for a, b in segs)
    n = round(total / (dash + gap))
    step = total / n
    on = step * dash / (dash + gap)
    def at(t):
        for a, b in segs:
            l = math.dist(a, b)
            if t <= l:
                return (a[0] + (b[0] - a[0]) * t / l, a[1] + (b[1] - a[1]) * t / l)
            t -= l
        return pts[-1]
    for i in range(n):
        t0 = i * step
        line = [at(t0 + on * j / 6) for j in range(7)]
        d.line(line, fill=fill, width=round(width), joint="curve")


def draw(k):
    s = lambda *v: [round(x * k) for x in v]
    img = Image.new("RGB", s(W, H), BG)
    d = ImageDraw.Draw(img)

    # Header, as in the main window: the two beaters and the word.
    for cx in (34, 54):
        d.ellipse(s(cx - 9, 31 - 9, cx + 9, 31 + 9), outline=ACC, width=round(2.2 * k))
        d.ellipse(s(cx - 3.6, 31 - 3.6, cx + 3.6, 31 + 3.6), outline=ACC, width=round(2.2 * k))
        d.line(s(cx, 22, cx, 25.5), fill=ACC, width=round(2.2 * k))
    font = ImageFont.truetype(MONO, round(11 * k), index=0)
    font.set_variation_by_axes([294, 600])  # semibold, like .word
    x = 74 * k
    for ch in "MIXMASTER":
        d.text((x, 31 * k), ch, font=font, fill=INK, anchor="lm")
        x += d.textlength(ch, font=font) + 3.4 * k

    # Applications gets the dashed border of the drop area in the main window.
    cx, cy = APPS
    dashed(d, s(cx - 92, cy - 80, cx + 92, cy + 110), 18 * k, LINE, 2 * k, 9 * k, 7 * k)

    # The arrow: the dotted target line from the timeline, ending in a chevron.
    y = APP[1]
    x0, x1 = APP[0] + 112, APPS[0] - 112
    r = 2.1
    n = 6
    for i in range(n):
        cx = x0 + (x1 - 10 - x0) * i / (n - 1)
        d.ellipse(s(cx - r, y - r, cx + r, y + r), fill=ACC)
    w = round(3.2 * k)
    d.line(s(x1 - 7, y - 8, x1, y, x1 - 7, y + 8), fill=ACC, width=w, joint="curve")
    for px, py in ((x1 - 7, y - 8), (x1, y), (x1 - 7, y + 8)):
        d.ellipse(s(px - 1.6, py - 1.6, px + 1.6, py + 1.6), fill=ACC)
    return img


def main():
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    # Drawn at 4x and scaled down, like the icon, for smooth edges. Finder wants one TIFF holding
    # both sizes; the PNGs are only the way there.
    big = draw(4)
    with tempfile.TemporaryDirectory() as tmp:
        big.resize((W, H), Image.LANCZOS).save(os.path.join(tmp, "background.png"))
        big.resize((W * 2, H * 2), Image.LANCZOS).save(os.path.join(tmp, "background@2x.png"))
        subprocess.run(["tiffutil", "-cathidpicheck", "background.png", "background@2x.png", "-out", "out.tiff"],
                       cwd=tmp, check=True, capture_output=True)
        shutil.copyfile(os.path.join(tmp, "out.tiff"), OUT)


if __name__ == "__main__":
    main()
