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
import shutil
import subprocess
import sys
import time

from PIL import Image

from lib import *

APK, DEV_DIR, DEV_LOG, MEDIA, PART = sys.argv[1:6]
SENDER_APK = os.environ.get("WALK_SENDER_APK", "")
A11Y_APK = os.environ.get("WALK_A11Y_APK", "")
DEV_BIN = os.environ.get("WALK_DEV_BIN", "")
BUNDLE_DIR = os.environ.get("WALK_BUNDLE_DIR", "")
OTHER_KEY_APK = os.environ.get("WALK_OTHER_KEY_APK", "")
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


def pair(answer=True):
    """Walks onboarding and the pairing screen of a fresh install. True once the PC shows the phone connected.

    [answer]: on the question after pairing, turn Photos on and save; otherwise leave it with Back."""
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
                tap_label("Codes match, pair", timeout=10, exact=True)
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
    # The question after pairing stays until it is answered or left.
    if not visible("What may", 20):
        print("DEBUG no question after pairing:", labels(), flush=True)
        return False
    shot("question")
    if not answer:
        shell("input keyevent 4")
        return visible("Choose what this PC receives", 20)
    # Photos is pre-set off and the parts that browse them need it on.
    if not (tap_label("Send photos to", timeout=10) and tap_save()):
        print("DEBUG question screen:", labels(), flush=True)
        return False
    # Saving takes a moment: the card stops saying a choice is missing.
    return visible("Your PCs", 20) and dev.wait(lambda: not visible("Choose what this PC receives"), 20)


def tap_save():
    """"Save" is under the switches: on a small screen it has to be scrolled to."""
    for _ in range(4):
        if tap_label("Save", timeout=3, exact=True):
            return True
        shell("input swipe 540 1800 540 700 300")
    return False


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


def prepare(answer=True):
    setup()
    ok = check("pairing", pair(answer), "the phone never showed as connected or the PCs tab never came up")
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
    """Settings, then "Photos PCs may see"."""
    start_app()
    time.sleep(2)
    for _ in range(6):
        if visible("Off") and visible("All photos and videos"):
            return True
        if visible("Photos PCs may see"):
            tap_label("Photos PCs may see")
        elif not tap_label("Settings", timeout=3, exact=True):
            # A page without the tab bar.
            shell("input keyevent 4")
        time.sleep(1)
    ok = visible("Off", 15)
    if not ok:
        print("DEBUG screen:", labels(), flush=True)
        shot("settings-stuck")
    return ok


def open_pc_page():
    """The PCs tab, then the only PC's card. Unanswered, it opens the question: saved as pre-set (Photos off)."""
    start_app()
    time.sleep(2)
    for _ in range(6):
        if visible("Sent to this PC"):
            return True
        if visible("What may"):
            tap_save()
        elif visible("Choose what this PC receives"):
            tap_label("Choose what this PC receives")
        elif visible("Your PCs") and visible("AnyLeap-PC"):
            tap_label("AnyLeap-PC")
        elif not tap_label("PCs", timeout=3, exact=True):
            shell("input keyevent 4")
        time.sleep(1)
    print("DEBUG screen:", labels(), flush=True)
    shot("pc-page-stuck")
    return False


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
    # Android 11 does not redact what the system file picker hands over: accepted and documented, for Exif only.
    exif = [f for f in left if f.startswith("exif")]
    if mode == "chosen" and API <= 30 and exif:
        print(f"INFO known-limit {mode}-{label} api={API}: a picture picked through the system file picker keeps its Exif location: {exif} values={exif_gps_values(data)}", flush=True)
        left = [f for f in left if f not in exif]
        if not left:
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
    # The question after pairing is left unanswered here: the PC is sent nothing.
    if not prepare(answer=False):
        return
    shot("home-unanswered")
    # All photos allowed on the phone, but not sent to this PC yet: still refused.
    if not (open_photos() and choose("All photos and videos")):
        unproven("unanswered-pc-is-sent-nothing", "could not select All through Settings")
        return
    time.sleep(3)
    line, _ = dev.ask("list|")
    check("unanswered-pc-is-sent-nothing", "answer=NotAllowed" in line, line)
    choose("Off")
    shell("input keyevent 4")
    if not check("pc-page-turns-photos-on", open_pc_page() and tap_label("Send photos to", timeout=10), "no PC page"):
        return
    time.sleep(2)
    shot("pc-page")
    check("pc-page-names-the-missing-photos", visible("No photos are shared yet", 10), str(labels()))
    shell("input keyevent 4")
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


SEL_COUNT = re.compile(
    r"\b(?:Add|Done|Open|Select)\s*\((\d+)\)|\b(\d+)\s+(?:\w+\s+){0,3}selected\b|\bselected\s*\(?(\d+)\)?",
    re.I,
)


