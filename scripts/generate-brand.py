"""Abyss brand resources: the logo (SVG, 512 px PNG, seven-size ICO) and the
social preview image for GitHub. Original artwork, drawn from geometry here.

The mark is a well seen from above: three nested rings, each thicker at the
bottom than at the top (a hole in perspective, or a speaker cone), in flat
tones of Abyss's cyan accent (#33FFEE) that darken with depth. Flat colours,
no gradients or glow, so it stays clean at every size; the 16-32 px icons keep
only the two outer rings.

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
TILE = (0x0A, 0x0F, 0x1A)
# (outer cy, outer r, hole cy, hole r, colour), from the nearest ring inward.
RINGS = [
    (272, 176, 250, 136, (0x33, 0xFF, 0xEE)),
    (246, 112, 230, 84, (0x1F, 0xB4, 0xC4)),
    (224, 62, 213, 44, (0x14, 0x6E, 0x86)),
]
# The 16-32 px icons: two rings, the holes a little smaller so strokes hold.
RINGS_SMALL = [
    (272, 184, 246, 136, (0x33, 0xFF, 0xEE)),
    (240, 98, 222, 60, (0x1F, 0xB4, 0xC4)),
]


def hexc(c):
    return "#%02X%02X%02X" % c


def svg():
    parts = [
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" role="img" aria-labelledby="title">',
        '<title id="title">Abyss</title>',
        f'<rect width="512" height="512" rx="{RADIUS}" fill="{hexc(TILE)}"/>',
    ]
    for ocy, orr, hcy, hr, col in RINGS:
        # Outer circle minus the hole, as one even-odd path.
        d = (
            f"M{256 - orr} {ocy}a{orr} {orr} 0 1 0 {2 * orr} 0a{orr} {orr} 0 1 0 {-2 * orr} 0Z"
            f"M{256 - hr} {hcy}a{hr} {hr} 0 1 0 {2 * hr} 0a{hr} {hr} 0 1 0 {-2 * hr} 0Z"
        )
        parts.append(f'<path fill="{hexc(col)}" fill-rule="evenodd" d="{d}"/>')
    parts.append("</svg>")
    return "\n".join(parts) + "\n"


def coverage(x, y, cx, cy, r, px):
    return np.clip((r - np.hypot(x - cx, y - cy)) / px + 0.5, 0, 1)


def raster(n, small=False):
    """The logo as an RGBA image of n x n pixels (drawn 4x larger, then reduced)."""
    big = n * 4
    c = (np.arange(big) + 0.5) * S / big
    x, y = np.meshgrid(c, c)
    px = S / big
    img = np.ones((big, big, 3)) * np.array(TILE, float)
    for ocy, orr, hcy, hr, col in RINGS_SMALL if small else RINGS:
        cov = coverage(x, y, 256, ocy, orr, px) * (1 - coverage(x, y, 256, hcy, hr, px))
        img = img * (1 - cov[..., None]) + np.array(col, float) * cov[..., None]
    qx = np.clip(x, RADIUS, S - RADIUS)
    qy = np.clip(y, RADIUS, S - RADIUS)
    tile = np.clip((RADIUS - np.hypot(x - qx, y - qy)) / px + 0.5, 0, 1)
    rgba = np.dstack([img, tile * 255]).round().clip(0, 255).astype(np.uint8)
    return Image.fromarray(rgba, "RGBA").resize((n, n), Image.LANCZOS)


def social(logo):
    """1280 x 640: the logo, the name and what Abyss is, on the tile's dark."""
    canvas = Image.new("RGBA", (1280, 640), TILE + (255,))
    canvas.alpha_composite(logo.resize((280, 280), Image.LANCZOS), (110, 180))
    draw = ImageDraw.Draw(canvas)
    fonts = ASSETS / "fonts"
    title = ImageFont.truetype(str(fonts / "Inter-Bold.ttf"), 108)
    body = ImageFont.truetype(str(fonts / "Inter-Medium.ttf"), 30)
    small = ImageFont.truetype(str(fonts / "Inter-SemiBold.ttf"), 24)
    x = 450
    draw.text((x - 4, 196), "Abyss", font=title, fill=(255, 255, 255))
    draw.text((x, 334), "A fast, native music player for Windows.", font=body, fill=(214, 222, 234))
    draw.text((x, 378), "Your TIDAL account and your own files, in Hi-Res.", font=body, fill=(214, 222, 234))
    draw.text((x, 446), "Rust  ·  Bit-perfect  ·  Synced lyrics  ·  Free and open source", font=small, fill=RINGS[0][4])
    return canvas.convert("RGB")


def main():
    DOCS.mkdir(parents=True, exist_ok=True)
    (ASSETS / "logo.svg").write_text(svg(), encoding="utf-8")
    logo = raster(512)
    logo.save(ASSETS / "logo.png", optimize=True)
    sizes = [16, 24, 32, 48, 64, 128, 256]
    frames = [raster(s, small=s <= 32) for s in sizes]
    frames[-1].save(ASSETS / "icon.ico", sizes=[(s, s) for s in sizes], append_images=frames[:-1])
    social(logo).save(DOCS / "social-preview.png", optimize=True)
    print("Generated logo.svg, logo.png, icon.ico and docs/brand/social-preview.png")


if __name__ == "__main__":
    main()
