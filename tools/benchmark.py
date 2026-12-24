"""Measures the targets of SPEC.md section 9 in the real window.

    cargo build --release -p viewper-duper --features drive
    python tools/benchmark.py FOLDER_WITH_24MP_JPEGS [4K60_VIDEO]

The photo folder needs at least 12 pictures. Use real photos, or ones just as detailed: 24 MP cameras write 8 to 12 MB. The video should run for 40 seconds or more. Do not cover the window while it runs.
"""
import ctypes, os, re, shutil, struct, subprocess, sys, tempfile, threading, time
from ctypes import wintypes as w
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
EXE = os.path.join(ROOT, "target", "release", "ViewperDuper.exe")
DLLS = os.path.join(ROOT, ".tools", "installed", "x64-windows-viewer", "bin")
photos, video = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2]) if len(sys.argv) > 2 else None
work = tempfile.mkdtemp(prefix="viewper-bench-")
k = ctypes.WinDLL("kernel32", use_last_error=True)
psapi = ctypes.WinDLL("psapi")

class Mem(ctypes.Structure):
    _fields_ = [("cb", w.DWORD), ("faults", w.DWORD)] + [(n, ctypes.c_size_t) for n in ("peak_ws", "ws", "a", "b", "c", "d", "pagefile", "peak_pagefile", "private")]

def usage(p):
    """Processor seconds and private memory in MB."""
    t = [w.FILETIME() for _ in range(4)]
    h = w.HANDLE(int(p._handle))
    k.GetProcessTimes(h, *map(ctypes.byref, t))
    m = Mem(cb=ctypes.sizeof(Mem))
    psapi.GetProcessMemoryInfo(h, ctypes.byref(m), m.cb)
    return sum(x.dwHighDateTime * 2**32 + x.dwLowDateTime for x in t[2:]) / 1e7, m.private / 2**20

def run(start, script, repeat=None):
    """Returns the output lines with the time each arrived, and usage samples of twice a second."""
    data = tempfile.mkdtemp(dir=work)
    open(data + "/settings.json", "w").write('{"muted":true}')
    open(data + "/script.txt", "w").write(script + "\nquit\nwait 500\nclick dialog:Clear\n")
    env = dict(os.environ, VIEWPER_SCRIPT=data + "/script.txt", VIEWPER_DATA_DIR=data, VIEWPER_TEMP_DIR=data + "/temp", PATH=DLLS + os.pathsep + os.environ["PATH"])
    if repeat: env["VIEWPER_REPEAT"] = str(repeat)
    p = subprocess.Popen([EXE, start], env=env, stdout=subprocess.PIPE, text=True, encoding="utf-8")
    lines, samples = [], []
    def read():
        for l in p.stdout: lines.append((time.time(), l.rstrip()))
    t = threading.Thread(target=read); t.start()
    while p.poll() is None: samples.append((time.time(), *usage(p))); time.sleep(0.5)
    t.join()
    if p.returncode: sys.exit(f"The app ended with code {p.returncode}:\n" + "\n".join(l for _, l in lines[-20:]))
    return lines, samples

def find(lines, pattern): return [(t, m) for t, l in lines if (m := re.search(pattern, l))]
def cpu(lines, samples, a, b):
    """Share of the whole processor between two `say` marks."""
    t0, t1 = find(lines, rf"\] {a}$")[0][0], find(lines, rf"\] {b}$")[0][0]
    s = [x for x in samples if t0 <= x[0] <= t1]
    return 100 * (s[-1][1] - s[0][1]) / (s[-1][0] - s[0][0]) / os.cpu_count()

def camera_copy(src, dst):
    """Copies a JPEG and puts a 160x120 preview in its EXIF data. Cameras with 3:2 pictures add black bars to it."""
    d = open(src, "rb").read()
    if b"Exif\0\0" in d[:65536]: open(dst, "wb").write(d); return  # It has its own.
    tj = ctypes.WinDLL(os.path.join(DLLS, "turbojpeg.dll"))
    tj.tjInitCompress.restype = ctypes.c_void_p
    rgb = bytes(v for y in range(120) for x in range(160) for v in ((x, 2 * y, 128) if 7 <= y < 113 else (0, 0, 0)))
    out, size = ctypes.POINTER(ctypes.c_ubyte)(), ctypes.c_ulong()
    if tj.tjCompress2(ctypes.c_void_p(tj.tjInitCompress()), rgb, 160, 480, 120, 0, ctypes.byref(out), ctypes.byref(size), 2, 80, 0): sys.exit("The preview could not be made")
    small = ctypes.string_at(out, size.value)
    entry = lambda tag, kind, value: struct.pack("<HHII", tag, kind, 1, value)
    first = struct.pack("<H", 1) + entry(0x112, 3, 1) + struct.pack("<I", 26)
    second = struct.pack("<H", 3) + entry(0x103, 3, 6) + entry(0x201, 4, 68) + entry(0x202, 4, len(small)) + struct.pack("<I", 0)
    exif = b"Exif\0\0" + b"II*\0" + struct.pack("<I", 8) + first + second + small
    open(dst, "wb").write(d[:2] + b"\xff\xe1" + struct.pack(">H", len(exif) + 2) + exif + d[2:])

rows = []
def row(name, value, unit, target, ok): rows.append((name, f"{value:.4g} {unit}".strip(), target, "ok" if ok else "MISSED")); print(*rows[-1], sep=" | ", flush=True)

