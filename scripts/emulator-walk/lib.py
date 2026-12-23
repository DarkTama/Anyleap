"""Helpers for the emulator walk: adb, uiautomator, the stand-in PC and the PASS/FAIL lines.

Everything here is made-up data. Output carries counts and answer names only: no file names,
texts or amounts.
"""
import os
import re
import subprocess
import time
import xml.etree.ElementTree as ET

SERIAL = os.environ.get("EMU_SERIAL", "emulator-5554")
PKG = "dev.anyleap.companion"
SHOTS = os.environ.get("WALK_SHOTS", "walk-out/shots")
FAILS = []


def run(cmd, timeout=120, text=True):
    try:
        p = subprocess.run(cmd, capture_output=True, text=text, timeout=timeout)
        return p.stdout if text else p.stdout
    except subprocess.TimeoutExpired:
        return "" if text else b""


def adb(*args, timeout=120, text=True):
    return run(["adb", "-s", SERIAL, *args], timeout, text)


def shell(cmd, timeout=120):
    return adb("shell", cmd, timeout=timeout)


def check(name, ok, reason=""):
    if ok:
        print(f"PASS {name}", flush=True)
    else:
        FAILS.append(name)
        print(f"FAIL {name} {reason}".rstrip(), flush=True)
    return ok


def skip(name, why):
    print(f"SKIP {name} {why}", flush=True)


class Node:
    def __init__(self, e):
        self.text = e.get("text", "")
        self.desc = e.get("content-desc", "")
        self.rid = e.get("resource-id", "")
        self.cls = e.get("class", "")
        self.pkg = e.get("package", "")
        self.clickable = e.get("clickable") == "true"
        m = re.match(r"\[(\d+),(\d+)\]\[(\d+),(\d+)\]", e.get("bounds", "[0,0][0,0]"))
        self.box = tuple(int(x) for x in m.groups()) if m else (0, 0, 0, 0)

    @property
    def center(self):
        x1, y1, x2, y2 = self.box
        return (x1 + x2) // 2, (y1 + y2) // 2


def dump():
    for _ in range(6):
        shell("uiautomator dump /sdcard/ui.xml")
        raw = adb("exec-out", "cat", "/sdcard/ui.xml", text=False)
        try:
            return [Node(e) for e in ET.fromstring(raw).iter("node")]
        except ET.ParseError:
            time.sleep(1)
    return []


def find(nodes, label, exact=False):
    low = label.lower()
    for n in nodes:
        for v in (n.text, n.desc):
            v = v.lower()
            if v == low or (not exact and v.startswith(low)):
                return n
    return None


def tap(node):
    x, y = node.center
    shell(f"input tap {x} {y}")


def tap_label(label, timeout=20, exact=False):
    end = time.time() + timeout
    while time.time() < end:
        n = find(dump(), label, exact)
        if n:
            tap(n)
            return True
        time.sleep(1)
    return False


def tap_rid(part, timeout=20, index=0):
    end = time.time() + timeout
    while time.time() < end:
        hits = [n for n in dump() if part in n.rid]
        if len(hits) > index:
            tap(hits[index])
            return True
        time.sleep(1)
    return False


def visible(label, timeout=0):
    end = time.time() + timeout
    while True:
        if find(dump(), label):
            return True
        if time.time() >= end:
            return False
        time.sleep(1)


def labels():
    """The texts on screen, for the log when a step fails (made-up data only)."""
    return sorted({n.text or n.desc for n in dump() if (n.text or n.desc)})[:30]


def shot(name):
    os.makedirs(SHOTS, exist_ok=True)
    data = adb("exec-out", "screencap", "-p", text=False)
    with open(os.path.join(SHOTS, f"{name}.png"), "wb") as f:
        f.write(data)


def focus():
    return shell("dumpsys window | grep -m1 mCurrentFocus")


def start_app():
    shell(f"am start -n {PKG}/.MainActivity")


def stop_app():
    shell(f"am force-stop {PKG}")


def pss_kb():
    out = shell(f"dumpsys meminfo {PKG}")
    m = re.search(r"TOTAL PSS:\s+(\d+)", out) or re.search(r"TOTAL\s+(\d+)", out)
    return int(m.group(1)) if m else -1


class Dev:
    """The stand-in PC (dev_server): its log and its `ask` file."""

    def __init__(self, directory, log):
        self.dir, self.log, self.n = directory, log, 0

    def text(self):
        try:
            return open(self.log, encoding="utf-8", errors="replace").read()
        except FileNotFoundError:
            return ""

    def last_status(self):
        lines = [l for l in self.text().splitlines() if l.startswith("DEV t=")]
        return lines[-1] if lines else ""

    def connected(self):
        return " connected=1" in self.last_status() or re.search(r"connected=[1-9]", self.last_status()) is not None

    def wait(self, pred, timeout):
        end = time.time() + timeout
        while time.time() < end:
            if pred():
                return True
            time.sleep(1)
        return False

    def ask(self, line, timeout=90):
        path = os.path.join(self.dir, "ask")
        self.wait(lambda: not os.path.exists(path), 10)
        n = self.n
        self.n += 1
        with open(path + ".tmp", "w") as f:
            f.write(line + "\n")
        os.replace(path + ".tmp", path)
        marker = f"DEV ask#{n} "
        found = []

        def seen():
            hit = [l for l in self.text().splitlines() if l.startswith(marker)]
            found[:] = hit
            return bool(hit)

        self.wait(seen, timeout)
        return (found[0] if found else ""), n

    def pair_window(self):
        open(os.path.join(self.dir, "pair"), "w").close()
        before = self.text().count("DEV pin=")
        self.wait(lambda: self.text().count("DEV pin=") > before, 20)
        pins = re.findall(r"DEV pin=(\d{6})", self.text())
        return pins[-1] if pins else None

    def first_pin(self):
        m = re.search(r"DEV port=\d+ pin=(\d{6})", self.text())
        return m.group(1) if m else None


def finish():
    print(f"DONE fails={len(FAILS)}", flush=True)
    raise SystemExit(1 if FAILS else 0)
