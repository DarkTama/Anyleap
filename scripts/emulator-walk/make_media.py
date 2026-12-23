"""Made-up pictures for the walk: a few big ones (one with a GPS tag) and many small ones."""
import hashlib
import os
import sys

from PIL import Image

out = sys.argv[1]
count = int(sys.argv[2]) if len(sys.argv) > 2 else 2000
os.makedirs(out + "/big", exist_ok=True)
os.makedirs(out + "/small", exist_ok=True)


def picture(w, h, seed):
    img = Image.new("RGB", (w, h))
    px = img.load()
    for x in range(w):
        for y in range(h):
            px[x, y] = ((x * 255 // w + seed * 40) % 256, (y * 255 // h + seed * 70) % 256, (seed * 90) % 256)
    return img


for i in range(1, 4):
    picture(640, 480, i).save(f"{out}/big/walk_a{i}.jpg", quality=90)

gps = picture(640, 480, 7)
exif = gps.getexif()
ifd = exif.get_ifd(0x8825)
ifd[1], ifd[2], ifd[3], ifd[4] = "N", (10.0, 30.0, 0.0), "E", (20.0, 15.0, 0.0)
exif[0x8825] = ifd
gps.save(f"{out}/big/walk_gps.jpg", quality=90, exif=exif)

for i in range(count):
    picture(160, 120, i % 50).save(f"{out}/small/walk_s{i:04d}.jpg", quality=70)

with open(out + "/big/sha.txt", "w") as f:
    for name in sorted(os.listdir(out + "/big")):
        if name.endswith(".jpg"):
            f.write(f"{name} {hashlib.sha256(open(f'{out}/big/{name}', 'rb').read()).hexdigest()}\n")