def selected_count(nodes=None):
    """Number of selected items shown by a confirm button with a count, a selected count, or a bare count next to Deselect all/Done (0 if none)."""
    if nodes is None:
        nodes = dump()
    best = 0
    has_deselect = False
    has_done = False
    bare_nums = []
    for n in nodes:
        if n.pkg == "com.android.systemui":
            continue
        for s in (n.text, n.desc):
            low = s.strip().lower()
            if low == "deselect all":
                has_deselect = True
            elif low == "done":
                has_done = True
            for m in SEL_COUNT.finditer(s):
                num = int(next(g for g in m.groups() if g is not None))
                if num > best:
                    best = num
            if n.text.strip().isdigit() and int(n.text.strip()) > 0:
                bare_nums.append(int(n.text.strip()))
    if best == 0 and has_deselect and has_done and bare_nums:
        best = max(bare_nums)
    return best


def selection_shown(nodes=None):
    """A real selection is shown: a confirm button with a count, or a selected count."""
    return selected_count(nodes) > 0


def snap(name):
    """Saves both the XML hierarchy dump and screenshot, and returns the parsed nodes."""
    shot(name)
    save_dump(name)
    nodes = dump()
    sc = selected_count(nodes)
    focused = [(n.cls.split(".")[-1], n.rid.split("/")[-1], n.text or n.desc, n.box) for n in nodes if n.focused and n.pkg != "com.android.systemui"]
    print(f"DEBUG snap[{name}]: selected_count={sc} focused={focused[:3]} labels={sorted({n.text or n.desc for n in nodes if (n.text or n.desc)})[:25]}", flush=True)
    return nodes


def current_pkg():
    return re.sub(r".*\{\S+ \S+ (\S+?)/.*", r"\1", focus()).strip()


def tile_is_selected(tile, nodes):
    """True if a 'Selected' badge node lies inside the tile's bounds."""
    x1, y1, x2, y2 = tile.box
    for n in nodes:
        if n.desc.lower() == "selected" or n.text.lower() == "selected":
            cx, cy = n.center
            if x1 <= cx <= x2 and y1 <= cy <= y2:
                return True
    return False


def pick_tiles_a11y(nodes, kind, action="click", up=0):
    """Runs an accessibility action on tile nodes matched by bounds from the snapshot."""
    results = []
    for n in nodes:
        if n.box == (0, 0, 0, 0):
            continue
        cur = dump()
        if action == "click" and tile_is_selected(n, cur):
            print(f"DEBUG a11y[{kind}] skip already-selected {n.box}", flush=True)
            continue
        bstr = f"[{n.box[0]},{n.box[1]}][{n.box[2]},{n.box[3]}]"
        out = a11y_run(op="act", action=action, by="bounds", val=bstr, up=up, auto_parent="true" if action == "click" else "false")
        results.append((bstr, out[-1] if out else ""))
        print(f"DEBUG a11y[{kind}] {action} up={up} {bstr}: {out[-1] if out else 'empty'}", flush=True)
        time.sleep(0.5)
    return results


