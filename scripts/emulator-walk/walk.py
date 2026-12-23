#!/usr/bin/env python3
"""The emulator walk, one part per emulator.

Usage: walk.py <apk> <dev-dir> <dev-log> <media-dir> <part>
Parts: photos, chosen, files, share, many.

Each check prints one line: `PASS name`, `FAIL name reason`, `SKIP name why` (by design, not a
failure) or `SKIP name NOT PROVEN: why` (the starting state could not be shown: counts as a failure).
The exit code is 1 if anything failed or was not proven.
"""
import io
import json
import os
import re
import sys
import time

from PIL import Image

from lib import *

APK, DEV_DIR, DEV_LOG, MEDIA, PART = sys.argv[1:6]
SENDER_APK = os.environ.get("WALK_SENDER_APK", "")
API = int(shell("getprop ro.build.version.sdk").strip() or 0)
dev = Dev(DEV_DIR, DEV_LOG)
BIG = {f: os.path.getsize(f"{MEDIA}/big/{f}") for f in os.listdir(f"{MEDIA}/big") if f.endswith((".jpg", ".mp4"))}
IMAGES = [f for f in BIG if f.endswith(".jpg")]
SENDER36_APK = os.environ.get("WALK_SENDER36_APK", "")
SHA = {l.split()[0]: l.split()[1] for l in open(f"{MEDIA}/big/sha.txt")}
READ_PERMS = ("READ_MEDIA_IMAGES", "READ_MEDIA_VIDEO", "READ_EXTERNAL_STORAGE")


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


def is_bytes(line):
    return "answer=Bytes" in line and "copy=true" in line and "got=0" not in line


def has_gps(data):
    return bool(Image.open(io.BytesIO(data)).getexif().get_ifd(0x8825))


def pixels(img):
    return img.convert("RGB").tobytes()


# ---- set-up ---------------------------------------------------------------------------------

def setup(extra_media=False):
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
    wait_indexed(len(IMAGES), 60)


def wait_indexed(want, timeout):
    end = time.time() + timeout
    count = 0
    while time.time() < end:
        count = shell("content query --uri content://media/external/images/media --projection _id", timeout=120).count("Row:")
        if count >= want:
            break
        time.sleep(3)
    return count


def pair():
    """Walks onboarding and the pairing screen of a fresh install. True once the PC shows the phone connected."""
    start_app()
    end = time.time() + 150
    typed_addr = typed_pin = False
    while time.time() < end and not dev.connected():
        nodes = dump()
        cont = find(nodes, "Continue")
        if cont:
            tap(cont)
        elif (b := find(nodes, "Don't allow")) or (b := find(nodes, "While using the app")):
            tap(b)
        elif find(nodes, "Check that your PC shows") and not typed_pin:
            pin = dev.pair_window() or dev.first_pin()
            box = next((n for n in nodes if n.desc.startswith("PIN,")), None)
            if box and pin:
                type_pin(box, pin)
                typed_pin = True
                time.sleep(1)
                tap_label("Pair", timeout=10, exact=True)
        elif find(nodes, "PC address") and not typed_addr:
            edit = next((n for n in nodes if "EditText" in n.cls), None)
            if edit:
                type_address(edit, "10.0.2.2:7710")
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
        crash = adb("logcat", "-d", "-b", "crash").splitlines()
        print("DEBUG crash log:", [l.split(": ", 1)[-1][:160] for l in crash[:14]], flush=True)
        print("DEBUG app abi/pid:", shell(f"pidof {PKG}").strip(), shell("getprop ro.product.cpu.abilist").strip(), flush=True)
        return False
    # The app now shows "Paired with ..." until Done is tapped.
    if visible("Paired with", 20):
        tap_label("Done", timeout=10, exact=True)
    return visible("Your PCs", 20)


def type_address(edit, text):
    """Character by character, checked against what the field shows: a fast `input text` can drop one."""
    for _ in range(4):
        tap(edit)
        for c in text:
            shell(f"input text {c}")
            time.sleep(0.3)
        if any("EditText" in n.cls and n.text == text for n in dump()):
            return
        for _ in range(len(text) + 6):
            shell("input keyevent 67")
    print("DEBUG the address was not typed right", flush=True)


