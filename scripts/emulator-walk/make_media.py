"""Made-up pictures for the walk: a few big ones (one with a GPS tag) and many small ones."""
import hashlib
import os
import shutil
import struct
import subprocess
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

XMP = (
    b'<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">'
    b'<rdf:Description xmlns:exif="http://ns.adobe.com/exif/1.0/" exif:GPSLatitude="10,30.0N" '
    b'exif:GPSLongitude="20,15.0E" exif:GPSAltitude="123/1"/></rdf:RDF></x:xmpmeta>'
)


def add_xmp(path):
    data = open(path, "rb").read()
    seg = b"http://ns.adobe.com/xap/1.0/\x00" + XMP
    app1 = b"\xff\xe1" + struct.pack(">H", len(seg) + 2) + seg
    open(path, "wb").write(data[:2] + app1 + data[2:])


# GPS in the XMP only, and in the Exif and the XMP.
picture(640, 480, 8).save(f"{out}/big/walk_xmp.jpg", quality=90)
add_xmp(f"{out}/big/walk_xmp.jpg")
shutil.copy(f"{out}/big/walk_gps.jpg", f"{out}/big/walk_gpsx.jpg")
add_xmp(f"{out}/big/walk_gpsx.jpg")

# A short video with a location atom (made-up place), when ffmpeg is there.
if shutil.which("ffmpeg"):
    subprocess.run(
        ["ffmpeg", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=duration=1:size=160x120:rate=10",
         "-c:v", "libx264", "-pix_fmt", "yuv420p", "-metadata", "location=+10.5000+020.2500/", f"{out}/big/walk_gps.mp4"],
        check=False,
    )

for i in range(count):
    picture(160, 120, i % 50).save(f"{out}/small/walk_s{i:04d}.jpg", quality=70)

with open(out + "/big/sha.txt", "w") as f:
    for name in sorted(os.listdir(out + "/big")):
        if name.endswith((".jpg", ".mp4")):
            f.write(f"{name} {hashlib.sha256(open(f'{out}/big/{name}', 'rb').read()).hexdigest()}\n")
