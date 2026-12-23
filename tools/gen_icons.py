"""Renders the Downweave logo and every icon derived from it.

The mark is a download arrow made of three parallel strips: one file, fetched
over several connections at once. It is flat white on flat teal, like the app.

Requires Pillow (`pip install pillow`); maintainers only, the outputs are
committed:

    python tools/gen_icons.py

Writes
    assets/logo.svg                      vector original, README
    assets/icon.png                      512 px, README and stores
    assets/icon.ico                      Windows executable icon
    crates/downweave-gui/assets/icon-128.rgba raw RGBA, window icon and sidebar logo
    extension/icons/icon{16,32,48,128}.png
"""
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
FILL = (11, 117, 105)  # the default accent's button colour (`accent_fill` in theme.rs)

# Everything below is in units of a 1024 canvas.
TILE = (40, 230)  # margin, corner radius
STRIP, GAP = 176, 36
SHAFT_TOP, WING_TOP, TIP, SLOPE = 212, 420, 836, 0.9
# Below 32 px the regular gaps would blur away, so the strips are drawn on whole
# pixels instead: margin, shaft width, wing width, gap, shaft top, wing top, tip.
SMALL = {
    16: (0, 4, 3, 1, 3, 6, 14),
    20: (0, 4, 4, 1, 3, 7, 17),
    24: (0, 4, 4, 1, 4, 9, 20),
    32: (1, 6, 6, 1, 6, 13, 26),
}


def strips(shaft_w: float, wing_w: float, gap: float, shaft: float, wing: float, tip: float, middle: float) -> list:
    """The three strips as polygons; their lower ends share the arrow's outline."""

    def edge(x: float) -> float:
        return tip - abs(x - middle) * SLOPE

    half = shaft_w / 2
    inner, outer = half + gap, half + gap + wing_w
    left, right = middle - half, middle + half
    return [
        [(middle - outer, wing), (middle - inner, wing), (middle - inner, edge(middle - inner)), (middle - outer, edge(middle - outer))],
        [(left, shaft), (right, shaft), (right, edge(right)), (middle, tip), (left, edge(left))],
        [(middle + inner, wing), (middle + outer, wing), (middle + outer, edge(middle + outer)), (middle + inner, edge(middle + inner))],
    ]


def render(size: int) -> Image.Image:
    """The icon at `size` pixels, drawn large and scaled down for smooth edges."""
    over = 16 if size <= 64 else 4
    margin, radius = (v * size / 1024 for v in TILE)
    if size in SMALL:
        margin, *shape = SMALL[size]
    else:
        shape = [v * size / 1024 for v in (STRIP, STRIP, GAP, SHAFT_TOP, WING_TOP, TIP)]
    middle = size / 2

    big = Image.new("RGBA", (size * over, size * over), (*FILL, 0))
    d = ImageDraw.Draw(big)
    far = (size - margin) * over - 1
    d.rounded_rectangle([margin * over, margin * over, far, far], radius * over, fill=(*FILL, 255))
    for polygon in strips(*shape, middle):
        # Pillow includes the far edge, hence the half pixel less.
        d.polygon([(x * over - (0.5 if x > middle else 0), y * over) for x, y in polygon], fill=(255, 255, 255, 255))
    return big.resize((size, size), Image.BOX if size in SMALL else Image.LANCZOS)


def svg() -> str:
    margin, radius = TILE
    side = 1024 - 2 * margin
    path = " ".join(
        "M" + " L".join(f"{x:g} {round(y, 1):g}" for x, y in polygon) + " Z"
        for polygon in strips(STRIP, STRIP, GAP, SHAFT_TOP, WING_TOP, TIP, 512)
    )
    fill = "#{:02x}{:02x}{:02x}".format(*FILL)
    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">
  <title>Downweave</title>
  <rect x="{margin}" y="{margin}" width="{side}" height="{side}" rx="{radius}" fill="{fill}"/>
  <path fill="#fff" d="{path}"/>
</svg>
"""


def main() -> None:
    assets = ROOT / "assets"
    (assets / "logo.svg").write_text(svg(), encoding="utf-8", newline="\n")
    render(512).save(assets / "icon.png", optimize=True)
    sizes = [16, 20, 24, 32, 40, 48, 64, 128]
    render(256).save(
        assets / "icon.ico",
        sizes=[(s, s) for s in (*sizes, 256)],
        append_images=[render(s) for s in sizes],
    )
    for px in (16, 32, 48, 128):
        render(px).save(ROOT / "extension" / "icons" / f"icon{px}.png", optimize=True)
    (ROOT / "crates" / "downweave-gui" / "assets" / "icon-128.rgba").write_bytes(render(128).tobytes())
    print("icons written")


if __name__ == "__main__":
    main()