# Start, pictures, idle
camera = work + "/camera"; os.mkdir(camera)
for n in sorted(os.listdir(photos)):
    if n.lower().endswith((".jpg", ".jpeg")): camera_copy(os.path.join(photos, n), os.path.join(camera, n))
jumps = [f"click file:{i}\nuntil loaded\nwait 700\nstate jump" for i in (6, 1, 9, 4, 11, 0, 7, 2)]
steps = "\n".join("key Right\nwait 400\nstate step" for _ in range(8))
lines, samples = run(camera, "until listed\nwait 1500\nclick file:0\nuntil loaded\nwait 800\n" + "\n".join(jumps) + f"\nkey Home\nuntil loaded\nwait 1500\n{steps}\nwait 1500\nmove files\nsay idle\nidle 6000\nsay busy")
starts = [float(find(lines, r"first frame after (\d+)")[0][1][1])] + [float(find(run(photos, "wait 100")[0], r"first frame after (\d+)")[0][1][1]) for _ in range(2)]
row("Start to usable window", sorted(starts)[1], "ms", "under 500 ms", sorted(starts)[1] < 500)
took = [[None if x == "None" else float(re.sub(r"[^\d.]", "", x)) for x in m[1].split(", ")] for _, m in find(lines, r"jump .*took=\((.*?\)?)\) preview")]
pre, full = sorted(t[0] for t in took if t[0]), sorted(t[1] for t in took if t[1])
row("Unprepared picture, preview", pre[len(pre) // 2] if pre else 9999, "ms", "under 30 ms", bool(pre) and pre[len(pre) // 2] < 30)
print("   each:", pre, full)
row("Unprepared picture, full", full[len(full) // 2], "ms", "under 100 ms", full[len(full) // 2] < 100)
ready = sum("took=(None, None)" in l for _, l in lines if "] step" in l)
row("Next picture was ready", ready, "of 8", "all", ready == 8)
# The test itself causes two: one as it falls silent and one as it wakes up.
idle = max(0, int(find(lines, r"IDLE (\d+)")[0][1][1]) - 2)
row("Idle, redraws in 6 s", idle, "", "none", idle == 0)
row("Idle, processor", cpu(lines, samples, "idle", "busy"), "%", "about 0%", cpu(lines, samples, "idle", "busy") < 0.1)

# A folder of 100,000 real files
big = work + "/big"; os.mkdir(big)
src = os.path.join(ROOT, "crates", "decode", "tests", "samples", "rgb.jpg")
for i in range(100_000):
    if i % 1000 == 0: base = f"{big}/IMG_{i:06}.jpg"; shutil.copyfile(src, base)
    else: os.link(base, f"{big}/IMG_{i:06}.jpg")
scroll = "\n".join("wheel files -12" for _ in range(150))
lines, samples = run(photos, f"until listed\nwait 500\nclick address\nwait 100\nkey Ctrl+A\ntype {big}\nstats reset\nsay go\nkey Enter\nuntil rows\nsay rows\nuntil listed\nsay sorted\nclick file:0\nwait 500\n{scroll}\nkey End\nwait 1000\nkey PageUp 100\nwait 1000\nclick generate\nwait 200\nclick dialog:Generate all\nuntil batch 200000\nwait 500")
at = {n: float(find(lines, rf"\[([\d.]+)\] {n}$")[0][1][1]) for n in ("go", "rows", "sorted")}
row("100,000 files, first rows", 1000 * (at["rows"] - at["go"]), "ms", "under 100 ms", at["rows"] - at["go"] <= 0.1)
row("100,000 files, sorted", at["sorted"] - at["go"], "s", "under 1 s", at["sorted"] - at["go"] < 1)
row("Memory with 100,000 files", max(s[2] for s in samples), "MB", "under 1500 MB", max(s[2] for s in samples) < 1500)

# 500,000 files
lines, _ = run(big, f"until listed\nwait 500\nclick file:0\nwait 300\nstats reset\n{scroll}\nkey PageDown 150\nkey End\nwait 300\nkey Home\nwait 300\nstats scroll", 5)
worst = float(find(lines, r"STATS scroll.*worst ([\d.]+)")[0][1][1])
row("500,000 files, slowest frame while scrolling", worst, "ms", "under 16 ms", worst < 16)

# 4K60 video
folder = work + "/video"; os.mkdir(folder)
if not video: shutil.rmtree(work); sys.exit(any(r[3] != "ok" for r in rows))
shutil.copy2(video, folder)
lines, samples = run(folder, "until listed\nclick file:0\nuntil loaded\nwait 1500\nsay play\nstate a\nwait 30000\nstate b\nsay end")
c = [tuple(map(int, m[1].split(", "))) for _, m in find(lines, r"counts=\((.*?)\)")]
row("4K60 video, skipped frames in 30 s", c[1][1] - c[0][1], f"of {c[1][0] - c[0][0]}", "none (2 on a 59.94 Hz screen)", c[1][1] - c[0][1] <= 2)
row("4K60 video, processor", cpu(lines, samples, "play", "end"), "%", "under 10%", cpu(lines, samples, "play", "end") < 10)
shutil.rmtree(work)
print("\n" + "\n".join(f"| {' | '.join(r)} |" for r in rows))
sys.exit(any(r[3] != "ok" for r in rows))
