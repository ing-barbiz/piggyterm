"""Draws the piggyterm icon: a pig whose eyes are a terminal prompt.

Run `python assets/icon.py` (needs Pillow) after changing it, to update icon.png and icon.ico.
"""

from pathlib import Path

from PIL import Image, ImageDraw

PINK, SHADE, SNOUT, INK = "#ff9db0", "#e8758e", "#ffc6d0", "#2a1a1f"
SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]


def draw(size):
    """Coordinates are on a 64x64 grid. Small sizes get bolder strokes."""
    scale = 16 if size <= 64 else 8
    n = size * scale
    k = n / 64
    image = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    d = ImageDraw.Draw(image)

    def ellipse(cx, cy, rx, ry, color):
        d.ellipse([(cx - rx) * k, (cy - ry) * k, (cx + rx) * k, (cy + ry) * k], fill=color)

    def line(points, width, color):
        d.line([(x * k, y * k) for x, y in points], fill=color, width=round(width * k), joint="curve")
        for x, y in points:
            ellipse(x, y, width / 2, width / 2, color)

    def rounded(points, radius, color):
        d.polygon([(x * k, y * k) for x, y in points], fill=color)
        line(points + points[:1], radius * 2, color)

    small = size <= 24
    for side in (-1, 1):
        x = lambda v: 32 + side * v
        rounded([(x(24), 8), (x(8), 13), (x(21.5), 27)], 4, PINK)
        if not small:
            rounded([(x(22), 11.5), (x(14.5), 14), (x(21), 21)], 2, SHADE)
    ellipse(32, 36, 28, 25, PINK)
    stroke = 5.5 if small else 4.2
    line([(16, 22.5), (23, 28), (16, 33.5)], stroke, INK)
    line([(40, 33.5), (49, 33.5)], stroke, INK)
    ellipse(32, 46, 13.5, 9.5, SNOUT)
    for side in (-1, 1):
        ellipse(32 + side * 5.2, 46, 2.9 if small else 2.4, 4.2 if small else 3.8, INK)
    return image.resize((size, size), Image.LANCZOS)


if __name__ == "__main__":
    here = Path(__file__).parent
    images = [draw(size) for size in SIZES]
    images[-1].save(here / "icon.png")
    images[-1].save(here / "icon.ico", sizes=[(s, s) for s in SIZES], append_images=images[:-1])
