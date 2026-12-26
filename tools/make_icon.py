# Draws the FastMixer icon (three mixer faders on a dark rounded square) and
# writes every size the app and its MSIX package need:
#   python3 tools/make_icon.py
# -> windows/app.ico, windows/msix/Assets/*.png
import os
from PIL import Image, ImageDraw

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
S = 1024  # draw big, scale down

BG = (28, 32, 44, 255)
RAIL = (120, 130, 150, 255)
TEAL = (47, 211, 180, 255)
YELLOW = (250, 204, 21, 255)


def icon(size, pad_frac=0.0, bg=True):
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    pad = int(S * pad_frac)
    if bg:
        d.rounded_rectangle([pad, pad, S - pad, S - pad], radius=int((S - 2 * pad) * 0.22), fill=BG)
    inner = S - 2 * pad
    top, bottom = pad + inner * 0.2, pad + inner * 0.8
    for k, (fx, pos, col) in enumerate([(0.3, 0.58, TEAL), (0.5, 0.3, YELLOW), (0.7, 0.68, TEAL)]):
        x = pad + inner * fx
        w = inner * 0.035
        d.rounded_rectangle([x - w, top, x + w, bottom], radius=w, fill=RAIL)
        y = top + (bottom - top) * pos
        kw, kh = inner * 0.09, inner * 0.055
        d.rounded_rectangle([x - kw, y - kh, x + kw, y + kh], radius=kh * 0.5, fill=col)
    return img.resize((size, size), Image.LANCZOS)


def wide(w, h):
    img = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    i = icon(h)
    img.paste(i, ((w - h) // 2, 0), i)
    return img


assets = os.path.join(ROOT, "windows", "msix", "Assets")
os.makedirs(assets, exist_ok=True)
icon(50).save(os.path.join(assets, "StoreLogo.png"))
icon(44).save(os.path.join(assets, "Square44x44Logo.png"))
icon(71, 0.08).save(os.path.join(assets, "Square71x71Logo.png"))
icon(150, 0.12).save(os.path.join(assets, "Square150x150Logo.png"))
icon(310, 0.12).save(os.path.join(assets, "Square310x310Logo.png"))
wide(310, 150).save(os.path.join(assets, "Wide310x150Logo.png"))
# Taskbar and Start list icons without the tile plate.
for n in (16, 24, 32, 48, 256):
    icon(n).save(os.path.join(assets, f"Square44x44Logo.targetsize-{n}_altform-unplated.png"))

icon(256).save(os.path.join(ROOT, "windows", "app.ico"), sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
print("icons written")
