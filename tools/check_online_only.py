"""Proves that browsing online-only cloud files never makes Windows download them.

    cargo build --release -p viewper-duper --features drive
    python tools/check_online_only.py [SCREENSHOT.bmp]

Acts as a small cloud provider for a temporary folder and fills it with online-only files. Windows reports every
download that a program causes. The app uses the folder first and must cause none. Then a plain read, as a
cross-check, must cause one. The provider is removed again at the end. No account and no network are involved.
"""
import ctypes, os, shutil, subprocess, sys, tempfile, time, uuid
from ctypes import wintypes as w
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
EXE = os.path.join(ROOT, "target", "release", "ViewperDuper.exe")
DLLS = os.path.join(ROOT, ".tools", "installed", "x64-windows-viewer", "bin")
SAMPLES = os.path.join(ROOT, "crates", "decode", "tests", "samples")
cld = ctypes.WinDLL("cldapi")
P, L = ctypes.c_void_p, ctypes.c_longlong

class Registration(ctypes.Structure):
    _fields_ = [("size", w.ULONG), ("name", w.LPCWSTR), ("version", w.LPCWSTR), ("root_id", P), ("root_id_len", w.DWORD), ("file_id", P), ("file_id_len", w.DWORD), ("provider", ctypes.c_byte * 16)]
class Policies(ctypes.Structure):
    _fields_ = [("size", w.ULONG), ("hydration", w.USHORT * 2), ("population", w.USHORT * 2), ("in_sync", w.ULONG), ("hard_link", w.ULONG), ("placeholders", w.ULONG)]
class Placeholder(ctypes.Structure):
    _fields_ = [("name", w.LPCWSTR), ("times", L * 4), ("attributes", w.DWORD), ("file_size", L), ("id", P), ("id_len", w.DWORD), ("flags", w.DWORD), ("result", ctypes.c_long), ("usn", L)]
class Process(ctypes.Structure):
    _fields_ = [("size", w.DWORD), ("pid", w.DWORD), ("image", w.LPCWSTR)]
class Info(ctypes.Structure):
    _fields_ = [("size", w.DWORD), ("connection", L), ("context", P), ("volume", w.LPCWSTR), ("dos", w.LPCWSTR), ("serial", w.DWORD), ("root_file", L), ("root_id", P), ("root_id_len", w.DWORD), ("file", L), ("file_size", L), ("id", P), ("id_len", w.DWORD), ("path", w.LPCWSTR), ("transfer", L), ("priority", ctypes.c_ubyte), ("vector", P), ("process", ctypes.POINTER(Process)), ("request", L)]
Callback = ctypes.WINFUNCTYPE(None, ctypes.POINTER(Info), P)
class Entry(ctypes.Structure):
    _fields_ = [("kind", ctypes.c_uint), ("call", Callback)]

def ok(code, what):
    if code & 0xffffffff: raise OSError(f"{what} failed: 0x{code & 0xffffffff:08x}")

fetches = []
@Callback
def fetch(info, _):
    i = info.contents
    p = i.process.contents if i.process else None
    fetches.append((p.pid if p else 0, p.image if p else "?", os.path.basename(i.path or "?")))

NAMES = ["cloud a.jpg", "cloud b.png", "cloud c.gif", "cloud d.mp4", "cloud e.nef", "cloud f.webp", "cloud g.heic"]
EACH = "wait 250\nstate cloud\nkey Space\nkey D\nkey Ctrl+C\nkey Period\nkey Right"
SCRIPT = "until listed\nwait 1500\nclick file:0\n" + "\n".join([EACH] * len(NAMES)) + """
wait 400
until loaded
state local
{shot}
key Home
key I
key Ctrl+I
wait 500
key Ctrl+I
click file:0
cclick file:1
cclick file:7
wait 500
key Escape
click btn:Sort
wait 200
click sort:Date taken
wait 1000
click btn:Sort
wait 200
click sort:Dimensions
wait 1000
click btn:Details
wait 500
click btn:Thumbnails
key F5
wait 1000
until listed
key Ctrl+L
wait 2500
key Escape
wait 800
state end
quit
wait 500
click dialog:Clear
"""

