# Lab 089: records this PC's screen (the viewer full screen) for --seconds with ffmpeg's ddagrab and counts the
# one-frame dark tears: blocks of ~64x64 px that are much darker than in the frames just before and after (a wedge
# that comes and goes), at least --blocks of them in one frame. Reads one small frame at a time (a few MB in all).
# Prints JSON; keeps the recording with --keep (where.py shows a tear from it).
import argparse, json, subprocess
import numpy as np

ap = argparse.ArgumentParser()
ap.add_argument("--seconds", type=int, default=60)
ap.add_argument("--fps", type=int, default=60)
ap.add_argument("--blocks", type=int, default=6)
ap.add_argument("--drop", type=int, default=45)
ap.add_argument("--keep")
ap.add_argument("--file", help="count in an existing recording instead of recording")
a = ap.parse_args()

W, H = 240, 135
grab = ["-f", "lavfi", "-i", f"ddagrab=output_idx=0:framerate={a.fps},hwdownload,format=bgra"]
if a.file:
    src = ["-i", a.file]
elif a.keep:
    subprocess.run(["ffmpeg", "-v", "error", "-y", *grab, "-t", str(a.seconds), "-c:v", "libx264", "-preset", "ultrafast",
                    "-crf", "18", a.keep], check=True)
    src = ["-i", a.keep]
else:
    src = [*grab, "-t", str(a.seconds)]
p = subprocess.Popen(["ffmpeg", "-v", "error", *src, "-vf", f"scale={W}:{H}:flags=area,format=gray", "-f", "rawvideo", "-"],
                     stdout=subprocess.PIPE)
size = W * H
window, tears, n = [], [], 0
while True:
    buf = p.stdout.read(size)
    if len(buf) < size:
        break
    f = np.frombuffer(buf, np.uint8).reshape(H, W)[: H // 8 * 8].astype(np.float32)
    window.append(f.reshape(H // 8, 8, W // 8, 8).mean(axis=(1, 3)))
    if len(window) > 3:
        window.pop(0)
    if len(window) == 3:
        dark = (window[1] < window[0] - a.drop) & (window[1] < window[2] - a.drop)
        k = int(dark.sum())
        if k >= a.blocks:
            tears.append({"frame": n - 1, "t": round((n - 1) / a.fps, 2), "blocks": k})
    n += 1
p.wait()
print(json.dumps({"frames": n, "tears": len(tears), "perMinute": round(len(tears) * 60 * a.fps / max(1, n), 1), "list": tears[:30]}))
