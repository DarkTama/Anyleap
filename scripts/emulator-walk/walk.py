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
    time.sleep(2)
    for _ in range(6):
        if visible("Photos for your PCs"):
            tap_label("Photos for your PCs")
            break
        if visible("Off", 1) and visible("All photos and videos"):
            return True
        shell("input swipe 540 1800 540 700 300")
        time.sleep(1)
    ok = visible("Off", 15)
    if not ok:
        print("DEBUG home screen:", labels(), flush=True)
        shot("home-stuck")
    return ok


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


def reconnect(timeout=120):
    start_app()
    return dev.wait(dev.connected, timeout)


def all_rows():
    line, rows = listing()
    return line, rows


def part_modes():
    """Mode change while connected, Limited, and access revoked while the PC reads."""
    open_photos()
    choose("Off")
    time.sleep(3)
    line, _ = dev.ask("list|")
    check("mode-off-while-connected", "answer=NotAllowed" in line, line)
    choose("All photos and videos")
    time.sleep(3)
    line, rows = all_rows()
    check("mode-all-again", "answer=List" in line and len(rows) >= len(BIG), line)
    total = len(rows)
    if API >= 34:
        for p in ("READ_MEDIA_IMAGES", "READ_MEDIA_VIDEO"):
            shell(f"pm revoke {PKG} android.permission.{p}")
        shell(f"pm grant {PKG} android.permission.READ_MEDIA_VISUAL_USER_SELECTED")
        time.sleep(3)
        check("limited-reconnect", reconnect(), "no connection after the change")
        time.sleep(3)
        open_photos()
        shot("photos-limited")
        line, rows = all_rows()
        check("limited-list-is-only-the-selection", "answer=List" in line and len(rows) < total, f"{line} total_before={total}")
        for p in ("READ_MEDIA_IMAGES", "READ_MEDIA_VIDEO"):
            shell(f"pm grant {PKG} android.permission.{p}")
    else:
        skip("limited", f"API {API} has no partial photo access")
    time.sleep(2)
    reconnect()
    line, rows = all_rows()
    first = rows[0][0] if rows else "img:1"
    answers = []
    for i in range(8):
        if i == 3:
            for p in ("READ_MEDIA_IMAGES", "READ_MEDIA_VIDEO", "READ_EXTERNAL_STORAGE"):
                shell(f"pm revoke {PKG} android.permission.{p}")
        line, _ = dev.ask(f"thumb|{first}|128", timeout=20)
        answers.append("Bytes" if "answer=Bytes" in line else "no")
    check("revoked-while-reading-serves-nothing", "Bytes" not in answers[4:], str(answers))
    for p in ("READ_MEDIA_IMAGES", "READ_MEDIA_VIDEO", "READ_EXTERNAL_STORAGE"):
        shell(f"pm grant {PKG} android.permission.{p}")
    reconnect()


def pick_all():
    """Photo picker: selects every picture it shows and confirms. Returns the picker's package."""
    tap_label("Add photos", timeout=15)
    time.sleep(4)
    picker = re.sub(r".*\{\S+ \S+ (\S+?)/.*", r"\1", focus()).strip()
    shot("picker")
    thumbs = [n for n in dump() if "icon_thumbnail" in n.rid or n.desc.lower().startswith("photo")]
    for n in thumbs[:6]:
        tap(n)
        time.sleep(0.5)
    if not (tap_rid("button_add", timeout=3) or tap_label("Add", timeout=5)):
        print("DEBUG picker screen:", labels(), flush=True)
    time.sleep(3)
    return picker, len(thumbs)


def part_chosen():
    open_photos()
    choose("Only ones I choose")
    picker, shown = pick_all()
    print(f"INFO picker={picker} thumbnails_shown={shown}", flush=True)
    check("chosen-picker-appeared", shown > 0, f"picker={picker}")
    shot("photos-chosen")
    line, rows = all_rows()
    check("chosen-list", "answer=List" in line and len(rows) >= 1, line)
    n_before = len(rows)
    if rows:
        line, n = dev.ask(f"orig|{rows[0][0]}")
        check("chosen-original", "answer=Bytes" in line and "copy=true" in line and "got=0" not in line, line)
        line, _ = dev.ask(f"thumb|{rows[0][0]}|128")
        check("chosen-thumb", "answer=Bytes" in line, line)
        gps = [r for r in rows if r[2] == BIG["walk_gps.jpg"]]
        if gps:
            line, n = dev.ask(f"orig|{gps[0][0]}")
            data = open(out_path(n, "{n}.bin"), "rb").read() if "answer=Bytes" in line else b""
            img = Image.open(io.BytesIO(data)) if data else None
            check("chosen-original-location-removed", bool(img) and not img.getexif().get_ifd(0x8825), line)
        else:
            skip("chosen-original-location-removed", "the picker did not offer the tagged picture or its size changed")
    stop_app()
    check("chosen-restart-reconnect", reconnect(), "no connection after restart")
    time.sleep(3)
    line, rows = all_rows()
    check("chosen-after-app-restart", "answer=List" in line and len(rows) == n_before, f"{line} before={n_before}")
    adb("reboot")
    time.sleep(30)
    adb("wait-for-device", timeout=240)
    for _ in range(90):
        if shell("getprop sys.boot_completed").strip() == "1":
            break
        time.sleep(4)
    shell("input keyevent 82")
    time.sleep(5)
    check("chosen-reboot-reconnect", reconnect(180), "no connection after reboot")
    time.sleep(3)
    line, rows = all_rows()
    check("chosen-after-reboot", "answer=List" in line and len(rows) == n_before, f"{line} before={n_before}")


