"""Runs every check of the project: tests, lints, no internet, and "nothing changed".

    python tools/check.py [EXTRA_FILE_OR_FOLDER ...]

Extra files are passed on to check_nothing_changed.py.
"""
import os, subprocess, sys
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
os.chdir(ROOT)
BIN = os.path.abspath(".tools/installed/x64-windows-viewer/bin")
os.environ["PATH"] = BIN + os.pathsep + os.environ["PATH"]
# Crates that can open network connections. None may ever enter the program.
NETWORK = """hyper reqwest ureq curl isahc attohttpc surf minreq tokio mio socket2 async-std async-io async-net smol polling rustls native-tls schannel openssl
h2 h3 quinn tungstenite tokio-tungstenite webbrowser warp axum actix-web tiny_http hickory-resolver trust-dns-resolver ftp suppaftp ssh2 russh zbus libp2p webpki ureq-proto""".split()
bad = []

def step(name, *cmd):
    print(f"\n=== {name}", flush=True)
    if subprocess.run(cmd).returncode: bad.append(name)

step("tests", "cargo", "test", "--release", "--workspace")
step("lints", "cargo", "clippy", "--release", "--workspace", "--all-targets", "--", "-D", "warnings")
step("lints of the test driver", "cargo", "clippy", "--release", "-p", "viewper-duper", "--features", "drive", "--", "-D", "warnings")
print("\n=== networking crates", flush=True)
tree = subprocess.run(["cargo", "tree", "-p", "viewper-duper", "-e", "normal", "--prefix", "none", "--target", "x86_64-pc-windows-msvc"], capture_output=True, text=True, check=True).stdout
hits = sorted({l.split()[0] for l in tree.splitlines() if l.strip()} & set(NETWORK))
print(hits or "none")
if hits: bad.append(f"networking crates: {hits}")
step("release build", "cargo", "build", "--release", "-p", "viewper-duper")
step("networking libraries", sys.executable, "-I", "tools/check_network.py", "target/release/ViewperDuper.exe", BIN + "/*.dll")
step("build of the test driver", "cargo", "build", "--release", "-p", "viewper-duper", "--features", "drive")
step("online-only files stay online", sys.executable, "tools/check_online_only.py")
step("nothing changed", sys.executable, "tools/check_nothing_changed.py", *sys.argv[1:])
print("\nFAILED: " + ", ".join(bad) if bad else "\nAll checks passed.")
sys.exit(bool(bad))
