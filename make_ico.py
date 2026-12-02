"""从 icon_src.png 生成多尺寸 Windows .ico（16/24/32/48/64/128/256）。"""
from PIL import Image
import io
import struct

SRC = "icon_src.png"
OUT = "resources/app.ico"

import os
os.makedirs("resources", exist_ok=True)

SIZES = [16, 24, 32, 48, 64, 128, 256]

src = Image.open(SRC).convert("RGBA")
# 源图不是正方形，按短边居中裁成正方形，避免拉伸变形
w, h = src.size
side = min(w, h)
left = (w - side) // 2
top = (h - side) // 2
src = src.crop((left, top, left + side, top + side))

images = []
for s in SIZES:
    img = src.resize((s, s), Image.LANCZOS)
    images.append(img)

# ICO 容器：ICONDIR + ICONDIRENTRY[] + 每张 PNG 数据
header = struct.pack("<HHH", 0, 1, len(images))
offset = 6 + 16 * len(images)
entries = b""
data = b""
for img in images:
    buf = io.BytesIO()
    img.save(buf, format="PNG")
    png = buf.getvalue()
    # ICO 中 256 用 0 表示
    dim = 0 if img.width >= 256 else img.width
    entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(png), offset)
    data += png
    offset += len(png)

with open(OUT, "wb") as f:
    f.write(header + entries + data)

print("wrote", OUT, "sizes:", SIZES)