def type_pin(box, pin):
    """Digit by digit, checked: a fast `input text` can drop a digit."""
    for _ in range(3):
        tap(box)
        for d in pin:
            shell(f"input text {d}")
            time.sleep(0.4)
        if any(n.desc.startswith("PIN, 6 of 6") for n in dump()):
            return
        for _ in range(8):
            shell("input keyevent 67")


def prepare():
    setup()
    ok = check("pairing", pair(), "the phone never showed as connected or Home never came up")
    if ok:
        shot("home")
    return ok


def reconnect(dropped=False, timeout=120):
    """Brings the app up and waits for the PC to show the phone connected. [dropped]: the app was stopped, so wait for the PC to notice first."""
    if dropped:
        dev.wait(lambda: not dev.connected(), 20)
    start_app()
    ok = dev.wait(dev.connected, timeout)
    time.sleep(4)
    return ok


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


def select_all():
    """Sets All through the screen and proves it: the PC must list at least the made-up pictures. Returns the rows, or None."""
    if not (open_photos() and choose("All photos and videos")):
        unproven("all-select", "could not select All through the Photos screen")
        return None
    time.sleep(3)
    shot("photos-all")
    # The store may still be scanning when the mode changes: ask again for a while before calling it empty.
    for _ in range(12):
        line, rows = listing()
        if "answer=List" in line and len(rows) >= len(IMAGES):
            break
        time.sleep(5)
    if not ("answer=List" in line and len(rows) >= len(IMAGES)):
        perms = shell(f"dumpsys package {PKG}").count("granted=true")
        unproven("all-select", f"{line} granted_entries={perms} screen={labels()}")
        return None
    return rows


def ids_by_name(rows):
    by_size = {r[2]: r[0] for r in rows}
    return {f: by_size.get(size) for f, size in BIG.items()}


SRC_LAT, SRC_LON = 10.5, 20.25  # the made-up source location


def rational(v):
    try:
        return float(v)
    except Exception:
        return None


def exif_gps_values(data):
    """The GPS values the file's Exif carries, as plain numbers and texts (made-up data)."""
    try:
        gps = Image.open(io.BytesIO(data)).getexif().get_ifd(0x8825)
    except Exception:
        return {}
    out = {}
    for k, name in ((1, "lat_ref"), (3, "lon_ref"), (5, "alt_ref"), (29, "date")):
        if k in gps:
            out[name] = str(gps[k])
    for k, name in ((2, "lat"), (4, "lon")):
        if k in gps and len(gps[k]) == 3:
            d, m, sec = (rational(x) for x in gps[k])
            out[name] = None if None in (d, m, sec) else round(d + m / 60 + sec / 3600, 6)
    if 6 in gps:
        out["alt"] = rational(gps[6])
    if 7 in gps:
        out["time"] = [rational(x) for x in gps[7]]
    return out


def diff_report(src, got):
    """Byte-for-byte comparison of the source with what arrived."""
    n = min(len(src), len(got))
    diffs = [i for i in range(n) if src[i] != got[i]]
    runs, start = [], None
    for i in diffs:
        if start is None or i != runs[-1][1] + 1:
            runs.append([i, i])
        else:
            runs[-1][1] = i
    zeroed = all(got[i] == 0 for i in diffs)
    return f"len_src={len(src)} len_got={len(got)} equal_len={len(src) == len(got)} differing_bytes={len(diffs)} runs={runs[:8]} all_differing_are_zero={zeroed}"


def recovered(data):
    """Which of the source's location values can still be found in the received bytes (EXIF numbers, XMP and atom texts)."""
    found = []
    v = exif_gps_values(data)
    if v.get("lat") is not None and abs(v["lat"] - SRC_LAT) < 1e-4:
        found.append("exif-lat")
    if v.get("lon") is not None and abs(v["lon"] - SRC_LON) < 1e-4:
        found.append("exif-lon")
    for needle, name in ((b"10,30.0N", "xmp-lat"), (b"20,15.0E", "xmp-lon"), (b"+10.5000", "atom-lat"), (b"020.2500", "atom-lon")):
        if needle in data:
            found.append(name)
    return found


def split_xmp(found):
    """Exif and atom values are checked; XMP values are a known limit: Android does not redact XMP."""
    return [f for f in found if not f.startswith("xmp")], [f for f in found if f.startswith("xmp")]


