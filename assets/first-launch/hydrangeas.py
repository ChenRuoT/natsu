"""Draw the two transparent, 12-frame CSS sprite strips. Run with Python and Pillow."""

from functools import cache
from math import hypot, pi, sin
from pathlib import Path

from PIL import Image, ImageDraw


WIDTH, HEIGHT = 144, 116
FRAMES = 12
HERE = Path(__file__).resolve().parent
NEAREST = Image.Resampling.NEAREST

# Shadow, fold, face and highlight of a sepal, from glacier through mist.
PETALS = [
    ("#405879", "#5c89b5", "#83c5fe", "#c5e7ff"),
    ("#474f83", "#727bbd", "#a6b7f2", "#d1daff"),
    ("#595087", "#8379bd", "#b2b4ff", "#dddaff"),
    ("#715781", "#9e7eb2", "#dda6ee", "#f0d3fa"),
    ("#855b7b", "#af7e9b", "#f3a1c2", "#ffdae0"),
]
# A floret seen at a slight angle. Four overlapping sepals share a small eye.
FLORET = (
    "  .hhh.       ",
    " .hhfff.  .h. ",
    " .ffffs. .hffh",
    "  ffffs..fffs.",
    "   .fffsfffs. ",
    "    .fssfs.   ",
    "  .hffesffh.  ",
    " .hfffs.sffhh.",
    " hfffs.  ffff.",
    " .ffs.   .ffs ",
    "  ..      ..  ",
)
FLORET_ROWS = (
    (-11, (-9, 1, 11)),
    (-4, (-16, -6, 6, 16)),
    (5, (-18, -8, 3, 15)),
    (12, (-9, 1, 10)),
)


