#!/usr/bin/env python3
"""The emulator walk. Usage: walk.py <apk> <dev-dir> <dev-log> <media-dir>

Each check prints one line, `PASS name` or `FAIL name reason`; the exit code is 1 if any FAIL.
Extended one part at a time: parts are functions called from main().
"""
import hashlib
import io
import json
import os
import re
import sys
import time

from PIL import Image

from lib import *

APK, DEV_DIR, DEV_LOG, MEDIA = sys.argv[1:5]
API = int(shell("getprop ro.build.version.sdk").strip() or 0)
dev = Dev(DEV_DIR, DEV_LOG)
BIG = {f: os.path.getsize(f"{MEDIA}/big/{f}") for f in os.listdir(f"{MEDIA}/big") if f.endswith(".jpg")}
SHA = {l.split()[0]: l.split()[1] for l in open(f"{MEDIA}/big/sha.txt")}
IDS = {}  # file name -> media id, filled from the first list
LAST_LIST = []


def out_path(n, name):
    return os.path.join(DEV_DIR, "ask-out", name.format(n=n))


def listing(known=""):
    line, n = dev.ask(f"list|{known}")
    rows = []
    if "answer=List" in line:
        rows = json.load(open(out_path(n, "list-{n}.json")))
    return line, rows


def got(line):
    m = re.search(r"got=(\d+)", line)
    return int(m.group(1)) if m else -1


def setup():
    for k in ("window_animation_scale", "transition_animation_scale", "animator_duration_scale"):
        shell(f"settings put global {k} 0")
    shell("input keyevent 82")
    out = adb("install", "-r", "-t", APK, timeout=300)
    check("install", "Success" in out, out.strip()[-200:])
    if API >= 33:
        shell(f"pm grant {PKG} android.permission.POST_NOTIFICATIONS")
    shell(f"cmd notification allow_listener {PKG}/{PKG}.platform.CompanionNotificationListener")
    adb("push", f"{MEDIA}/big", "/sdcard/Pictures/walk", timeout=120)
    for f in BIG:
        shell(f"am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d file:///sdcard/Pictures/walk/{f}")
    end = time.time() + 60
    while time.time() < end:
        rows = shell("content query --uri content://media/external/images/media --projection _id")
        if rows.count("Row:") >= len(BIG):
            break
        time.sleep(2)


def pair():
    """Walks onboarding and the pairing screen of a fresh install. True once the PC shows the phone connected."""
    start_app()
    end = time.time() + 150
    typed_addr = typed_pin = False
    while time.time() < end and not dev.connected():
        nodes = dump()
        if find(nodes, "Paired with"):
            tap(find(nodes, "Done"))
            break
        cont = find(nodes, "Continue")
        if cont and visible_enabled(cont):
            tap(cont)
        elif (b := find(nodes, "Don't allow")) or (b := find(nodes, "While using the app")):
            tap(b)
        elif find(nodes, "Check that your PC shows") and not typed_pin:
            pin = dev.pair_window() or dev.first_pin()
            box = next((n for n in nodes if n.desc.startswith("PIN,")), None)
            if box and pin:
                tap(box)
                shell(f"input text {pin}")
                typed_pin = True
                time.sleep(1)
                tap_label("Pair", timeout=10, exact=True)
        elif find(nodes, "PC address") and not typed_addr:
            edit = next((n for n in nodes if "EditText" in n.cls), None)
            if edit:
                tap(edit)
                shell("input text 10.0.2.2:7710")
                typed_addr = True
                time.sleep(1)
                tap_label("Find PC", timeout=10)
        elif (b := find(nodes, "Enter address manually")):
            tap(b)
        elif (b := find(nodes, "Enter PIN instead")) or (b := find(nodes, "Enter PIN", exact=True)):
            tap(b)
        time.sleep(2)
    ok = dev.wait(dev.connected, 60)
    if not ok:
        print("DEBUG screen:", labels(), flush=True)
        shot("pairing-stuck")
    return ok


def visible_enabled(node):
    return True  # a disabled Continue does nothing when tapped; the loop taps again


def choose(label):
    """On the Photos screen: picks an option; grants through the system dialog if it appears."""
    if not tap_label(label, timeout=15, exact=True):
        print("DEBUG photos screen:", labels(), flush=True)
        return False
    for _ in range(3):
        end = time.time() + 6
        while time.time() < end:
            if tap_rid("permission_allow_all_button", timeout=1) or tap_rid("permission_allow_button", timeout=1):
                break
        time.sleep(1)
    return True


def open_photos():
    start_app()
    if visible("Photos for your PCs", 20):
        tap_label("Photos for your PCs")
    return visible("Off", 15)


def part_pairing_and_off():
    check("pairing", pair(), "the phone never showed as connected")
    shot("home")
    line, _ = dev.ask("list|")
    check("off-list-refused", "answer=NotAllowed" in line, line)
    line, _ = dev.ask("thumb|img:1|128")
    check("off-thumb-refused", "answer=NotAllowed" in line, line)
    line, _ = dev.ask("orig|img:1")
    check("off-original-refused", "answer=NotAllowed" in line, line)


def part_all():
    if not (open_photos() and choose("All photos and videos")):
        check("all-select", False, "could not select All")
        return
    time.sleep(3)
    shot("photos-all")
    line, rows = listing()
    check("all-list", "answer=List" in line and len(rows) >= len(BIG), line)
    by_size = {r[2]: r[0] for r in rows}
    for f, size in BIG.items():
        IDS[f] = by_size.get(size)
    check("all-ids-found", all(IDS.values()), str(IDS))
    first = IDS.get("walk_a1.jpg")
    line, _ = dev.ask(f"thumb|{first}|128")
    check("all-thumb", "answer=Bytes" in line and "copy=true" in line and "got=0" not in line, line)
    line, n = dev.ask(f"orig|{first}")
    check("all-original-hash", "answer=Bytes" in line and f"sha={SHA['walk_a1.jpg'][:16]}" in line, line)
    line, n = dev.ask(f"orig|{IDS.get('walk_gps.jpg')}")
    ok = False
    why = line
    if "answer=Bytes" in line:
        data = open(out_path(n, "{n}.bin"), "rb").read()
        got_img = Image.open(io.BytesIO(data))
        src_img = Image.open(f"{MEDIA}/big/walk_gps.jpg")
        same = got_img.convert("RGB").tobytes() == src_img.convert("RGB").tobytes()
        no_gps = not got_img.getexif().get_ifd(0x8825)
        src_gps = bool(src_img.getexif().get_ifd(0x8825))
        ok, why = same and no_gps and src_gps, f"pixels_same={same} gps_removed={no_gps} source_had_gps={src_gps}"
    check("all-original-location-removed", ok, why)


def main():
    setup()
    part_pairing_and_off()
    part_all()
    finish()


if __name__ == "__main__":
    main()