def measure_location(name, mode, ids, need_value=True):
    """Asks for the original of a tagged file, prints the table row and checks that none of the source's location values arrived."""
    media_id = ids.get(name)
    label = name.rsplit(".", 1)[0].replace("walk_", "")
    if not media_id:
        unproven(f"{mode}-{label}-source-location-not-recoverable", "the file is not in the list")
        return
    line, n = dev.ask(f"orig|{media_id}")
    if not is_bytes(line):
        check(f"{mode}-{label}-source-location-not-recoverable", False, line)
        return
    data = open(out_path(n, "{n}.bin"), "rb").read()
    src = open(f"{MEDIA}/big/{name}", "rb").read()
    left = recovered(data)
    print(f"TABLE format={label} mode={mode} api={API} redacted={'no' if data == src else 'yes'} values_in_received={exif_gps_values(data)} recoverable={left}", flush=True)
    print(f"TABLE-DIFF format={label} mode={mode} api={API} {diff_report(src, data)}", flush=True)
    left, xmp = split_xmp(left)
    if xmp:
        print(f"INFO known-limit {mode}-{label} api={API}: location in the XMP block arrives unchanged (Android does not redact XMP): {xmp}", flush=True)
    if label == "xmp":
        if not xmp:
            print(f"INFO known-limit {mode}-{label} api={API}: the XMP location no longer arrives: Android's behaviour changed", flush=True)
        return
    check(f"{mode}-{label}-source-location-not-recoverable", not left, f"recoverable={left}")


def check_original_pair(ids, tag):
    """Original of a plain picture (hash) and of the GPS picture (no location, same pixels)."""
    line, _ = dev.ask(f"orig|{ids['walk_a1.jpg']}")
    check(f"{tag}-original-hash", is_bytes(line) and f"sha={SHA['walk_a1.jpg'][:16]}" in line, line)
    for f in ("walk_gps.jpg", "walk_xmp.jpg", "walk_gpsx.jpg", "walk_gps.mp4"):
        if f in BIG:
            measure_location(f, tag, ids)
        else:
            skip(f"{tag}-{f.split('.')[0].replace('walk_', '')}-source-location-not-recoverable", "no tool on the runner wrote this made-up file")


def sender_reads_gps(uri):
    """What an app with photo access and no location permission sees when it reads [uri] itself, for a sender targeting 34 and one targeting 36."""
    out = {}
    for label, apk in (("target34", SENDER_APK), ("target36", SENDER36_APK)):
        if not apk or "Success" not in adb("install", "-r", "-t", apk, timeout=120):
            out[label] = None
            continue
        shell("pm grant test.walk.sender android.permission.READ_MEDIA_IMAGES")
        shell("pm grant test.walk.sender android.permission.READ_EXTERNAL_STORAGE")
        adb("logcat", "-c")
        shell(f"am start -n test.walk.sender/.S --es u {uri} --es m read")
        time.sleep(4)
        lines = [l.split("WalkSender", 1)[-1].strip() for l in adb("logcat", "-d", "-s", "WalkSender:*").splitlines() if "WalkSender" in l]
        out[label] = lines[-1] if lines else "no log line"
        adb("uninstall", "test.walk.sender")
    return out


# ---- parts ----------------------------------------------------------------------------------

