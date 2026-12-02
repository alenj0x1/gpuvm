# Lab 089: where a counted tear is: saves the frame before, the frame and the frame after (full size) side by side
# with the dark blocks outlined in red. Reads the recording one frame at a time (same numbering as tears.py).
# python where.py rec.mp4 FRAME out.png
import subprocess, sys
import numpy as np
from PIL import Image, ImageDraw

rec, n, out = sys.argv[1], int(sys.argv[2]), sys.argv[3]
size = 1920 * 1080 * 3
p = subprocess.Popen(["ffmpeg", "-v", "error", "-i", rec, "-frames:v", str(n + 2), "-vf", "format=rgb24", "-f", "rawvideo", "-"],
                     stdout=subprocess.PIPE)
keep = []
for i in range(n + 2):
    buf = p.stdout.read(size)
    if len(buf) < size:
        break
    if i >= n - 1:
        keep.append(np.frombuffer(buf, np.uint8).reshape(1080, 1920, 3))
p.stdout.close()
p.wait()
f = np.stack(keep)
y = f.astype(np.float32).mean(axis=3)
b = y[:, :1080 // 64 * 64, :].reshape(3, 1080 // 64, 64, 30, 64).mean(axis=(2, 4))
dark = (b[1] < b[0] - 45) & (b[1] < b[2] - 45)
img = Image.fromarray(np.concatenate(list(f), axis=1))
d = ImageDraw.Draw(img)
for r, c in zip(*np.nonzero(dark)):
    d.rectangle([1920 + c * 64, r * 64, 1920 + c * 64 + 63, r * 64 + 63], outline=(255, 0, 0), width=3)
img.resize((1920, 360)).save(out)
print(int(dark.sum()), "dark blocks")
