"""Рисует значки файлов video.ico, photo.ico, music.ico: цветной лист с белым рисунком.
Нужны Pillow и Chrome (рисует SVG без окна). Края листа в каждом размере попадают
в целые пиксели, поэтому мелкие значки чёткие."""
import subprocess, tempfile
from pathlib import Path
from PIL import Image

HERE = Path(__file__).parent
SIZES = [16, 20, 24, 32, 40, 48, 64, 96, 256]
Q = 8
CHROME = next(p for p in (Path(r"C:\Program Files\Google\Chrome\Application\chrome.exe"), Path(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe")) if p.exists())

PLAY = '<path d="M30 17 L82 46 Q88 50 82 54 L30 83 Q24 86 24 79 V21 Q24 14 30 17Z" fill="#fff"/>'
HILLS = '<circle cx="74" cy="26" r="11" fill="#ffe07a"/><path d="M48 84 L70 50 Q73 46 76 50 L98 84Z" fill="#c9efd9"/><path d="M2 84 L34 32 Q38 26 42 32 L74 84Z" fill="#fff"/>'
NOTE = '<g fill="#fff"><path d="M36 24 L84 12 V68 H74 V34 L46 41 V80 H36Z"/><ellipse cx="32" cy="80" rx="15" ry="12"/><ellipse cx="70" cy="68" rx="15" ry="12"/></g>'
KINDS = {
    "video": (PLAY, "#2f7df0", "#1a62d6", "#8db8fb"),
    "photo": (HILLS, "#22a55c", "#13844a", "#86d3a8"),
    "music": (NOTE, "#f2702f", "#d9531a", "#fbb592"),
}


def svg(glyph, a, b, fold, s):
    # Лист занимает 34..222 x 8..248; растягиваем так, чтобы края легли на пиксели.
    l, t = round(34 / 256 * s), round(8 / 256 * s)
    kx, ky = 188 / (s - 2 * l), 240 / (s - 2 * t)
    box = f"{34 - l * kx} {8 - t * ky} {s * kx} {s * ky}"
    k = 1.6 if s <= 24 else 1.42
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{s * Q}" height="{s * Q}" viewBox="{box}" preserveAspectRatio="none">'
        f'<linearGradient id="a" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{a}"/><stop offset="1" stop-color="{b}"/></linearGradient>'
        f'<path d="M54 8 H156 L222 74 V228 Q222 248 202 248 H54 Q34 248 34 228 V28 Q34 8 54 8Z" fill="url(#a)"/>'
        f'<path d="M156 8 V58 Q156 74 172 74 H222Z" fill="{fold}"/>'
        f'<g transform="translate({128 - 50 * k} {158 - 50 * k}) scale({k})">{glyph}</g></svg>'
    )


with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
    tmp = Path(tmp)
    for name, args in KINDS.items():
        ims = []
        for s in SIZES:
            page, png = tmp / "i.html", tmp / f"{name}{s}.png"
            page.write_text(f'<body style="margin:0;background:transparent">{svg(*args, s)}', encoding="utf8")
            subprocess.run([CHROME, "--headless=new", "--disable-gpu", f"--user-data-dir={tmp / 'p'}", "--hide-scrollbars", "--default-background-color=00000000",
                            "--force-device-scale-factor=1", "--window-size=2048,2200", f"--screenshot={png}", page.as_uri()], check=True, capture_output=True)
            im = Image.open(png).convert("RGBA").crop((0, 0, s * Q, s * Q))
            ims.append(im.convert("RGBa").resize((s, s), Image.BOX).convert("RGBA"))
        ims[-1].save(HERE / f"{name}.ico", sizes=[(s, s) for s in SIZES], append_images=ims[:-1])