def part_photos():
    if not prepare():
        return
    line, _ = dev.ask("list|")
    check("off-list-refused", "answer=NotAllowed" in line, line)
    line, _ = dev.ask("thumb|img:1|128")
    check("off-thumb-refused", "answer=NotAllowed" in line, line)
    line, _ = dev.ask("orig|img:1")
    check("off-original-refused", "answer=NotAllowed" in line, line)
    rows = select_all()
    if rows is None:
        return
    check("all-list", True)
    total = len(rows)
    ids = ids_by_name(rows)
    check("all-ids-found", all(v for k, v in ids.items() if k.endswith('.jpg')), str(ids))
    line, _ = dev.ask(f"thumb|{ids['walk_a1.jpg']}|128")
    check("all-thumb", is_bytes(line), line)
    probe = sender_reads_gps(f"content://media/external/images/media/{ids['walk_gps.jpg'].split(':')[1]}")
    print(f"TABLE-PROBE api={API} another app with photo access and no location permission reading the tagged picture: {probe}", flush=True)
    check_original_pair(ids, "all")
    # Mode change while connected: Off, then All again.
    open_photos()
    choose("Off")
    time.sleep(3)
    line, _ = dev.ask("list|")
    check("mode-off-while-connected", "answer=NotAllowed" in line, line)
    choose("All photos and videos")
    time.sleep(3)
    line, rows = listing()
    check("mode-all-again", "answer=List" in line and len(rows) == total, f"{line} expected={total}")
    # Limited: images and videos revoked, only the selection permission kept.
    if API >= 34:
        for p in READ_PERMS[:2]:
            shell(f"pm revoke {PKG} android.permission.{p}")
        shell(f"pm grant {PKG} android.permission.READ_MEDIA_VISUAL_USER_SELECTED")
        time.sleep(3)
        if not reconnect(dropped=True):
            unproven("limited-list-is-only-the-selection", "no connection after the permission change")
        else:
            open_photos()
            shot("photos-limited")
            line, rows = listing()
            check("limited-list-is-only-the-selection", "answer=List" in line and len(rows) < total, f"{line} total_before={total}")
        for p in READ_PERMS[:2]:
            shell(f"pm grant {PKG} android.permission.{p}")
        reconnect(dropped=True)
    else:
        skip("limited", f"API {API} has no partial photo access")
    # Access revoked while the PC reads: nothing may be served after the revoke.
    line, rows = listing()
    if not ("answer=List" in line and len(rows) == total):
        unproven("revoked-while-reading-serves-nothing", f"All was not back before the test: {line}")
        return
    first = rows[0][0]
    answers = []
    for i in range(8):
        if i == 3:
            for p in READ_PERMS:
                shell(f"pm revoke {PKG} android.permission.{p}")
        line, _ = dev.ask(f"thumb|{first}|128", timeout=20, retries=0)
        answers.append("Bytes" if "answer=Bytes" in line else "no")
    check("revoked-before-the-revoke-served", answers[:3] == ["Bytes"] * 3, str(answers))
    check("revoked-while-reading-serves-nothing", "Bytes" not in answers[3:], str(answers))


SELECTION = re.compile(r"^(Add( \(\d+\))?|Done|Open|Select)$|\d+ selected|(?<!\w)selected\b|deselect", re.I)


def selection_shown():
    """The picker shows that something is selected: a confirm button, a count, or a node marked selected."""
    return any(SELECTION.search(n.text) or SELECTION.search(n.desc) or (n.checked and "Chip" not in n.cls) for n in dump() if n.pkg != "com.android.systemui")


def pick_tiles(tiles):
    """Selects every tile. Which gesture selects depends on the picker (a finger as the touch screen reports it, `input` touches, a mouse click, a long press, on the label or the picture): the first that makes the picker show a selection is used for the rest, and printed."""
    def at(n, how, above, hold):
        x, y = n.center
        y -= (300 if n.text else 90) if above else 0
        if how == "raw":
            raw_touch(x, y, hold / 1000 if hold else 0.1)
        else:
            shell(f"input {how} swipe {x} {y} {x} {y} {hold}" if hold else f"input {how} tap {x} {y}")

    ways = [(f"{how} {name}", how, above, hold)
            for how in ("raw", "touchscreen", "mouse")
            for name, above, hold in (("tap", False, 0), ("tap-on-picture", True, 0), ("long-press", False, 900))]
    print("DEBUG touch device:", touch_info(), flush=True)
    use = None
    if selection_shown():
        print("DEBUG something already looks selected before the first tap", flush=True)
    for name, how, above, hold in ways:
        at(tiles[0], how, above, hold)
        time.sleep(2)
        if selection_shown():
            use = (name, how, above, hold)
            break
    print(f"DEBUG selecting gesture: {use[0] if use else 'none worked'}", flush=True)
    if not use:
        save_dump("picker-none-worked")
        print("DEBUG screen:", labels(), flush=True)
        use = ways[0]
    for n in tiles[1:]:
        at(n, use[1], use[2], use[3])
        time.sleep(0.6)
    print("DEBUG after selecting:", labels(), flush=True)


