"""Composes the Pip-Boy picture for the Vita: the device (bake without the screen glow) with
its glass filled dark, as the game's screen is behind the menu; writes ui/pipboy.rgba (NVZ1
packed NVI1) and ui/pipboy.txt (the glass's bounds and the three buttons)."""
import argparse
from pathlib import Path
import struct
import zlib
from PIL import Image, ImageFilter

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--cooked', type=Path, default=root / 'cooked')
cooked_ui = parser.parse_args().cooked / 'ui'
cooked_ui.mkdir(parents=True, exist_ok=True)
device = Image.open(root / 'out/pb/h2_pipboy.png').convert('RGBA')
W, H = device.size

# The glass: the outline of the glass-only bake (same camera).
glass = Image.open(root / 'out/pb/glass_pipboy.png').convert('RGBA')
mask = glass.getchannel('A').point(lambda a: 255 if a > 0 else 0)
bbox = mask.getbbox()
x0, y0, x1, y1 = bbox
cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
rx, ry = (x1 - x0) / 2, (y1 - y0) / 2

# Fill: near black with a faint amber glow in the middle (the menu's backdrop).
out = device.copy()
op, mp = out.load(), mask.load()
for y in range(y0, y1):
    for x in range(x0, x1):
        m = mp[x, y]
        if m == 0:
            continue
        d = min(1.0, (((x - cx) / rx) ** 2 + ((y - cy) / ry) ** 2) ** 0.5)
        k = 1.0 - 0.75 * d * d
        fill = (int(10 + 22 * k), int(7 + 13 * k), int(3 + 4 * k), 255)
        r, g, b, a = op[x, y]
        t = m / 255.0
        op[x, y] = (int(r * (1 - t) + fill[0] * t), int(g * (1 - t) + fill[1] * t), int(b * (1 - t) + fill[2] * t), max(a, int(255 * t)))

# The three buttons: orange blobs below the glass.
dp = device.load()
pts = []
for y in range(y1 - 20, min(H, y1 + 90)):
    for x in range(x0, x1):
        r, g, b, a = dp[x, y]
        if a > 0 and r > 120 and r - b > 110 and g < r:
            pts.append((x, y))
pts.sort()
clusters = []
for x, y in pts:
    if clusters and x - clusters[-1][-1][0] < 10:
        clusters[-1].append((x, y))
    else:
        clusters.append([(x, y)])
buttons = [(sum(p[0] for p in c) / len(c), sum(p[1] for p in c) / len(c)) for c in clusters if len(c) > 15][:3]

raw = b'NVI1' + struct.pack('<II', W, H) + out.tobytes()
with open(cooked_ui / 'pipboy.rgba', 'wb') as f:
    f.write(b'NVZ1' + struct.pack('<I', len(raw)) + zlib.compress(raw, 6))
lines = [f'screen {x0} {y0} {x1} {y1}']
for k, (bx, by) in enumerate(buttons):
    lines.append(f'button {k} {bx:.0f} {by:.0f}')
open(cooked_ui / 'pipboy.txt', 'w').write('\n'.join(lines) + '\n')
out.save(root + r'\out\pb\final.png')
print('\n'.join(lines))
