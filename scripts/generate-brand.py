"""Abyss brand resources: the logo (SVG, 512 px PNG, seven-size ICO) and the
social preview image for GitHub. Original artwork, drawn from geometry here.

The mark is sound going down: five rounded bars hanging from one line, the
longest in the middle, so together they draw a V into the deep. One colour
(white) on a near-black tile, no gradients or glow, so it stays clean at every
size; the 16 and 24 px icons keep three wider bars so they do not blur.

Run: python scripts/generate-brand.py   (needs numpy and Pillow)
"""
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
DOCS = ROOT / "docs" / "brand"

S = 512  # design space
RADIUS = 112  # corner radius of the tile
TILE = (0x0E, 0x0E, 0x10)
INK = (0xFF, 0xFF, 0xFF)
TOP = 128  # where the bars hang from
# (bar width, gap, heights) for the full mark and for the 16-24 px icons.
BARS = (44, 30, [120, 196, 272, 196, 120])
BARS_SMALL = (76, 44, [150, 272, 150])


def bars(spec):
    """The bars as (x, y, width, height) rectangles in design space."""
    w, gap, heights = spec
    total = len(heights) * w + (len(heights) - 1) * gap
    x = (S - total) / 2
    out = []
    for h in heights:
        out.append((x, TOP, w, h))
        x += w + gap
    return out


def hexc(c):
    return "#%02X%02X%02X" % c


def fmt(v):
    return f"{v:g}"


def svg():
    parts = [
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" role="img" aria-labelledby="title">',
        '<title id="title">Abyss</title>',
        f'<rect width="512" height="512" rx="{RADIUS}" fill="{hexc(TILE)}"/>',
        f'<g fill="{hexc(INK)}">',
    ]
    for x, y, w, h in bars(BARS):
        parts.append(f'<rect x="{fmt(x)}" y="{fmt(y)}" width="{fmt(w)}" height="{fmt(h)}" rx="{fmt(w / 2)}"/>')
    parts.append("</g>")
    parts.append("</svg>")
    return "\n".join(parts) + "\n"


def rounded_box(x, y, bx, by, bw, bh, r, px):
    """Coverage of a rounded rectangle (anti-aliased over `px` design units)."""
    qx = np.clip(x, bx + r, bx + bw - r)
    qy = np.clip(y, by + r, by + bh - r)
    return np.clip((r - np.hypot(x - qx, y - qy)) / px + 0.5, 0, 1)


def raster(n, small=False):
    """The logo as an RGBA image of n x n pixels (drawn 4x larger, then reduced)."""
    big = n * 4
    c = (np.arange(big) + 0.5) * S / big
    x, y = np.meshgrid(c, c)
    px = S / big
    img = np.ones((big, big, 3)) * np.array(TILE, float)
    for bx, by, bw, bh in bars(BARS_SMALL if small else BARS):
        cov = rounded_box(x, y, bx, by, bw, bh, bw / 2, px)
        img = img * (1 - cov[..., None]) + np.array(INK, float) * cov[..., None]
    tile = rounded_box(x, y, 0, 0, S, S, RADIUS, px)
    rgba = np.dstack([img, tile * 255]).round().clip(0, 255).astype(np.uint8)
    return Image.fromarray(rgba, "RGBA").resize((n, n), Image.LANCZOS)


def social(logo):
    """1280 x 640: the logo, the name and what Abyss is, on the tile's black."""
    canvas = Image.new("RGBA", (1280, 640), TILE + (255,))
    canvas.alpha_composite(logo.resize((280, 280), Image.LANCZOS), (110, 180))
    draw = ImageDraw.Draw(canvas)
    fonts = ASSETS / "fonts"
    title = ImageFont.truetype(str(fonts / "Inter-Bold.ttf"), 108)
    body = ImageFont.truetype(str(fonts / "Inter-Medium.ttf"), 30)
    small = ImageFont.truetype(str(fonts / "Inter-SemiBold.ttf"), 24)
    x = 450
    draw.text((x - 4, 196), "Abyss", font=title, fill=INK)
    draw.text((x, 334), "A fast, native music player for Windows.", font=body, fill=(200, 200, 206))
    draw.text((x, 378), "Your TIDAL account and your own files, in Hi-Res.", font=body, fill=(200, 200, 206))
    draw.text((x, 446), "Rust  ·  Bit-perfect  ·  Synced lyrics  ·  Free and open source", font=small, fill=(128, 128, 136))
    # The logo's tile is the canvas colour: frame it with a hairline so it reads as an icon.
    draw.rounded_rectangle([110, 180, 389, 459], radius=round(RADIUS * 280 / S), outline=(44, 44, 50), width=2)
    return canvas.convert("RGB")


def main():
    DOCS.mkdir(parents=True, exist_ok=True)
    (ASSETS / "logo.svg").write_text(svg(), encoding="utf-8")
    logo = raster(512)
    logo.save(ASSETS / "logo.png", optimize=True)
    sizes = [16, 24, 32, 48, 64, 128, 256]
    frames = [raster(s, small=s <= 24) for s in sizes]
    frames[-1].save(ASSETS / "icon.ico", sizes=[(s, s) for s in sizes], append_images=frames[:-1])
    social(logo).save(DOCS / "social-preview.png", optimize=True)
    print("Generated logo.svg, logo.png, icon.ico and docs/brand/social-preview.png")


if __name__ == "__main__":
    main()