@cache
def flower(tone, scale, seed):
    """An irregular mophead with a light crown and a deeper lower rim."""
    image = Image.new("RGBA", (52, 40))
    draw = ImageDraw.Draw(image)
    draw.ellipse((5, 4, 46, 35), fill=PETALS[tone][0])
    draw.ellipse((6, 4, 45, 29), fill=PETALS[tone][1])
    for row, (dy, xs) in enumerate(FLORET_ROWS):
        for col, dx in enumerate(xs):
            variant = (row * 7 + col * 3 + seed) % 5
            x = 26 + dx + (variant % 3 - 1)
            y = 19 + dy + (variant % 2)
            hue = tone + round((dx + dy) / 18) + (variant == 4)
            edge, fold, face, light = PETALS[max(0, min(4, hue))]
            shaded = dy > 9 or (dy > 0 and variant == 2)
            inks = {
                ".": edge if shaded else fold,
                "s": fold,
                "f": fold if shaded else face,
                "h": face if shaded else light,
                "e": "#f6e6c6" if variant in (1, 3) else fold,
            }
            floret = Image.new("RGBA", (14, 12))
            petal = ImageDraw.Draw(floret)
            for v, line in enumerate(FLORET):
                for u, ink in enumerate(line):
                    if ink != " ":
                        petal.point((u, v), fill=inks[ink])
            floret = floret.rotate(90 * variant, expand=True)
            if shaded:
                floret = floret.resize((floret.width, 8), NEAREST)
            image.alpha_composite(floret, (x - floret.width // 2, y - floret.height // 2))
    return image.resize((round(image.width * scale), round(image.height * scale)), NEAREST)


def leaf(draw, base, tip, breadth, pale):
    """Two serrated halves meet at the midrib. Ink stays on the pixel grid."""
    x, y = base
    dx, dy = tip[0] - x, tip[1] - y
    length = hypot(dx, dy)

    def point(t, side=0):
        return (round(x + t * dx - side * dy / length),
                round(y + t * dy + side * dx / length))

    edge = [(i / 16, breadth * sin(pi * i / 16) * (0.75 if i % 2 else 1))
            for i in range(1, 16)]
    near, far = ("#56807c", "#426665") if pale else ("#3e6465", "#325359")
    draw.polygon([base, *(point(t, w) for t, w in edge), tip], fill=near)
    draw.polygon([base, *(point(t, -w) for t, w in edge), tip], fill=far)
    vein = "#83a69a" if pale else "#668e88"
    for t in (0.26, 0.49, 0.69):
        for side in (-1, 1):
            draw.line((point(t), point(t + 0.15, side * breadth * sin(pi * t) * 0.7)),
                      fill=near if side < 0 else vein)
    draw.line((base, point(0.93)), fill=vein)


def branch(image, base, bend, head, tone, scale, leaf_span, lean, *, beat, seed):
    draw = ImageDraw.Draw(image)
    wind = sin(beat) * 2.1 + sin(2 * beat + 0.4) * 0.6

    def stem(t):
        root, curve, crown = (1 - t) ** 2, 2 * (1 - t) * t, t * t
        return (round(root * base[0] + curve * bend[0] + crown * (head[0] + wind)),
                round(root * base[1] + curve * bend[1] + crown * head[1]))

    stalk = [stem(i / 12) for i in range(13)]
    draw.line(stalk, fill="#34535a", width=3)
    draw.line(stalk, fill="#75918a", width=1)
    for t, direction, reach, rise in ((0.32, -1, 1, 0.36), (0.45, 1, 1.2, 0.48),
                                      (0.65, -1, 0.77, 0.66), (0.74, 1, 0.6, 0.61)):
        x, y = stem(t)
        side = direction * lean
        foot = (x + side * 3, y - 2)
        tip = (round(x + side * leaf_span * reach + wind),
               round(y - leaf_span * rise + sin(beat + t) * 1.5))
        draw.line(((x, y), foot), fill="#75918a")
        leaf(draw, foot, tip, leaf_span * reach * 0.26, t > 0.5)
    x, y = stem(1)
    bloom = flower(tone, scale, seed)
    image.alpha_composite(bloom, (x - bloom.width // 2, y - bloom.height // 2))


def loose_sepal(draw, start, phase, hue):
    # A few pixels turn edge-on at the ends of the drift.
    x = start[0] + phase
    y = start[1] + round(phase * 0.6 + sin(phase * pi / 6) * 2)
    size = min(3, phase, FRAMES - 1 - phase)
    if size:
        draw.polygon(((x, y), (x + size, y - 1), (x + size - 1, y + 1), (x, y + 2)),
                     fill=PETALS[hue][2])
        draw.point((x, y + 1), fill=PETALS[hue][1])


def render(name, stems, petals):
    strip = Image.new("RGBA", (WIDTH * FRAMES, HEIGHT))
    for frame in range(FRAMES):
        image = Image.new("RGBA", (WIDTH, HEIGHT))
        for i, stem in enumerate(stems):
            branch(image, *stem, beat=2 * pi * frame / FRAMES - i * 0.6, seed=i)
        for start, delay, tone in petals:
            loose_sepal(ImageDraw.Draw(image), start, (frame + delay) % FRAMES, tone)
        strip.paste(image, (frame * WIDTH, 0))
    strip.save(HERE / f"{name}.png", optimize=True)


if __name__ == "__main__":
    # Base, bend, flower centre, palette, blossom scale, leaf span, leaf direction.
    render("glacier", [
        ((-8, 125), (9, 99), (0, 68), 2, 0.67, 21, 1),
        ((29, 126), (27, 75), (42, 36), 1, 1.14, 35, -1),
        ((48, 127), (66, 96), (95, 64), 2, 0.82, 28, 1),
    ], [((69, 16), 3, 0), ((110, 51), 8, 2)])
    render("mist", [
        ((153, 98), (141, 68), (144, 43), 2, 0.63, 21, 1),
        ((155, 95), (117, 59), (101, 28), 3, 1.03, 30, -1),
        ((153, 113), (106, 100), (56, 68), 4, 0.82, 29, 1),
    ], [((43, 82), 7, 4), ((75, 14), 0, 3)])