def probe_documentsui(docs, a11y_ok):
    """API 30 file picker (com.google.android.documentsui): non-tap, non-SPACE multi-select attempts with dump+shot after each."""
    nodes = snap("probe-docs-0-initial")
    if current_pkg() != "com.google.android.documentsui":
        print(f"DEBUG docs: left picker early ({current_pkg()})", flush=True)
        return "left-early"

    # Attempt 1: check More options menu for Select all.
    if a11y_ok:
        out = a11y_run(op="act", action="click", by="desc", val="More options", auto_parent="true")
        print(f"DEBUG docs open menu via a11y: {out[-1] if out else 'empty'}", flush=True)
    else:
        tap_label("More options", timeout=3)
    time.sleep(1.5)
    nodes = snap("probe-docs-1-menu")
    if find(nodes, "Select all"):
        if a11y_ok:
            a11y_run(op="act", action="click", by="text", val="Select all", auto_parent="true")
        else:
            tap_label("Select all", timeout=2)
        time.sleep(2)
        nodes = snap("probe-docs-1-menu-select-all")
        if selected_count(nodes) > 0:
            return "menu-select-all"
    elif current_pkg() == "com.google.android.documentsui":
        shell("input keyevent 4")  # close menu
        time.sleep(1)

    # Attempt 2: move focus onto an item_root inside dir_list.
    def focus_an_item():
        for step in range(14):
            cur_nodes = dump()
            if any(n.focused and "item_root" in n.rid for n in cur_nodes):
                return True
            key = 20 if step < 8 else (61 if step < 12 else 22)
            shell(f"input keyevent {key}")
            time.sleep(0.4)
        return any(n.focused and ("item_root" in n.rid or n.text.startswith("walk_")) for n in dump())

    focused_item = focus_an_item()
    print(f"DEBUG docs focused_item={focused_item}", flush=True)
    nodes = snap("probe-docs-2-focused")

    # Attempt 3: Ctrl+A with EV_MSC scan codes while an item_root is focused.
    ok_ca, msg_ca = send_ctrl_a()
    print(f"DEBUG docs attempt Ctrl+A: sent={ok_ca} ({msg_ca})", flush=True)
    time.sleep(2)
    nodes = snap("probe-docs-3-ctrla")
    if selected_count(nodes) > 0:
        return "ctrl+a"
    if current_pkg() != "com.google.android.documentsui":
        return "ctrl+a-left-picker"

    # Attempt 4: long-press DPAD_CENTER and long-press ENTER (do NOT send SPACE: Round 1 showed SPACE returns 1 item and closes the picker).
    for label, cmd in (
        ("dpad-center-long", "input keyevent --longpress 23"),
        ("enter-long", "input keyevent --longpress 66"),
    ):
        if current_pkg() != "com.google.android.documentsui":
            return f"left-before-{label}"
        shell(cmd)
        time.sleep(2)
        nodes = snap(f"probe-docs-4-{label}")
        if selected_count(nodes) > 0:
            return label

    # Attempt 5: accessibility ACTION_SELECT and ACTION_LONG_CLICK on the first item_root.
    if a11y_ok and current_pkg() == "com.google.android.documentsui":
        roots = [n for n in dump() if "item_root" in n.rid and n.box != (0, 0, 0, 0)]
        target = roots[0] if roots else docs[0]
        bstr = f"[{target.box[0]},{target.box[1]}][{target.box[2]},{target.box[3]}]"
        for action in ("select", "longclick"):
            if current_pkg() != "com.google.android.documentsui":
                return f"left-before-a11y-{action}"
            out = a11y_run(op="act", action=action, by="bounds", val=bstr, up=0)
            print(f"DEBUG docs a11y {action} {bstr}: {out[-1] if out else 'empty'}", flush=True)
            time.sleep(2)
            nodes = snap(f"probe-docs-5-a11y-{action}")
            if selected_count(nodes) > 0:
                return f"a11y-{action}"

    # Attempt 6: check List view (may expose checkboxes or Select all menu item).
    if a11y_ok and current_pkg() == "com.google.android.documentsui":
        lv = find(dump(), "List view")
        if lv:
            out = a11y_run(op="act", action="click", by="desc", val="List view", auto_parent="true")
            print(f"DEBUG docs list view via a11y: {out[-1] if out else 'empty'}", flush=True)
            time.sleep(1.5)
            nodes = snap("probe-docs-6-list-view")
            # Try Ctrl+A in list view as well.
            shell("input keyevent 20")
            time.sleep(0.4)
            send_ctrl_a()
            time.sleep(1.5)
            nodes = snap("probe-docs-6-list-ctrla")
            if selected_count(nodes) > 0:
                return "list-ctrl+a"
    return "none"


def select_rest_documentsui(how, a11y_ok):
    """After selection mode starts in documentsui, select all remaining files (including below the fold)."""
    if selected_count() >= len(BIG):
        return
    # Try More options -> Select all first.
    if tap_label("More options", timeout=2):
        time.sleep(1)
        if tap_label("Select all", timeout=2):
            time.sleep(2)
            if selected_count() >= len(BIG):
                return
        else:
            shell("input keyevent 4")
            time.sleep(0.5)
    # Try Ctrl+A.
    send_ctrl_a()
    time.sleep(1.5)
    if selected_count() >= len(BIG):
        return
    # Otherwise arrow through the grid and press the working select key, scrolling down for the 7th item.
    if how == "space":
        seen_boxes = set()
        for step in range(16):
            cur = dump()
            if selected_count(cur) >= len(BIG):
                break
            foc = next((n for n in cur if n.focused and "item_root" in n.rid), None)
            if foc and foc.box not in seen_boxes:
                # Only toggle if this tile is not already marked selected.
                if not foc.selected:
                    shell("input keyevent 62")
                    time.sleep(0.5)
                seen_boxes.add(foc.box)
            shell("input keyevent 22" if step % 2 == 0 else "input keyevent 20")
            time.sleep(0.4)
    elif a11y_ok and how.startswith("a11y-"):
        act = how.split("-", 1)[1]
        for _ in range(2):
            cur = dump()
            roots = [n for n in cur if "item_root" in n.rid and n.box != (0, 0, 0, 0) and not n.selected]
            for r in roots:
                if selected_count() >= len(BIG):
                    break
                bstr = f"[{r.box[0]},{r.box[1]}][{r.box[2]},{r.box[3]}]"
                a11y_run(op="act", action=act, by="bounds", val=bstr, up=0)
                time.sleep(0.4)
            if selected_count() >= len(BIG):
                break
            shell("input swipe 540 1800 540 800 300")
            time.sleep(1.5)