def pick_all():
    """Photo picker: selects every picture it shows and confirms. Returns the picker's package and how many it showed."""
    tap_label("Add photos", timeout=15)
    time.sleep(5)
    picker = re.sub(r".*\{\S+ \S+ (\S+?)/.*", r"\1", focus()).strip()
    shot("picker")
    nodes = dump()
    cands = [n for n in nodes if "icon_thumbnail" in n.rid or n.desc.lower().startswith(("photo taken", "video taken"))]
    if any(n.clickable for n in cands):
        cands = [n for n in cands if n.clickable]
    docs = [n for n in nodes if n.text.startswith("walk_") and n.text.endswith((".jpg", ".mp4"))]
    if "documentsui" in picker and docs:
        # Android 10 and 11 have no photo picker: the file picker is shown, rows are tapped by name.
        pick_tiles(docs)
        shot("picker-selected")
        tap_label("Open", timeout=8, exact=True) or tap_label("Select", timeout=3, exact=True)
        time.sleep(4)
        return picker, len(docs)

    def inside(a, b):  # a lies inside b (and is not the same box)
        return a.box != b.box and a.box[0] >= b.box[0] and a.box[1] >= b.box[1] and a.box[2] <= b.box[2] and a.box[3] <= b.box[3]

    # One tap per tile: a tile may show up as a container and a child with the same picture.
    thumbs, seen = [], set()
    for n in cands:
        if any(inside(m, n) for m in cands) or n.box in seen:
            continue
        seen.add(n.box)
        thumbs.append(n)
    pick_tiles(thumbs[:8])
    shot("picker-selected")
    if not (tap_label("Done", timeout=5, exact=True) or tap_rid("button_add", timeout=3) or tap_label("Add", timeout=5)):
        print("DEBUG picker screen:", labels(), flush=True)
    time.sleep(4)
    return picker, len(thumbs)


def part_chosen():
    if not prepare():
        return
    if not (open_photos() and choose("Only ones I choose")):
        unproven("chosen-select", "could not select the picker option")
        return
    picker, shown = pick_all()
    print(f"INFO picker={picker} thumbnails_shown={shown}", flush=True)
    check("chosen-picker-appeared", shown >= len(IMAGES), f"picker={picker} shown={shown}")
    shot("photos-chosen")
    line, rows = listing()
    if not ("answer=List" in line and len(rows) >= len(IMAGES)):
        unproven("chosen-list", f"{line} picked_shown={shown}")
        return
    check("chosen-list", True)
    n_before = len(rows)
    ids = ids_by_name(rows)
    check("chosen-ids-found", all(v for k, v in ids.items() if k.endswith('.jpg')), str(ids))
    line, _ = dev.ask(f"thumb|{ids['walk_a1.jpg']}|128")
    check("chosen-thumb", is_bytes(line), line)
    check_original_pair(ids, "chosen")
    stop_app()
    ok = reconnect(dropped=True)
    check("chosen-restart-reconnect", ok, "no connection after restart")
    line, rows = listing()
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
    ok = reconnect(dropped=True, timeout=180)
    check("chosen-reboot-reconnect", ok, "no connection after reboot")
    line, rows = listing()
    check("chosen-after-reboot", "answer=List" in line and len(rows) == n_before, f"{line} before={n_before}")


def make_files():
    d = os.path.join(DEV_DIR, "send-src")
    os.makedirs(d, exist_ok=True)
    open(f"{d}/small.txt", "wb").write(b"made up text\n" * 80)
    open(f"{d}/medium.bin", "wb").write(os.urandom(5_000_000))
    open(f"{d}/big.bin", "wb").write(os.urandom(300_000_000))
    return d


def downloads(prefix):
    return [l.strip() for l in shell("ls -a /sdcard/Download").splitlines() if prefix in l]