def make_files():
    d = os.path.join(DEV_DIR, "send-src")
    os.makedirs(d, exist_ok=True)
    open(f"{d}/small.txt", "wb").write(b"made up text\n" * 80)
    open(f"{d}/medium.bin", "wb").write(os.urandom(5_000_000))
    open(f"{d}/big.bin", "wb").write(os.urandom(300_000_000))
    return d


def downloads(prefix):
    out = shell("ls -a /sdcard/Download")
    return [l.strip() for l in out.splitlines() if prefix in l]


def part_files():
    d = make_files()
    mime = "text/plain"
    a, _ = dev.ask(f"send|{d}/small.txt|walksame.txt|{mime}|11|0|2|0")
    b, _ = dev.ask(f"send|{d}/small.txt|walksame.txt|{mime}|11|1|2|0")
    time.sleep(3)
    check("files-two-with-one-name", "Saved" in a and "Saved" in b and len(downloads("walksame")) == 2, f"{a} | {b} | entries={len(downloads('walksame'))}")
    long_name = "L" * 300 + ".txt"
    line, _ = dev.ask(f"send|{d}/small.txt|{long_name}|{mime}|12|0|1|0")
    time.sleep(3)
    names = downloads("LLLL")
    check("files-300-character-name", "Saved" in line and len(names) == 1 and len(names[0]) <= 255, f"{line} entries={len(names)} len={[len(n) for n in names]}")
    line, _ = dev.ask(f"send|{d}/medium.bin|walkcut.bin|application/octet-stream|13|0|1|1000000")
    time.sleep(8)
    check("files-cut-halfway-leaves-nothing", "cut after" in line and not downloads("walkcut"), f"{line} entries={len(downloads('walkcut'))}")
    # Killed halfway: start the big file, crash the app, leftover must go at the next start.
    path = os.path.join(DEV_DIR, "ask")
    open(path, "w").write(f"send|{d}/big.bin|walkkill.bin|application/octet-stream|14|0|1|0\n")
    pending = False
    for _ in range(20):
        time.sleep(1)
        if downloads("walkkill"):
            pending = True
            break
    shell(f"am crash {PKG}")
    left = len(downloads("walkkill"))
    check("files-killed-halfway-had-a-pending-entry", pending and left >= 1, f"pending_seen={pending} entries_after_kill={left}")
    time.sleep(5)
    check("files-after-kill-reconnect", reconnect(), "no connection after the kill")
    time.sleep(3)
    line, _ = dev.ask(f"send|{d}/small.txt|walkafter.txt|{mime}|15|0|1|0")
    time.sleep(3)
    check("files-leftover-removed", not downloads("walkkill") and "Saved" in line, f"{line} leftovers={len(downloads('walkkill'))}")
    notes = shell("dumpsys notification --noredact").count("Files from")
    check("files-notice-posted", notes >= 1, f"notices={notes}")
    shell("rm -f /sdcard/Download/*walk* /sdcard/Download/LLLL*")


def part_icons():
    dev.wait(lambda: re.search(r"DEV apps=\d+ launcher=[1-9]", dev.text()) is not None, 60)
    line, _ = dev.ask("icon|first|96")
    check("icon-launcher-app-gives-png", "answer=Bytes" in line and "mime=image/png" in line and "got=0" not in line, line)
    line, _ = dev.ask("icon|com.android.providers.media.module|96")
    check("icon-other-package-refused", "answer=NotAllowed" in line, line)


def part_share():
    line, rows = all_rows()
    if not rows:
        check("share-media-uri-with-access", False, "no rows to share")
        return
    n = int(rows[0][0].split(":")[1])
    got_before = int((re.search(r"files=(\d+)", dev.last_status()) or [0, 0])[1])
    shell(f"am start -a android.intent.action.SEND -t image/jpeg --eu android.intent.extra.STREAM content://media/external/images/media/{n} -n {PKG}/.ui.share.ShareActivity")
    time.sleep(2)
    shot("share")
    sent = dev.wait(lambda: int((re.search(r"files=(\d+)", dev.last_status()) or [0, 0])[1]) > got_before, 40)
    check("share-media-uri-from-app-with-access", sent, f"files_before={got_before} screen={labels()}")
    skip("share-media-uri-from-app-without-access", "the image has no second app to send from; checked in unit tests only")


def part_many():
    d = os.path.join(MEDIA, "small")
    adb("push", d, "/sdcard/Pictures/walk2k", timeout=600)
    shell("content call --uri content://media --method scan_volume --arg external_primary", timeout=300)
    end = time.time() + 240
    count = 0
    while time.time() < end:
        out = shell("content query --uri content://media/external/images/media --projection _id", timeout=120)
        count = out.count("Row:")
        if count >= 2000:
            break
        time.sleep(5)
    reconnect()
    before = pss_kb()
    line, n = dev.ask("list|", timeout=180)
    after = pss_kb()
    size = os.path.getsize(out_path(n, "list-{n}.json")) if "answer=List" in line else 0
    ms = re.search(r"ms=(\d+)", line)
    ok = "answer=List" in line and got(line) >= 2000
    check("many-2000-list", ok, f"{line} indexed={count}")
    print(f"INFO many items={got(line)} list_ms={ms[1] if ms else '?'} json_bytes={size} app_pss_kb_before={before} after={after}", flush=True)


def main():
    setup()
    part_pairing_and_off()
    part_all()
    part_modes()
    part_icons()
    part_share()
    part_files()
    part_chosen()
    part_many()
    finish()


if __name__ == "__main__":
    main()