def probe_modern_picker(tiles, a11y_ok, picker):
    """Selects every tile in com.google.android.photopicker via live accessibility ACTION_CLICK.

    Does not dismiss the onboarding banner (dismissing it reveals a second banner and shifts the grid).
    Re-dumps before every tile and matches unselected tiles live by description, falling back to the
    freshly dumped bounds if needed. On not_found, re-dumps and retries up to a 30 s total retry budget
    instead of stopping at the first miss.
    """
    if not (a11y_ok and tiles):
        return "none"
    init_nodes = snap("probe-pp-0-initial")
    init_tiles = photo_tiles(init_nodes)
    want = min(len(init_tiles) if init_tiles else len(tiles), 8)
    retry_budget = 30.0
    retry_spent = 0.0
    step = 0
    while step < want * 3:
        if current_pkg() != picker:
            print(f"DEBUG pp left picker before step#{step} ({current_pkg()})", flush=True)
            break
        cur_nodes = dump()
        before = selected_count(cur_nodes)
        if before >= want:
            break
        cur_tiles = photo_tiles(cur_nodes)
        target = next((t for t in cur_tiles if not tile_is_selected(t, cur_nodes)), None)
        if not target:
            if retry_spent >= retry_budget:
                print(f"DEBUG pp step#{step}: no unselected tile found after {retry_spent:.1f}s (before={before}, want={want})", flush=True)
                snap(f"probe-pp-stuck-{step}")
                break
            t0 = time.time()
            time.sleep(1.0)
            retry_spent += time.time() - t0
            step += 1
            continue
        out = a11y_run(op="act", action="click", by="media_tile", val="media", index=0, auto_parent="true", only_unselected="true")
        time.sleep(0.8)
        after = selected_count()
        print(f"DEBUG pp tile#{before} media_tile before={before} after={after} desc={target.desc[:40]!r} act={out[-1] if out else 'empty'}", flush=True)
        if after > before:
            step += 1
            continue
        # Retry with the freshly dumped bounds of the same unselected tile.
        t_retry = time.time()
        fresh_nodes = dump()
        fresh_target = next((t for t in photo_tiles(fresh_nodes) if not tile_is_selected(t, fresh_nodes)), None)
        if fresh_target:
            bstr = f"[{fresh_target.box[0]},{fresh_target.box[1]}][{fresh_target.box[2]},{fresh_target.box[3]}]"
            out2 = a11y_run(op="act", action="click", by="bounds", val=bstr, up=0, auto_parent="true", only_unselected="true")
            time.sleep(0.8)
            after2 = selected_count()
            print(f"DEBUG pp tile#{before} bounds-retry {bstr} before={before} after={after2} act={out2[-1] if out2 else 'empty'}", flush=True)
            if after2 > before:
                step += 1
                continue
        retry_spent += time.time() - t_retry
        if retry_spent >= retry_budget:
            print(f"DEBUG pp tile#{before} exhausted {retry_spent:.1f}s retry budget (selected={selected_count()}, want={want})", flush=True)
            snap(f"probe-pp-stuck-{before}")
            break
        t_sleep = time.time()
        time.sleep(1.0)
        retry_spent += time.time() - t_sleep
        step += 1
    return "a11y-media-tile" if selected_count() > 0 else "none"


def photo_tiles(nodes):
    cands = [n for n in nodes if "icon_thumbnail" in n.rid or n.desc.lower().startswith(("photo taken", "video taken"))]
    if any(n.clickable for n in cands):
        cands = [n for n in cands if n.clickable]

    def inside(a, b):  # a lies inside b (and is not the same box)
        return a.box != b.box and a.box[0] >= b.box[0] and a.box[1] >= b.box[1] and a.box[2] <= b.box[2] and a.box[3] <= b.box[3]

    # One entry per tile: a tile may show up as a container and a child with the same picture.
    thumbs, seen = [], set()
    for n in cands:
        if any(inside(m, n) for m in cands) or n.box in seen:
            continue
        seen.add(n.box)
        thumbs.append(n)
    return thumbs