def part_files():
    if not prepare():
        return
    d = make_files()
    mime = "text/plain"
    a, _ = dev.ask(f"send|{d}/small.txt|walksame.txt|{mime}|11|0|2|0", retries=0)
    b, _ = dev.ask(f"send|{d}/small.txt|walksame.txt|{mime}|11|1|2|0", retries=0)
    time.sleep(3)
    check("files-two-with-one-name", "Saved" in a and "Saved" in b and len(downloads("walksame")) == 2, f"{a} | {b} | entries={len(downloads('walksame'))}")
    long_name = "L" * 300 + ".txt"
    line, _ = dev.ask(f"send|{d}/small.txt|{long_name}|{mime}|12|0|1|0", retries=0)
    time.sleep(3)
    names = downloads("LLLL")
    check("files-300-character-name", "Saved" in line and len(names) == 1 and len(names[0]) <= 255, f"{line} entries={len(names)} len={[len(n) for n in names]}")
    line, _ = dev.ask(f"send|{d}/medium.bin|walkcut.bin|application/octet-stream|13|0|1|1000000", retries=0)
    time.sleep(8)
    check("files-cut-halfway-leaves-nothing", "cut after" in line and not downloads("walkcut"), f"{line} entries={len(downloads('walkcut'))}")
    # Killed halfway: start the big file, crash the app, the leftover must go at the next start.
    n_big = dev.ask_nowait(f"send|{d}/big.bin|walkkill.bin|application/octet-stream|14|0|1|0")
    pending = False
    for _ in range(20):
        time.sleep(1)
        if downloads("walkkill"):
            pending = True
            break
    shell(f"am crash {PKG}")
    left = len(downloads("walkkill"))
    check("files-killed-halfway-had-a-pending-entry", pending and left >= 1, f"pending_seen={pending} entries_after_kill={left}")
    print("INFO big send:", dev.result(n_big, 60)[:160], flush=True)
    ok = reconnect(dropped=True)
    check("files-after-kill-reconnect", ok, "no connection after the kill")
    line, _ = dev.ask(f"send|{d}/small.txt|walkafter.txt|{mime}|15|0|1|0", retries=0)
    time.sleep(3)
    print("INFO app log:", logcat_counts("AnyLeapFiles")[-12:], flush=True)
    check("files-leftover-removed", not downloads("walkkill") and "Saved" in line, f"{line} leftovers={len(downloads('walkkill'))}")
    notes = shell("dumpsys notification --noredact").count("Files from")
    check("files-notice-posted", notes >= 1, f"notices={notes}")
    shell("rm -f /sdcard/Download/*walk* /sdcard/Download/LLLL*")


def part_share():
    if not prepare():
        return
    # Icons.
    dev.wait(lambda: re.search(r"DEV apps=\d+ launcher=[1-9]", dev.text()) is not None, 60)
    line, _ = dev.ask("icon|first|96")
    check("icon-launcher-app-gives-png", is_bytes(line) and "mime=image/png" in line, line)
    line, _ = dev.ask("icon|com.android.providers.media.module|96")
    check("icon-other-package-refused", "answer=NotAllowed" in line, line)
    rows = select_all()
    if rows is None:
        return
    n = int(rows[0][0].split(":")[1])
    uri = f"content://media/external/images/media/{n}"

    def files_now():
        return int((re.search(r"files=(\d+)", dev.last_status()) or [0, 0])[1])

    def start_sender(uri, extra=""):
        # A clean start: the sender's earlier screens (and the share screen in its task) are gone.
        shell("am force-stop test.walk.sender")
        shell("input keyevent 3")
        time.sleep(1)
        # NEW_TASK + CLEAR_TASK: the share screen of the earlier start sits in the sender's task and would be brought
        # to the front instead of starting the sender again.
        shell(f"am start -f 0x10008000 -n test.walk.sender/.S --es u {uri} {extra}")
        time.sleep(3)
        print("DEBUG top after sender start:", shell("dumpsys activity activities | grep -m2 -E 'topResumedActivity|mResumedActivity'").strip()[:300], flush=True)

    def sent_after(start, timeout=40):
        return dev.wait(lambda: files_now() > start, timeout)

    # A second test app (made-up package): first without any access, then with the photo permission.
    if not SENDER_APK:
        unproven("share-media-uri-from-app-without-access", "no test sender app was built")
        return
    out = adb("install", "-r", "-t", SENDER_APK, timeout=120)
    if "Success" not in out:
        unproven("share-media-uri-from-app-without-access", f"sender install: {out.strip()[-120:]}")
        return
    start = files_now()
    start_sender(uri)
    end = time.time() + 30
    while time.time() < end and not any(t in " | ".join(labels()) for t in ("not allowed to share", "Sent to", "Cancel")):
        time.sleep(2)
    shot("share-without-access")
    refused = "not allowed to share" in " | ".join(labels())
    time.sleep(6)
    if API >= 35:
        check("share-media-uri-from-app-without-access-refused", refused and files_now() == start, f"refused_text={refused} files_before={start} after={files_now()}")
    else:
        skip("share-media-uri-from-app-without-access", f"API {API}: the caller is unknown below API 35, only the countdown guards (by design)")
    print("DEBUG grant:", shell("pm grant test.walk.sender android.permission.READ_MEDIA_IMAGES").strip()[:120], shell("pm grant test.walk.sender android.permission.READ_EXTERNAL_STORAGE").strip()[:120], flush=True)
    print("DEBUG granted:", [l.strip() for l in shell("dumpsys package test.walk.sender").splitlines() if "READ_MEDIA_IMAGES" in l and "granted" in l], flush=True)
    time.sleep(2)
    # Direct start by an app that holds the photo permission, and the way a gallery shares: the share sheet.
    # The sender holds the photo permission but has no grant and does not say who it is: from Android 15 the
    # screen cannot tell what it may read, so it refuses; before, the caller is unknown and the countdown guards.
    start = files_now()
    start_sender(uri)
    if API >= 35:
        end = time.time() + 25
        while time.time() < end and "not allowed to share" not in " | ".join(labels()):
            time.sleep(2)
        check("share-media-uri-without-grant-from-app-hiding-its-identity-refused", "not allowed to share" in " | ".join(labels()) and files_now() == start, f"files_before={start} after={files_now()} screen={labels()}")
    else:
        check("share-media-uri-without-grant-from-app-hiding-its-identity-sent", sent_after(start), f"files_before={start} screen={labels()}")
    # The same sender, saying who it is: the photo permission of its uid counts.
    start = files_now()
    start_sender(uri, "--es i 1")
    check("share-media-uri-without-grant-from-app-with-photo-permission-sent", sent_after(start), f"files_before={start} screen={labels()}")
    start = files_now()
    start_sender(uri, "--es c 1")
    end = time.time() + 25
    while time.time() < end and files_now() == start:
        nodes = dump()
        if (b := find(nodes, "Send to PC", exact=True)):
            tap(b)
            time.sleep(2)
        elif (b := find(nodes, "Just once")):
            tap(b)
        else:
            if find(nodes, "Sharing image") or find(nodes, "Quick Share"):
                shell("input swipe 540 1900 540 700 300")
            time.sleep(2)
    shot("share-sheet")
    check("share-media-uri-through-the-share-sheet", sent_after(start, 30), f"files_before={start} screen={labels()}")


