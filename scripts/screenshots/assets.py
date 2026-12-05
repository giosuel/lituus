#!/usr/bin/env python3
"""Made-up pictures for the screenshots (scripts/screenshots/shoot.sh), drawn here so that nothing
in them belongs to anyone else:
  wallpapers DIR   landscapes in layers (SVG, 2560 × 1600), for the Wallpaper page
  icons DIR        app icons: a coloured square with one of Adwaita's symbolic glyphs, white
Usage: assets.py wallpapers|icons DIR"""
import math
import os
import random
import re
import sys

W, H = 2560, 1600

# Sky from top to horizon, then the hills from far to near; a sun or moon, and where it is.
LANDSCAPES = {
    "dunes": (["#f6d6a8", "#f3b27a"], ["#e9a66b", "#d98a52", "#c06f3e", "#9c5530"], ("#fff4dc", 0.72, 0.30, 90)),
    "alps": (["#a9c9e8", "#e6eef5"], ["#9bb0c6", "#6f8aa6", "#4a6788", "#2e4866"], ("#ffffff", 0.25, 0.22, 70)),
    "lake": (["#2b3a67", "#e28b6f"], ["#5a4a78", "#3f3a63", "#2c2b4f", "#1b1b36"], ("#ffd29c", 0.62, 0.48, 110)),
    "aurora": (["#06121f", "#103b4a"], ["#0e2a36", "#0a202b", "#071820", "#040e14"], ("#e8f6ff", 0.78, 0.18, 36)),
    "forest": (["#cfe3d4", "#f1efe0"], ["#8fb39a", "#5f8c6e", "#3d6a4c", "#244a33"], ("#fffbea", 0.35, 0.30, 80)),
    "coast": (["#7fb7d6", "#f5e6c8"], ["#6f9fb8", "#4f8199", "#38677d", "#234b5c"], ("#fff8e6", 0.55, 0.36, 95)),
}
FOLDERS = {"dunes": "", "alps": "Nature", "lake": "", "aurora": "Nature", "forest": "Nature", "coast": ""}


def ridge(rng, base, amplitude, roughness):
    """A hill line across the picture as an SVG path, closed along the bottom."""
    points, x = [], 0
    phases = [rng.uniform(0, math.tau) for _ in range(4)]
    while x <= W + 40:
        y = base
        for i, p in enumerate(phases):
            f = (i + 1) * roughness
            y += amplitude / (i + 1) * math.sin(x / W * math.tau * f + p)
        points.append((x, y))
        x += 40
    d = f"M 0 {H} L " + " L ".join(f"{x:.0f} {y:.0f}" for x, y in points) + f" L {W} {H} Z"
    return d


def landscape(name):
    sky, hills, (sun, sx, sy, r) = LANDSCAPES[name]
    rng = random.Random(name)
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}">',
           '<defs><linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">',
           f'<stop offset="0" stop-color="{sky[0]}"/><stop offset="0.75" stop-color="{sky[1]}"/></linearGradient>',
           f'<radialGradient id="glow"><stop offset="0" stop-color="{sun}" stop-opacity=".55"/>'
           f'<stop offset="1" stop-color="{sun}" stop-opacity="0"/></radialGradient></defs>',
           f'<rect width="{W}" height="{H}" fill="url(#sky)"/>']
    if name == "aurora":
        for i, colour in enumerate(["#3ddc97", "#5be7c4", "#7a5cff"]):
            y = 380 + i * 90
            out.append(f'<path d="M -100 {y} C 600 {y - 260} 1300 {y + 220} {W + 100} {y - 120}" fill="none" '
                       f'stroke="{colour}" stroke-opacity=".28" stroke-width="{150 - i * 30}" stroke-linecap="round"/>')
        for _ in range(140):
            out.append(f'<circle cx="{rng.uniform(0, W):.0f}" cy="{rng.uniform(0, H * 0.55):.0f}" '
                       f'r="{rng.uniform(1, 3):.1f}" fill="#ffffff" fill-opacity="{rng.uniform(.3, .9):.2f}"/>')
    out.append(f'<circle cx="{W * sx:.0f}" cy="{H * sy:.0f}" r="{r * 4}" fill="url(#glow)"/>')
    out.append(f'<circle cx="{W * sx:.0f}" cy="{H * sy:.0f}" r="{r}" fill="{sun}"/>')
    for i, colour in enumerate(hills):
        base = H * (0.52 + i * 0.11)
        out.append(f'<path d="{ridge(rng, base, 120 - i * 18, 1.2 + i * 0.6)}" fill="{colour}"/>')
    out.append("</svg>")
    return "\n".join(out)


# name: (glyph under /usr/share/icons/Adwaita/symbolic, top colour, bottom colour)
ICONS = {
    "browser": ("legacy/web-browser-symbolic.svg", "#4f8ff7", "#2a5fd0"),
    "terminal": ("legacy/utilities-terminal-symbolic.svg", "#3a3f47", "#1e2126"),
    "text-editor": ("legacy/text-editor-symbolic.svg", "#f6c445", "#e09a1c"),
    "image-viewer": ("mimetypes/image-x-generic-symbolic.svg", "#3cc7a6", "#1d977c"),
    "videos": ("mimetypes/video-x-generic-symbolic.svg", "#f2665c", "#c93a3a"),
    "music": ("mimetypes/audio-x-generic-symbolic.svg", "#ff9a4a", "#e0621c"),
    "calculator": ("legacy/accessories-calculator-symbolic.svg", "#8d96a3", "#5d6672"),
    "camera": ("devices/camera-photo-symbolic.svg", "#a06cf0", "#6f3fcf"),
    "weather": ("status/weather-clear-symbolic.svg", "#59c3f2", "#2b8fd6"),
    "maps": ("actions/mark-location-symbolic.svg", "#7bcf63", "#43a13a"),
}


def icon(glyph_file, top, bottom):
    glyph = open(os.path.join("/usr/share/icons/Adwaita/symbolic", glyph_file)).read()
    inner = glyph[glyph.index(">", glyph.index("<svg")) + 1:glyph.rindex("</svg>")]
    inner = re.sub(r'fill="#[0-9a-fA-F]{3,6}"', 'fill="#ffffff"', inner)
    inner = re.sub(r"fill:#[0-9a-fA-F]{3,6}", "fill:#ffffff", inner)
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 128 128">'
            f'<defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{top}"/>'
            f'<stop offset="1" stop-color="{bottom}"/></linearGradient></defs>'
            f'<rect x="8" y="8" width="112" height="112" rx="26" fill="url(#g)"/>'
            f'<g transform="translate(32 32) scale(4)" fill="#ffffff">{inner}</g></svg>')


def main():
    what, out = sys.argv[1], sys.argv[2]
    if what == "wallpapers":
        for name in LANDSCAPES:
            folder = os.path.join(out, FOLDERS[name])
            os.makedirs(folder, exist_ok=True)
            with open(os.path.join(folder, f"{name}.svg"), "w") as f:
                f.write(landscape(name))
    elif what == "icons":
        os.makedirs(out, exist_ok=True)
        for name, (glyph, top, bottom) in ICONS.items():
            with open(os.path.join(out, f"{name}.svg"), "w") as f:
                f.write(icon(glyph, top, bottom))
    else:
        sys.exit(__doc__)


main()