def main():
    base = tempfile.mkdtemp(prefix="viewper-cloud-")
    root = os.path.join(base, "cloud"); os.mkdir(root)
    bad, key, registered = [], L(), False
    try:
        r = Registration(size=ctypes.sizeof(Registration), name="ViewperDuperTest", version="1", provider=(ctypes.c_byte * 16).from_buffer_copy(uuid.uuid4().bytes))
        # Hydration "full": the first read downloads the whole file. Population "always full": all files are listed already.
        pol = Policies(size=ctypes.sizeof(Policies), hydration=(2, 0), population=(3, 0))
        ok(cld.CfRegisterSyncRoot(w.LPCWSTR(root), ctypes.byref(r), ctypes.byref(pol), 0), "CfRegisterSyncRoot"); registered = True
        table = (Entry * 2)(Entry(0, fetch), Entry(0xffffffff, Callback()))
        ok(cld.CfConnectSyncRoot(w.LPCWSTR(root), table, None, 2 | 4, ctypes.byref(key)), "CfConnectSyncRoot")
        ident, now = ctypes.create_string_buffer(b"x"), int((time.time() + 11644473600) * 1e7)
        many = (Placeholder * len(NAMES))(*[Placeholder(name=n, times=(L * 4)(now, now, now, now), attributes=0x80, file_size=5_000_000, id=ctypes.cast(ident, P), id_len=1, flags=2) for n in NAMES])
        ok(cld.CfCreatePlaceholders(w.LPCWSTR(root), many, len(NAMES), 0, None), "CfCreatePlaceholders")
        shutil.copy2(SAMPLES + "/rgb.jpg", root + "/local.jpg")
        size = lambda n: ctypes.WinDLL("kernel32").GetCompressedFileSizeW(w.LPCWSTR(os.path.join(root, n)), None)
        print("on disk before:", [size(n) for n in NAMES])

        script, data = base + "/script.txt", base + "/data"; os.mkdir(data)
        open(data + "/settings.json", "w").write('{"muted":true}')
        open(script, "w").write(SCRIPT.replace("{shot}", f"shot {os.path.abspath(sys.argv[1])}" if len(sys.argv) > 1 else ""))
        env = dict(os.environ, VIEWPER_SCRIPT=script, VIEWPER_DATA_DIR=data, VIEWPER_TEMP_DIR=base + "/temp", PATH=DLLS + os.pathsep + os.environ["PATH"])
        p = subprocess.Popen([EXE, root], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding="utf-8")
        out, err = p.communicate(timeout=120)
        states = [l for l in out.splitlines() if "] cloud" in l]
        for l in out.splitlines():
            if "] " in l and " | " in l: print(" ", l.split(" name=")[1].split(" focus")[0], "->", l.split(" | ")[1].split(" zoom")[0])
        if p.returncode or "] end" not in out: bad.append(f"the app failed: {err[-1500:]}")
        if len(states) != len(NAMES) or not all("online only" in l for l in states): bad.append("a cloud file was not shown as online only")
        if "] local" not in out or "picture 64x48" not in next((l for l in out.splitlines() if "] local" in l), ""): bad.append("the local file next to them did not open")
        mine = [f for f in fetches if f[0] == p.pid]
        print("downloads caused by the app:", mine or "none", "| by other programs:", [f for f in fetches if f[0] != p.pid] or "none")
        if mine: bad.append("the app caused downloads")
        print("on disk after: ", [size(n) for n in NAMES])
        if any(size(n) for n in NAMES): bad.append("a file is no longer online only")

        # Cross-check: a normal read must be reported, or the result above would mean nothing.
        before = len(fetches)
        q = subprocess.Popen([sys.executable, "-c", "import sys; open(sys.argv[1],'rb').read(10)", os.path.join(root, NAMES[0])], stderr=subprocess.DEVNULL)
        for _ in range(100):
            if len(fetches) > before: break
            time.sleep(0.1)
        print("cross-check, a plain read:", "reported" if len(fetches) > before else "NOT REPORTED")
        if len(fetches) == before: bad.append("the cross-check read was not reported")
        q.kill(); q.wait()
    finally:
        if key.value: cld.CfDisconnectSyncRoot(key)
        if registered: ok(cld.CfUnregisterSyncRoot(w.LPCWSTR(root)), "CfUnregisterSyncRoot")
        for _ in range(20):
            shutil.rmtree(base, ignore_errors=True)
            if not os.path.exists(base): break
            time.sleep(0.25)
        if os.path.exists(base): print("left behind:", base)
    print("FAILED:\n  " + "\n  ".join(bad) if bad else "No online-only file was downloaded.")
    sys.exit(bool(bad))
main()