def part_many():
    if not prepare():
        return
    rows = select_all()
    if rows is None:
        return
    mode = "All, images and videos granted through the Photos screen"
    adb("push", os.path.join(MEDIA, "small"), "/sdcard/Pictures/walk2k", timeout=600)
    shell("content call --uri content://media --method scan_volume --arg external_primary", timeout=300)
    count = wait_indexed(2000 + len(BIG), 240)
    print(f"INFO many mode={mode} indexed={count}", flush=True)
    if count < 2000:
        unproven("many-2000-list", f"only {count} pictures were indexed")
        return
    reconnect()
    before = pss_kb()
    line, n = dev.ask("list|", timeout=180)
    after = pss_kb()
    size = os.path.getsize(out_path(n, "list-{n}.json")) if "answer=List" in line else 0
    ms = re.search(r"ms=(\d+)", line)
    check("many-2000-list", "answer=List" in line and got(line) >= 2000, f"{line} indexed={count}")
    print(f"INFO many items={got(line)} list_ms={ms[1] if ms else '?'} json_bytes={size} app_pss_kb_before={before} after={after}", flush=True)


def stat(name):
    return int((re.search(name + r"=(\d+)", dev.last_status()) or [0, 0])[1])


def part_extras():
    """What a release (shrunk) build must still do: the shell entry point, one notification, one Money batch."""
    if not prepare():
        return
    # The shell entry point the desktop starts over adb, by name: a shrunk build can drop it.
    path = shell(f"pm path {PKG}").strip().replace("package:", "")
    out = shell(f"CLASSPATH={path} app_process / dev.anyleap.companion.shell.EndDnd", timeout=60).strip()
    check("enddnd-answers-through-app_process", re.fullmatch(r"ended=\d+", out) is not None, out[:80])
    # One made-up notification from the shell: forwarded by default, so it reaches the PC.
    before = stat("notifs")
    shell("cmd notification post -S bigtext -t Walk walk-tag 'made-up walk text'")
    check("notification-reaches-the-pc", dev.wait(lambda: stat("notifs") > before, 40), f"notifs_before={before} now={stat('notifs')} {dev.last_status()}")
    # The Money queue answers a PC that asks: a batch arrives (rows cannot be counted here: the vault is Windows-only).
    check("money-batch-reaches-the-pc", dev.wait(lambda: stat("batches") >= 1, 40), dev.last_status())


def main():
    {"photos": part_photos, "chosen": part_chosen, "files": part_files, "share": part_share, "many": part_many, "extras": part_extras}[PART]()
    finish()


if __name__ == "__main__":
    main()