def pick_tiles(tiles, picker=""):
    """Selects every tile using the picker-appropriate method, verifying a real selected count."""
    a11y_ok = ensure_a11y(A11Y_APK)
    if "documentsui" in picker:
        how = probe_documentsui(tiles, a11y_ok)
        print(f"DEBUG selecting method: {how}", flush=True)
        if how not in ("none", "left-early", "ctrl+a-left-picker"):
            select_rest_documentsui(how, a11y_ok)
        nodes = snap("picker-after-select")
        print(f"DEBUG after selecting count={selected_count(nodes)}: {labels()}", flush=True)
        return

    # Classic MediaProvider picker (API 34 and sometimes API 36): restore the known-working `touchscreen tap`.
    if "providers.media.module" in picker:
        if selection_shown():
            print("DEBUG unexpected selection shown before first tap", flush=True)
        x, y = tiles[0].center
        shell(f"input touchscreen tap {x} {y}")
        time.sleep(2)
        if selection_shown():
            print("DEBUG selecting gesture: touchscreen tap", flush=True)
            for n in tiles[1:]:
                nx, ny = n.center
                shell(f"input touchscreen tap {nx} {ny}")
                time.sleep(0.6)
            nodes = snap("picker-after-select")
            print(f"DEBUG after selecting count={selected_count(nodes)}: {labels()}", flush=True)
            return
        print("DEBUG media.module touchscreen tap did not show a selection count; running non-tap probe", flush=True)

    # Modern photopicker (API 36) or fallback if media.module did not respond to touchscreen tap.
    how = probe_modern_picker(tiles, a11y_ok, picker)
    print(f"DEBUG selecting method: {how}", flush=True)
    if how == "a11y-media-tile":
        nodes = snap("picker-after-select")
        print(f"DEBUG after selecting count={selected_count(nodes)}: {labels()}", flush=True)
        return
    if how.startswith("a11y-"):
        parts = how.split("-")
        action = parts[1]
        up = int(parts[2][2:]) if len(parts) > 2 and parts[2].startswith("up") else 0
        # Re-read current tile boxes (banner dismissal may have shifted them).
        cur_tiles = photo_tiles(dump())
        use_tiles = cur_tiles if cur_tiles else tiles
        pick_tiles_a11y(use_tiles[:8], picker, action=action, up=up)
    elif how.startswith("key-"):
        key = {"key-enter": 66, "key-space": 62, "key-dpad-center": 23}[how]
        seen = set()
        for n in dump():
            if n.focused and n.pkg != "com.android.systemui":
                seen.add(n.box)
        for _ in range(18):
            if selected_count() >= len(tiles):
                break
            moved = False
            for nav in (22, 20, 21):  # RIGHT, DOWN, LEFT
                shell(f"input keyevent {nav}")
                time.sleep(0.4)
                foc = [n for n in dump() if n.focused and (n.desc.lower().startswith(("photo taken", "video taken")) or "icon_thumbnail" in n.rid)]
                if foc and foc[0].box not in seen:
                    seen.add(foc[0].box)
                    shell(f"input keyevent {key}")
                    time.sleep(0.6)
                    moved = True
                    break
            if not moved:
                break
    nodes = snap("picker-after-select")
    print(f"DEBUG after selecting count={selected_count(nodes)}: {labels()}", flush=True)


def pick_all():
    """Photo picker: selects every picture it shows and confirms. Returns the picker's package and how many it showed."""
    tap_label("Add photos", timeout=15)
    time.sleep(5)
    picker = current_pkg()
    shot("picker")
    nodes = dump()
    docs = [n for n in nodes if n.text.startswith("walk_") and n.text.endswith((".jpg", ".mp4"))]
    if "documentsui" in picker and docs:
        # Android 10 and 11 have no photo picker: the file picker is shown.
        pick_tiles(docs, picker)
        sc = selected_count()
        shot("picker-selected")
        if sc > 0:
            confirmed = False
            if ensure_a11y(A11Y_APK):
                out = a11y_run(op="act", action="click", by="rid", val="action_menu_select", auto_parent="true")
                print(f"DEBUG docs confirm action_menu_select via a11y: {out[-1] if out else 'empty'}", flush=True)
                confirmed = any("ACT ok=true" in l for l in out)
            if not confirmed:
                if not (tap_label("Select", timeout=5, exact=True) or tap_rid("action_menu_select", timeout=3) or tap_label("Open", timeout=5, exact=True)):
                    print("DEBUG documentsui confirm missing:", labels(), flush=True)
            time.sleep(4)
        return picker, max(len(docs), sc)

    thumbs = photo_tiles(nodes)
    if thumbs:
        pick_tiles(thumbs[:8], picker)
    else:
        print("DEBUG no thumbnails found:", labels(), flush=True)
    sc = selected_count()
    shot("picker-selected")
    if sc > 0:
        confirmed = False
        if "photopicker" in picker and ensure_a11y(A11Y_APK):
            out = a11y_run(op="act", action="click", by="text", val="Done", auto_parent="true")
            print(f"DEBUG pp confirm Done via a11y: {out[-1] if out else 'empty'}", flush=True)
            confirmed = any("ACT ok=true" in l for l in out)
        if not confirmed:
            if not (tap_label("Done", timeout=5, exact=True) or tap_rid("button_add", timeout=3) or tap_label("Add", timeout=5)):
                print("DEBUG picker confirm missing:", labels(), flush=True)
        time.sleep(4)
    return picker, max(len(thumbs), sc)


