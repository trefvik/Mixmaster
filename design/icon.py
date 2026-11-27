"""Draws the Mixmaster icon: a stand mixer whose two beaters are two records being blended."""
import sys
from PIL import Image, ImageDraw

K = 4
N = 1024 * K
BG, INK, ACC = (242, 239, 233, 255), (28, 28, 28, 255), (255, 90, 31, 255)

def s(*v):
    return [x * K for x in v]

img = Image.new("RGBA", (N, N), (0, 0, 0, 0))
d = ImageDraw.Draw(img)
d.rounded_rectangle(s(100, 100, 924, 924), radius=185 * K, fill=BG)
# base and column
d.rounded_rectangle(s(250, 762, 800, 826), radius=32 * K, fill=INK)
d.rounded_rectangle(s(640, 380, 760, 800), radius=40 * K, fill=INK)
# head
d.rounded_rectangle(s(222, 262, 770, 412), radius=75 * K, fill=INK)
d.ellipse(s(672, 309, 728, 365), fill=ACC)
# bowl
d.pieslice(s(232, 500, 600, 776), 0, 180, fill=INK)
# shafts
for x in (348, 484):
    d.rounded_rectangle(s(x - 9, 400, x + 9, 500), radius=9 * K, fill=INK)
# two beaters as two records
for x in (348, 484):
    d.ellipse(s(x - 86, 474, x + 86, 646), outline=ACC, width=20 * K)
for x in (348, 484):
    d.ellipse(s(x - 40, 520, x + 40, 600), outline=ACC, width=8 * K)
    d.ellipse(s(x - 12, 548, x + 12, 572), fill=ACC)
img.resize((1024, 1024), Image.LANCZOS).save(sys.argv[1])
