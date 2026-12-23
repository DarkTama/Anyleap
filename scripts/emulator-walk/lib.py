"""Helpers for the emulator walk: adb, uiautomator, the stand-in PC and the PASS/FAIL lines.

Everything here is made-up data. Output carries counts and answer names only: no file names,
texts or amounts.
"""
import os
import re
import shlex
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
    """Not applicable by design (for example an Android version without the feature). Not a failure."""
    print(f"SKIP {name} {why}", flush=True)


def unproven(name, why):
    """The starting state of a check could not be proven: counts as not proven and fails the job."""
    FAILS.append(name)
    print(f"SKIP {name} NOT PROVEN: {why}", flush=True)


class Node:
    def __init__(self, e):
        self.text = e.get("text", "")
        self.desc = e.get("content-desc", "")
        self.rid = e.get("resource-id", "")
        self.cls = e.get("class", "")
        self.pkg = e.get("package", "")
        self.clickable = e.get("clickable") == "true"
        self.long_clickable = e.get("long-clickable") == "true"
        self.focusable = e.get("focusable") == "true"
        self.focused = e.get("focused") == "true"
        self.selected = e.get("selected") == "true"
        self.checked = e.get("checked") == "true" or e.get("selected") == "true"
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


_TOUCH = []


def touch_info():
    """The emulator's touch screen as the kernel sees it: (device path, raw max x, raw max y, screen width, height), or None."""
    if not _TOUCH:
        info = None
        size = re.search(r"(\d+)x(\d+)", shell("wm size"))
        for block in shell("getevent -pl", timeout=30).split("add device")[1:]:
            mx = re.search(r"ABS_MT_POSITION_X\s*:\s*value -?\d+, min -?\d+, max (\d+)", block)
            my = re.search(r"ABS_MT_POSITION_Y\s*:\s*value -?\d+, min -?\d+, max (\d+)", block)
            path = re.search(r"(/dev/input/event\d+)", block)
            if size and mx and my and path:
                info = (path.group(1), int(mx.group(1)), int(my.group(1)), int(size.group(1)), int(size.group(2)))
                break
        _TOUCH.append(info)
    return _TOUCH[0]


def raw_touch(x, y, hold=0.1):
    """A touch the way the touch screen reports it (a finger). `input tap` carries no tool type, and some pickers only act on a finger."""
    info = touch_info()
    if not info:
        return False
    d, mx, my, w, h = info
    rx, ry = x * mx // max(w - 1, 1), y * my // max(h - 1, 1)
    shell(
        f"d={d}; sendevent $d 3 57 1; sendevent $d 3 53 {rx}; sendevent $d 3 54 {ry}; sendevent $d 1 330 1; sendevent $d 0 0 0; "
        f"sleep {hold}; sendevent $d 3 57 4294967295; sendevent $d 1 330 0; sendevent $d 0 0 0"
    )
    return True


_INPUT_DEVS = []


def input_devices():
    """Summary of kernel input devices from `getevent -pl`: list of (path, name, has_ctrl_a, has_mt)."""
    if not _INPUT_DEVS:
        devs = []
        for block in shell("getevent -pl", timeout=30).split("add device")[1:]:
            path = re.search(r"(/dev/input/event\d+)", block)
            name = re.search(r'name:\s*"([^"]+)"', block)
            if not path:
                continue
            has_ctrl_a = ("KEY_LEFTCTRL" in block or "001d" in block) and ("KEY_A" in block or "001e" in block)
            has_mt = "ABS_MT_POSITION_X" in block and "ABS_MT_POSITION_Y" in block
            devs.append((path.group(1), name.group(1) if name else "", has_ctrl_a, has_mt))
        _INPUT_DEVS.append(devs)
    return _INPUT_DEVS[0]


def send_ctrl_a():
    """Sends Ctrl+A via a real keyboard input device (works on API 30 where `input keycombination` does not exist)."""
    kbds = [d for d in input_devices() if d[2]]
    if not kbds:
        return False, "no keyboard device with KEY_LEFTCTRL and KEY_A"
    # Prefer virtual/qwerty/virtio keyboard over generic power/switch devices.
    kbds.sort(key=lambda d: (0 if any(k in d[1].lower() for k in ("keyboard", "qwerty", "virtio", "at translated")) else 1, d[0]))
    dev = kbds[0][0]
    shell(
        f"d={dev}; "
        f"sendevent $d 4 4 29; sendevent $d 1 29 1; sendevent $d 0 0 0; sleep 0.05; "
        f"sendevent $d 4 4 30; sendevent $d 1 30 1; sendevent $d 0 0 0; sleep 0.15; "
        f"sendevent $d 4 4 30; sendevent $d 1 30 0; sendevent $d 0 0 0; sleep 0.05; "
        f"sendevent $d 4 4 29; sendevent $d 1 29 0; sendevent $d 0 0 0"
    )
    return True, f"sendevent {dev} ({kbds[0][1]})"


_A11Y_READY = []


