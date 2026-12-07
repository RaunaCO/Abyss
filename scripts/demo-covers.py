"""Abstract demo artwork for screenshots (README, design reviews): original
images drawn here, so no record label's cover art ends up in the repository.

    python scripts/demo-covers.py <out-dir>

Writes 16 JPEG files named like the artwork cache (`<n>.img`); point
`ABYSS_COVERS` at the folder when running `page_shots`.
"""
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageFilter

PALETTES = [
    ((0xF2, 0x6B, 0x3A), (0x7A, 0x1F, 0x5C), (0xFF, 0xD1, 0x66)),  # sunset
    ((0x0B, 0x3D, 0x4F), (0x16, 0x8A, 0x8F), (0xC9, 0xF2, 0xE7)),  # lagoon
    ((0x23, 0x1A, 0x5C), (0x5B, 0x3F, 0xD9), (0xF0, 0x9E, 0xFF)),  # violet night
    ((0xE9, 0xE4, 0xD4), (0x8E, 0xB8, 0x9C), (0x2F, 0x4F, 0x3A)),  # sage
    ((0x14, 0x14, 0x18), (0xC2, 0x1F, 0x3A), (0xF5, 0xF1, 0xE8)),  # red on black
    ((0xF7, 0xC5, 0x48), (0xE0, 0x6C, 0x2B), (0x3B, 0x1E, 0x12)),  # amber
    ((0x0E, 0x1E, 0x3A), (0x2D, 0x6C, 0xDF), (0x9A, 0xD1, 0xFF)),  # ocean blue
    ((0xF4, 0xD6, 0xD6), (0xD9, 0x6C, 0x8C), (0x4A, 0x23, 0x3C)),  # blush
    ((0x1B, 0x26, 0x1E), (0x5F, 0x8F, 0x4E), (0xE3, 0xE8, 0x9A)),  # forest
    ((0x2A, 0x2A, 0x2E), (0x8A, 0x8D, 0x96), (0xF2, 0xF2, 0xF0)),  # greyscale
    ((0x3D, 0x0C, 0x45), (0xE0, 0x3E, 0x8B), (0xFF, 0xB3, 0x47)),  # neon
    ((0xD9, 0xE8, 0xF2), (0x6F, 0x9F, 0xC8), (0x1D, 0x35, 0x57)),  # winter
    ((0x26, 0x13, 0x0C), (0x9C, 0x4A, 0x22), (0xE8, 0xC0, 0x8B)),  # coffee
    ((0x05, 0x2E, 0x2B), (0x00, 0xB3, 0x9A), (0xFF, 0xF4, 0xC2)),  # mint
    ((0x41, 0x12, 0x12), (0xB8, 0x32, 0x27), (0xF2, 0x84, 0x4B)),  # ember
    ((0x1E, 0x1B, 0x3A), (0x7C, 0x6F, 0xB0), (0xE6, 0xDF, 0xF5)),  # lavender
]

N = 640


def cover(i, palette):
    rng = np.random.default_rng(1000 + i)
    a, b, c = (np.array(p, float) for p in palette)
    yy, xx = np.mgrid[0:N, 0:N] / N
    angle = rng.uniform(0, np.pi)
    t = np.clip((np.cos(angle) * xx + np.sin(angle) * yy), 0, 1)[..., None]
    img = a * (1 - t) + b * t
    style = i % 4
    if style == 0:  # soft orbs
        for _ in range(3):
            cx, cy, r = rng.uniform(0.2, 0.8), rng.uniform(0.2, 0.8), rng.uniform(0.15, 0.35)
            m = np.clip(1 - np.hypot(xx - cx, yy - cy) / r, 0, 1)[..., None] ** 1.5
            img = img * (1 - m) + c * m
    elif style == 1:  # horizon bands
        for k in range(5):
            y0 = 0.35 + k * 0.11
            m = ((yy > y0) & (yy < y0 + 0.05))[..., None].astype(float) * (0.85 - k * 0.12)
            img = img * (1 - m) + c * m
    elif style == 2:  # a sun over a plane
        m = (np.hypot(xx - 0.5, yy - 0.46) < 0.24)[..., None].astype(float)
        img = img * (1 - m) + c * m
        m2 = (yy > 0.62)[..., None].astype(float) * 0.9
        img = img * (1 - m2) + a * m2
    else:  # concentric rings
        d = np.hypot(xx - rng.uniform(0.3, 0.7), yy - rng.uniform(0.3, 0.7))
        m = ((np.sin(d * 38) > 0.55) & (d < 0.45))[..., None].astype(float) * 0.9
        img = img * (1 - m) + c * m
    out = Image.fromarray(img.clip(0, 255).astype(np.uint8), "RGB").filter(ImageFilter.GaussianBlur(1.2))
    grain = rng.normal(0, 6, (N, N, 1))
    out = Image.fromarray((np.asarray(out, float) + grain).clip(0, 255).astype(np.uint8), "RGB")
    return out


def main():
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    for i, p in enumerate(PALETTES):
        cover(i, p).save(out / f"{i:02d}.img", "JPEG", quality=90)
    print(f"wrote {len(PALETTES)} covers to {out}")


if __name__ == "__main__":
    main()
