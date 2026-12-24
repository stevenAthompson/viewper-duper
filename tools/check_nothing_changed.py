"""Uses every feature of the app on a folder and proves that nothing in the folder changed.

    cargo build --release -p viewper-duper --features drive
    python tools/check_nothing_changed.py [EXTRA_FILE_OR_FOLDER ...]

Extra files, such as videos and camera files, are copied in next to the sample pictures.
The app runs with its own settings folder, so your settings and thumbnails are not touched.
"""
import ctypes, hashlib, os, shutil, subprocess, sys, tempfile
from ctypes import wintypes as w

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
EXE = os.path.join(ROOT, "target", "release", "ViewperDuper.exe")
DLLS = os.path.join(ROOT, ".tools", "installed", "x64-windows-viewer", "bin")

SCRIPT = r"""
until listed
wait 800
click file:0
until loaded
{each}
key Home
until loaded
click viewer
wheel viewer 5
drag viewer -80 -50
key Shift+Right 3
key Shift+Left
key Shift+H
key Shift+V
key L
key L
key Ctrl+2
key Ctrl+3
key Ctrl+0
key *
key I
key H
key P
key C
move viewer
wait 400
key Ctrl+C
wait 500
key Ctrl+Shift+C
key Ctrl+I
wait 500
key I
key H
key P
key C
click file:1
cclick file:2
cclick file:3
wait 400
wheel compare:0 4
key Escape
click btn:Details
click column:Size
wait 200
click column:Type
wait 200
click column:Date modified
wait 200
click btn:Sort
wait 200
click sort:Date taken
wait 1500
click btn:Sort
wait 200
click sort:Dimensions
wait 500
click btn:Filmstrip
key End
until loaded
click btn:Thumbnails
click column:Name
key Ctrl+F
type mp
wait 300
key Escape
key F5
wait 200
until listed
click btn:Settings
wait 300
click tab:Files
wait 100
click tab:Shortcuts
wait 100
key Escape
wait 100
key F11
wait 700
key F11
wait 700
key Ctrl+L
wait 5000
key Escape
wait 700
click tree:files
key Right
wait 500
rclick tree:inner
wait 300
key Escape
wait 300
click tree:inner
until listed
wait 500
state inside
until listed
wait 300
key Alt+Left
wait 300
until listed
state end
quit
wait 700
click dialog:{answer}
"""
# What happens with each file. Keys that mean nothing for a file do nothing.
EACH = r"""
until loaded 15000
wait 120
key Space
wait 60
key Period 2
key Comma
key CloseBracket
key OpenBracket
key Space
key Ctrl+PageDown
key D
wait 60
key D
move video:seek
wait 60
key Right
"""

class Stream(ctypes.Structure):
    _fields_ = [("size", ctypes.c_longlong), ("name", ctypes.c_wchar * 296)]
k = ctypes.WinDLL("kernel32", use_last_error=True)
k.FindFirstStreamW.restype = w.HANDLE
k.FindFirstStreamW.argtypes = [w.LPCWSTR, ctypes.c_int, ctypes.c_void_p, w.DWORD]
k.FindNextStreamW.argtypes = [w.HANDLE, ctypes.c_void_p]
k.FindClose.argtypes = [w.HANDLE]

def streams(path):
    """Hidden extra data that NTFS can attach to a file."""
    s, out = Stream(), []
    h = k.FindFirstStreamW(path, 0, ctypes.byref(s), 0)
    if h in (None, w.HANDLE(-1).value): return out
    while True:
        out.append((s.name, s.size))
        if not k.FindNextStreamW(h, ctypes.byref(s)): break
    k.FindClose(h)
    return sorted(out)

def record(folder):
    out = {}
    for base, dirs, names in os.walk(folder):
        for n in [""] + names:
            p = os.path.join(base, n) if n else base
            st = os.stat(p)
            data = hashlib.sha256(open(p, "rb").read()).hexdigest() if n else None
            out[os.path.relpath(p, folder)] = dict(size=st.st_size if n else 0, modified=st.st_mtime_ns, created=st.st_birthtime_ns if hasattr(st, "st_birthtime_ns") else st.st_ctime_ns, attributes=st.st_file_attributes, streams=streams(p), sha256=data)
    return out

def run(folder, work, answer, count):
    script = os.path.join(work, "script.txt")
    open(script, "w").write(SCRIPT.replace("{each}", EACH * count).replace("{answer}", answer))
    data, temp = os.path.join(work, "data"), os.path.join(work, "temp")
    os.makedirs(data, exist_ok=True)
    if not os.path.exists(data + "/settings.json"): open(data + "/settings.json", "w").write('{"muted":true}')
    env = dict(os.environ, VIEWPER_SCRIPT=script, VIEWPER_DATA_DIR=data, VIEWPER_TEMP_DIR=temp, PATH=DLLS + os.pathsep + os.environ["PATH"])
    r = subprocess.run([EXE, folder], env=env, capture_output=True, text=True, encoding="utf-8", timeout=400)
    return r, data, temp

def main():
    work = tempfile.mkdtemp(prefix="viewper-check-")
    folder = os.path.join(work, "files")
    shutil.copytree(os.path.join(ROOT, "crates", "decode", "tests", "samples"), folder)
    os.makedirs(folder + "/inner")
    shutil.copy2(folder + "/rgb.jpg", folder + "/inner/inside.jpg")
    for a in sys.argv[1:]:
        for f in ([os.path.join(a, n) for n in os.listdir(a)] if os.path.isdir(a) else [a]):
            if os.path.isfile(f): shutil.copy2(f, folder)
    open(folder + "/damaged.jpg", "wb").write(open(folder + "/rgb.jpg", "rb").read()[:300])
    open(folder + "/empty.png", "wb").close()
    os.chmod(folder + "/rgb.png", 0o444)
    count = len(os.listdir(folder)) - 1
    before = record(folder)
    bad = []
    for answer in ("Keep", "Clear"):
        r, data, temp = run(folder, work, answer, count)
        lines = [l for l in r.stdout.splitlines() if not l.startswith(("SLOW", "first frame"))]
        print(f"[{answer}] exit code {r.returncode}", *lines, sep="\n  ")
        if r.returncode or "] end" not in r.stdout or "folder=inner files=1 of 1" not in r.stdout: bad.append(f"the app failed: {r.stderr[-2000:]}")
        bad += [l for l in lines if l.startswith(("TIMEOUT", "NO SUCH"))]
        after = record(folder)
        for p in sorted(before.keys() | after.keys()):
            if before.get(p) != after.get(p): bad.append(f"{p}: {before.get(p)} -> {after.get(p)}")
        extra = set(os.listdir(data)) - {"settings.json", "place.json"}
        if extra: bad.append(f"unexpected files in the settings folder: {extra}")
        kept = os.listdir(temp) if os.path.isdir(temp) else []
        if answer == "Clear" and kept: bad.append(f"left in the temp folder after Clear: {kept}")
        if answer == "Keep" and "thumbs.db" not in kept: bad.append("the thumbnails were not kept")
    os.chmod(folder + "/rgb.png", 0o666)
    shutil.rmtree(work)
    print(f"{len(before)} files and folders compared." )
    print("CHANGED OR FAILED:\n  " + "\n  ".join(bad) if bad else "Nothing changed.")
    sys.exit(bool(bad))
main()
