#!/usr/bin/env python3
"""Draws assets/icon/icon.png: a stylized bee on a yellow rounded square.

Needs Pillow. Rendered at 4x and scaled down for smooth edges. Run from the
repository root: `python3 scripts/draw-icon.py`.
"""
from PIL import Image, ImageChops, ImageDraw, ImageFilter

SIZE = 4096
DARK = (43, 34, 51)


def gradient(top, bottom):
    column = Image.new("RGB", (1, SIZE))
    for y in range(SIZE):
        t = y / (SIZE - 1)
        column.putpixel((0, y), tuple(round(top[i] + (bottom[i] - top[i]) * t) for i in range(3)))
    return column.resize((SIZE, SIZE))


def mask(draw):
    layer = Image.new("L", (SIZE, SIZE), 0)
    draw(ImageDraw.Draw(layer))
    return layer


def flat(color):
    return Image.new("RGB", (SIZE, SIZE), color)


# The plate: a rounded square with a warm gradient and a soft light on top.
margin, radius = 400, 760
plate = mask(lambda d: d.rounded_rectangle((margin, margin, SIZE - margin, SIZE - margin), radius, fill=255))
icon = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
icon.paste(gradient((255, 216, 96), (247, 168, 36)), (0, 0), plate)
light = mask(lambda d: d.ellipse((0, -1400, SIZE, 1700), fill=60)).filter(ImageFilter.GaussianBlur(420))
icon.paste(flat((255, 246, 210)), (0, 0), ImageChops.multiply(light, plate))

# The bee, drawn level on its own layer, then tilted.
bee = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
cx, cy = SIZE // 2, SIZE // 2 + 220
half_width, half_height = 860, 680


def wing(center, half, angle, alpha):
    x, y = center
    a, b = half
    layer = mask(lambda d: d.ellipse((x - a, y - b, x + a, y + b), fill=alpha))
    return layer.rotate(angle, resample=Image.BICUBIC, center=center)


# Wings first: they rise from behind the back.
for center, half, angle, alpha in (
    ((cx + 420, cy - 700), (560, 300), 38, 240),
    ((cx - 60, cy - 840), (520, 290), 62, 255),
):
    bee.paste(flat((255, 255, 255)), (0, 0), wing(center, half, angle, alpha))

body = mask(lambda d: d.ellipse((cx - half_width, cy - half_height, cx + half_width, cy + half_height), fill=255))
bee.paste(gradient((255, 176, 64), (240, 128, 34)), (0, 0), body)


def stripes(d):
    for left, right in ((cx - 230, cx + 70), (cx + 360, cx + 640)):
        d.rectangle((left, 0, right, SIZE), fill=255)
    # The head: a dark cap on the left end.
    d.rectangle((0, 0, cx - 560, SIZE), fill=255)


bee.paste(flat(DARK), (0, 0), ImageChops.multiply(mask(stripes), body))
# A little volume: light on the back, shade under the belly.
back = mask(lambda d: d.ellipse((cx - 700, cy - 900, cx + 700, cy - 100), fill=55)).filter(ImageFilter.GaussianBlur(140))
bee.paste(flat((255, 255, 255)), (0, 0), ImageChops.multiply(back, body))
belly = mask(lambda d: d.ellipse((cx - 900, cy + 300, cx + 900, cy + 1300), fill=60)).filter(ImageFilter.GaussianBlur(160))
bee.paste(flat((90, 40, 20)), (0, 0), ImageChops.multiply(belly, body))
bee = bee.rotate(24, resample=Image.BICUBIC, center=(SIZE // 2, SIZE // 2))

# The bee's shadow on the plate.
shadow = bee.split()[3].point(lambda alpha: alpha * 0.3).filter(ImageFilter.GaussianBlur(80))
shadow = ImageChops.offset(shadow, 0, 120)
icon.paste(flat((160, 90, 0)), (0, 0), ImageChops.multiply(shadow, plate))
icon.alpha_composite(bee)
icon.resize((1024, 1024), Image.LANCZOS).save("assets/icon/icon.png")