def part_chosen():
    if not prepare():
        return
    if not (open_photos() and choose("Only ones I choose")):
        unproven("chosen-select", "could not select the picker option")
        return
    picker, shown = pick_all()
    print(f"INFO picker={picker} thumbnails_shown={shown}", flush=True)
    check("chosen-picker-appeared", shown >= len(IMAGES), f"picker={picker} shown={shown}")
    save_dump("photos-chosen")
    shot("photos-chosen")
    for _ in range(4):
        line, rows = listing()
        if "answer=List" in line and len(rows) >= len(IMAGES):
            break
        time.sleep(3)
    if not ("answer=List" in line and len(rows) >= len(IMAGES)):
        print("DEBUG photos-chosen screen:", labels(), flush=True)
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
    if API >= 31:
        check("share-media-uri-from-app-without-access-refused", refused and files_now() == start, f"refused_text={refused} files_before={start} after={files_now()}")
    else:
        skip("share-media-uri-from-app-without-access", f"API {API}: known limit, nothing shows who may read below Android 12, only the countdown guards")

    def refused_start(uri, extra, label):
        """A start that must send nothing: the system refuses it, or the share screen refuses the item."""
        shell("logcat -c")
        start = files_now()
        start_sender(uri, extra)
        end = time.time() + 25
        while time.time() < end and "not allowed to share" not in " | ".join(labels()) and "start failed" not in shell("logcat -d -s WalkSender:I"):
            time.sleep(2)
        time.sleep(6)
        sender_log = shell("logcat -d -s WalkSender:I")
        system_refused = "start failed SecurityException" in sender_log
        screen_refused = "not allowed to share" in " | ".join(labels())
        print(f"INFO forged-grant {label}: system_refused_the_start={system_refused} companion_refused_the_item={screen_refused}", flush=True)
        return start, system_refused, screen_refused, sender_log.strip()[-160:]

    # A second photo, for the shares of several files.
    second = next((v.split(":")[1] for f, v in ids_by_name(rows).items() if f.endswith(".jpg") and v and v != rows[0][0]), None)
    uri2 = f"content://media/external/images/media/{second}"
    # The sender asks for a read grant of a media uri for the Companion, which holds the photo permission itself
    # (All mode): the system must refuse the start or the Companion the item. Nothing may reach the PC. The store
    # answers "granted" to any app for the thumbnail shapes, so for those only the Companion's rule can refuse.
    for label, target in (("photo", uri), ("thumbnail-path", f"{uri}/thumbnail"), ("thumbnail-row", f"content://media/external/images/thumbnails/{n}")):
        start, system_refused, screen_refused, sender_log = refused_start(target, "--es f 1", label)
        if label == "photo" and API <= 30:
            # Android 11 never asks the store about a grant (UriGrantsManagerService ENABLE_DYNAMIC_PERMISSIONS=false),
            # and the Companion asks for no proof there: only the countdown guards. Not a pass.
            print(f"INFO known-limit share-{label}-forged-read-grant api={API}: photo_sent={files_now() > start} system_refused_the_start={system_refused}: any app can grant a media uri on this Android version", flush=True)
            continue
        check(f"share-{label}-with-forged-read-grant-from-app-without-access-refused", (system_refused or screen_refused) and files_now() == start, f"files_before={start} after={files_now()} sender_log={sender_log}")
    if second is None:
        unproven("share-two-media-uris", "no second photo row")
    elif API <= 30:
        print(f"INFO known-limit share-two-forged-read-grant api={API}: not run, any app can grant a media uri on this Android version", flush=True)
    else:
        start, system_refused, screen_refused, sender_log = refused_start(uri, f"--es u2 {uri2} --es f 1", "two-photos")
        check("share-two-media-uris-with-forged-read-grant-from-app-without-access-refused", (system_refused or screen_refused) and files_now() == start, f"files_before={start} after={files_now()} sender_log={sender_log}")
    print("DEBUG grant:", shell("pm grant test.walk.sender android.permission.READ_MEDIA_IMAGES").strip()[:120], shell("pm grant test.walk.sender android.permission.READ_EXTERNAL_STORAGE").strip()[:120], flush=True)
    print("DEBUG granted:", [l.strip() for l in shell("dumpsys package test.walk.sender").splitlines() if "READ_MEDIA_IMAGES" in l and "granted" in l], flush=True)
    time.sleep(2)
    # Direct start by an app that holds the photo permission, and the way a gallery shares: the share sheet.
    def screen_refuses(name, extra):
        start = files_now()
        start_sender(uri, extra)
        end = time.time() + 25
        while time.time() < end and "not allowed to share" not in " | ".join(labels()):
            time.sleep(2)
        time.sleep(3)
        check(name, "not allowed to share" in " | ".join(labels()) and files_now() == start, f"files_before={start} after={files_now()} screen={labels()}")

    # The sender holds the photo permission but has no grant and does not say who it is: from Android 12 the
    # screen cannot tell what it may read, so it refuses; before, nothing is proven and the countdown guards.
    start = files_now()
    if API >= 31:
        screen_refuses("share-media-uri-without-grant-from-app-hiding-its-identity-refused", "")
    else:
        start_sender(uri)
        check("share-media-uri-without-grant-from-app-hiding-its-identity-sent", sent_after(start), f"files_before={start} screen={labels()}")
    # The control for the forged cases above: with the photo permission the same start is a share that goes.
    start = files_now()
    start_sender(uri, "--es f 1")
    check("share-media-uri-with-read-grant-from-app-with-photo-permission-sent", sent_after(start), f"files_before={start} screen={labels()}")
    # The same sender, saying who it is: from Android 15 the photo permission of its uid counts. Android 14
    # takes the identity option but the screen has no caller to ask; Android 11 and lower ask for nothing.
    if 31 <= API <= 34:
        screen_refuses("share-media-uri-without-grant-from-app-with-photo-permission-refused", "--es i 1")
    else:
        start = files_now()
        start_sender(uri, "--es i 1")
        check("share-media-uri-without-grant-from-app-with-photo-permission-sent", sent_after(start), f"files_before={start} screen={labels()}")
    # A plain share, the extra only: the system makes the clip and adds the grant.
    start = files_now()
    start_sender(uri, "--es p 1")
    check("share-media-uri-plain-sent", sent_after(start), f"files_before={start} screen={labels()}")
    if second is not None:
        start = files_now()
        start_sender(uri, f"--es u2 {uri2} --es p 1")
        check("share-two-media-uris-plain-sent", dev.wait(lambda: files_now() >= start + 2, 40), f"files_before={start} after={files_now()} screen={labels()}")

    def share_sheet(name, extra):
        start = files_now()
        start_sender(uri, extra)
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
        shot(name)
        check(name, sent_after(start, 30), f"files_before={start} screen={labels()}")

    share_sheet("share-media-uri-through-the-share-sheet", "--es c 1")
    share_sheet("share-media-uri-plain-through-the-share-sheet", "--es c 1 --es p 1")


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
    # A made-up automatic rule of the test app, switched on: the helper must end it.
    def zen():
        return shell("settings get global zen_mode").strip()

    if not SENDER_APK or "Success" not in adb("install", "-r", "-t", SENDER_APK, timeout=120):
        unproven("enddnd-ends-a-running-rule", "no test sender app")
    else:
        shell("cmd notification allow_dnd test.walk.sender")
        shell("logcat -c")
        shell("am start -n test.walk.sender/.S --es m dnd")
        dev.wait(lambda: zen() != "0", 20)
        before = zen()
        if before in ("0", ""):
            unproven("enddnd-ends-a-running-rule", f"the rule did not turn Do Not Disturb on: zen={before} log={shell('logcat -d -s WalkSender:I').strip()[-160:]}")
        else:
            out = shell(f"CLASSPATH={path} app_process / dev.anyleap.companion.shell.EndDnd", timeout=60).strip()
            dev.wait(lambda: zen() == "0", 10)
            after = zen()
            check("enddnd-ends-a-running-rule", out == "ended=1" and after == "0", f"answer={out[:80]} zen_before={before} zen_after={after}")
        adb("uninstall", "test.walk.sender")
    # One made-up notification from the shell: forwarded by default, so it reaches the PC.
    before = stat("notifs")
    shell("cmd notification post -S bigtext -t Walk walk-tag 'made-up walk text'")
    check("notification-reaches-the-pc", dev.wait(lambda: stat("notifs") > before, 40), f"notifs_before={before} now={stat('notifs')} {dev.last_status()}")
    # The Money queue answers a PC that asks: a batch arrives (rows cannot be counted here: the vault is Windows-only).
    check("money-batch-reaches-the-pc", dev.wait(lambda: stat("batches") >= 1, 40), dev.last_status())


