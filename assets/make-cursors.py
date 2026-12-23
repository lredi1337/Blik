"""Рисует курсоры grab.cur (ладонь) и grabbing.cur (кулачок). Нужен Pillow."""
import io, struct
from pathlib import Path
from PIL import Image, ImageDraw

HERE = Path(__file__).parent
SIZES = [32, 48, 64]
HOT = (16, 17)
Q = 8


def hand(s, fingers, thumb):
    k = s * Q / 32
    im = Image.new("RGBA", (s * Q, s * Q))
    d = ImageDraw.Draw(im)
    palm = [(9.6, 17), (24.4, 17), (24.4, 21), (22, 27.2), (12.4, 27.2), (9.6, 22.5)]

    def line(a, b, w, c):
        d.line([a[0] * k, a[1] * k, b[0] * k, b[1] * k], fill=c, width=round(w * k))
        for x, y in (a, b):
            d.ellipse([(x - w / 2) * k, (y - w / 2) * k, (x + w / 2) * k, (y + w / 2) * k], fill=c)

    def body(grow, c):
        for a, b in fingers + thumb:
            line(a, b, 3.3 + grow, c)
        d.polygon([(x * k, y * k) for x, y in palm], fill=c)
        for a, b in zip(palm, palm[1:] + palm[:1]):
            line(a, b, 1.2 + grow, c)

    body(2.6, (0, 0, 0, 255))
    body(0, (255, 255, 255, 255))
    # Складки между пальцами.
    for (a, b), (c, e) in zip(fingers, fingers[1:]):
        x = (b[0] + e[0]) / 2
        line((x, max(a[1], c[1])), (x, b[1] + 1.2), 0.75, (0, 0, 0, 255))
    return im.convert("RGBa").resize((s, s), Image.BOX).convert("RGBA")


OPEN = [((11, 8.6), (11.3, 18)), ((15, 5.6), (15, 17)), ((19, 6.4), (19, 17)), ((23, 9.6), (22.8, 18))]
FIST = [((11, 14), (11.2, 18)), ((15, 12.6), (15, 17.5)), ((19, 12.9), (19, 17.5)), ((23, 14.4), (22.8, 18))]
for name, ims in (("grab", [hand(s, OPEN, [((5.6, 15.8), (10.6, 22.4))]) for s in SIZES]), ("grabbing", [hand(s, FIST, [((8.2, 18.6), (11.4, 21.6))]) for s in SIZES])):
    head, data = struct.pack("<HHH", 0, 2, len(ims)), b""
    for s, im in zip(SIZES, ims):
        px = im.transpose(Image.FLIP_TOP_BOTTOM).tobytes("raw", "BGRA")
        dib = struct.pack("<IiiHHIIiiII", 40, s, s * 2, 1, 32, 0, 0, 0, 0, 0, 0) + px + bytes((s + 31) // 32 * 4 * s)
        head += struct.pack("<BBBBHHII", s, s, 0, 0, HOT[0] * s // 32, HOT[1] * s // 32, len(dib), 6 + 16 * len(ims) + len(data))
        data += dib
    (HERE / f"{name}.cur").write_bytes(head + data)