def ensure_a11y(apk):
    """Installs the walk's small accessibility helper instrumentation APK once."""
    if _A11Y_READY:
        return _A11Y_READY[0]
    ok = False
    if apk and os.path.exists(apk):
        out = adb("install", "-r", "-t", apk, timeout=120)
        ok = "Success" in out
        print(f"DEBUG a11y install ok={ok} {out.strip()[-120:]}", flush=True)
    else:
        print(f"DEBUG a11y apk missing: {apk!r}", flush=True)
    _A11Y_READY.append(ok)
    return ok


def a11y_run(**kwargs):
    """Runs test.walk.a11y/.A and returns the collected output lines."""
    cmd = ["am", "instrument", "-w"]
    for k, v in kwargs.items():
        cmd += ["-e", str(k), shlex.quote(str(v))]
    cmd.append("test.walk.a11y/.A")
    out = shell(" ".join(cmd), timeout=60)
    lines = []
    for line in out.splitlines():
        if line.startswith("INSTRUMENTATION_STATUS: chunk="):
            lines.append(line.split("chunk=", 1)[1])
        elif line.startswith("INSTRUMENTATION_RESULT:") or line.startswith("INSTRUMENTATION_FAILED") or line.startswith("ERR "):
            lines.append(line)
    # Multi-line chunks arrive with raw newlines inside `INSTRUMENTATION_STATUS: chunk=...`.
    parsed = []
    for raw in re.findall(r"INSTRUMENTATION_STATUS: chunk=(.*?)(?=\r?\nINSTRUMENTATION_STATUS_CODE:|\Z)", out, re.S):
        parsed.extend(l for l in raw.splitlines() if l.strip())
    if not parsed:
        return lines if lines else [l for l in out.splitlines() if l.strip()][:20]
    return parsed


def window_diag(tag):
    """Prints focused window/app and visible window layers to spot overlays swallowing input."""
    out = shell("dumpsys window windows", timeout=30)
    focus_lines = [l.strip() for l in out.splitlines() if re.search(r"mCurrentFocus|mFocusedApp|mObscuringWindow|mHoldScreenWindow", l)]
    print(f"DEBUG win-focus[{tag}]: {focus_lines[:6]}", flush=True)
    cur = None
    shown = []
    for l in out.splitlines():
        if l.startswith("  Window #"):
            cur = [l.strip()]
        elif cur is not None:
            if any(k in l for k in ("ty=", "mViewVisibility=", "mHasSurface=", "isOnScreen=", "isVisible=", "mFrame=")):
                cur.append(l.strip())
            if l.strip() == "" or l.startswith("  Window #"):
                txt = " ".join(cur)
                if "isOnScreen=true" in txt or "isVisible=true" in txt or "mViewVisibility=0x0" in txt:
                    shown.append(txt[:240])
                cur = None
    if cur:
        txt = " ".join(cur)
        if "isOnScreen=true" in txt or "isVisible=true" in txt or "mViewVisibility=0x0" in txt:
            shown.append(txt[:240])
    for w in shown[:12]:
        print(f"DEBUG win[{tag}]: {w}", flush=True)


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


def save_dump(name):
    """The screen's element tree, next to the screenshots (made-up data only)."""
    os.makedirs(SHOTS, exist_ok=True)
    shell("uiautomator dump /sdcard/ui.xml")
    with open(os.path.join(SHOTS, f"{name}.xml"), "wb") as f:
        f.write(adb("exec-out", "cat", "/sdcard/ui.xml", text=False))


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

    def ask_nowait(self, line):
        """Writes one ask line and returns its number. The stand-in numbers lines in the order it reads them."""
        path = os.path.join(self.dir, "ask")
        self.wait(lambda: not os.path.exists(path), 10)
        n = self.n
        self.n += 1
        with open(path + ".tmp", "w") as f:
            f.write(line + "\n")
        os.replace(path + ".tmp", path)
        return n

    def result(self, n, timeout):
        marker = f"DEV ask#{n} "
        found = []

        def seen():
            found[:] = [l for l in self.text().splitlines() if l.startswith(marker)]
            return bool(found)

        self.wait(seen, timeout)
        return found[0] if found else ""

    def ask(self, line, timeout=90, retries=1):
        """One ask, matched to its answer by number. An answer that says the link failed is asked again once."""
        n = self.ask_nowait(line)
        got = self.result(n, timeout)
        if retries and (not got or " error=" in got):
            time.sleep(10)
            return self.ask(line, timeout, retries - 1)
        return got, n

    def pair_window(self):
        open(os.path.join(self.dir, "pair"), "w").close()
        before = self.text().count("DEV pin=")
        self.wait(lambda: self.text().count("DEV pin=") > before, 20)
        pins = re.findall(r"DEV pin=(\d{6})", self.text())
        return pins[-1] if pins else None

    def first_pin(self):
        m = re.search(r"DEV port=\d+ pin=(\d{6})", self.text())
        return m.group(1) if m else None


def logcat_counts(tag):
    """Lines of this app's own log tag (counts and kinds only, never names)."""
    out = adb("logcat", "-d", "-s", f"{tag}:*")
    return [l.split(tag, 1)[-1].strip() for l in out.splitlines() if tag in l][-30:]


def finish():
    print(f"DONE fails={len(FAILS)}", flush=True)
    raise SystemExit(1 if FAILS else 0)