def part_install():
    """A clean emulator without the Companion goes to a paired phone, installed and opened by the PC code."""
    for k in ("window_animation_scale", "transition_animation_scale", "animator_duration_scale"):
        shell(f"settings put global {k} 0")
    shell("input keyevent 82")
    pm_before = shell(f"pm path {PKG}").strip()
    if not check("install-starts-missing", pm_before == "", f"already installed: {pm_before[:120]}"):
        return
    if not (SERIAL.startswith("emulator-") and DEV_BIN and os.path.exists(DEV_BIN) and BUNDLE_DIR and os.path.isdir(BUNDLE_DIR)):
        unproven("install-pc-test-passed", f"serial={SERIAL!r} dev_bin={DEV_BIN!r} bundle={BUNDLE_DIR!r}")
        return
    adb_bin = shutil.which("adb")
    if not adb_bin:
        unproven("install-pc-test-passed", "adb not found on PATH")
        return
    test_name = "phone_link::install::tests::on_an_emulator_missing_to_current_then_a_signature_clash_leaves_the_app"
    env = os.environ.copy()
    env["ANYLEAP_E2E_SERIAL"] = SERIAL
    env["ANYLEAP_ADB"] = adb_bin
    env["ANYLEAP_E2E_APK"] = BUNDLE_DIR
    if OTHER_KEY_APK and os.path.exists(OTHER_KEY_APK):
        env["ANYLEAP_E2E_OTHER_KEY_APK"] = OTHER_KEY_APK
    p = subprocess.run(
        [DEV_BIN, "--ignored", "--exact", test_name, "--nocapture"],
        env=env,
        capture_output=True,
        text=True,
        timeout=300,
    )
    out = (p.stdout or "") + (p.stderr or "")
    for line in out.splitlines():
        print(f"INFO pc-test: {line[:200]}", flush=True)
    ran_one = bool(re.search(r"^running 1 test$", out, re.M))
    passed_one = bool(re.search(r"^test result: ok\. 1 passed; 0 failed;", out, re.M))
    ok = p.returncode == 0 and ran_one and passed_one
    if not check("install-pc-test-passed", ok, f"rc={p.returncode} ran_one={ran_one} passed_one={passed_one}"):
        return
    meta_path = os.path.join(BUNDLE_DIR, "output-metadata.json")
    meta = json.load(open(meta_path))
    want_code = int(meta["elements"][0]["versionCode"])
    want_name = str(meta["elements"][0]["versionName"]).strip()
    pm_after = shell(f"pm path {PKG}").strip()
    codes = shell(f"pm list packages --show-versioncode {PKG}").strip()
    dump_pkg = shell(f"dumpsys package {PKG}")
    code_ok = any(l.strip() == f"package:{PKG} versionCode:{want_code}" for l in codes.splitlines())
    name_ok = any(l.strip() == f"versionName={want_name}" for l in dump_pkg.splitlines())
    print(f"INFO installed want_code={want_code} want_name={want_name} codes={codes!r} pm_path_set={bool(pm_after)}", flush=True)
    if not check("install-bundled-version", bool(pm_after) and code_ok and name_ok, f"codes={codes!r} name_ok={name_ok}"):
        return
    opened = False
    end = time.time() + 20
    while time.time() < end:
        if PKG in focus():
            opened = True
            break
        time.sleep(1)
    shot("install-opened")
    check("install-opened-by-pc", opened, f"focus={focus().strip()[:160]}")
    # Same two required onboarding permissions setup() grants; no adb install is run.
    if API >= 33:
        shell(f"pm grant {PKG} android.permission.POST_NOTIFICATIONS")
    shell(f"cmd notification allow_listener {PKG}/{PKG}.platform.CompanionNotificationListener")
    # Pause and resume the already-installed app so OnboardingScreen re-reads the grants.
    shell("input keyevent 3")
    time.sleep(1)
    paired = pair()
    shot("install-paired")
    check("install-pairing", paired, "the phone never showed as connected or Home never came up")
    check("install-connected", dev.connected(), f"status={dev.last_status()}")
    codes_after = shell(f"pm list packages --show-versioncode {PKG}").strip()
    check("install-version-unchanged-after-pair", any(l.strip() == f"package:{PKG} versionCode:{want_code}" for l in codes_after.splitlines()), f"codes_after={codes_after!r}")


def main():
    {"photos": part_photos, "chosen": part_chosen, "files": part_files, "share": part_share, "many": part_many, "extras": part_extras, "install": part_install}[PART]()
    finish()


if __name__ == "__main__":
    main()
