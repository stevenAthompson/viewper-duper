"""Builds the program and packs it: a portable zip, the source code of the LGPL libraries and, when Inno Setup is in .tools/inno, an installer.

    python tools/package.py [--sign FINGERPRINT]

Everything lands in dist/. Nothing is downloaded.

--sign signs the program, its DLLs, the installer and the uninstaller with the certificate that has this SHA-1 fingerprint in the
Windows certificate store. A hardware token asks for its password. The time stamp comes from the certificate's issuer, over the internet.
"""
import argparse, glob, hashlib, json, os, re, shutil, struct, subprocess, sys, zipfile
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
os.chdir(ROOT)
LIBS = ".tools/installed/x64-windows-viewer"
DLLS = "avcodec-* avformat-* avutil-* swresample-* swscale-* dav1d heif libde265 turbojpeg spng libz".split()
RUNTIME_LINK = "https://aka.ms/vc14/vc_redist.x64.exe"
# Libraries whose licence files are not in the main folder of their package: the folder in deps/licences, and files deeper in the package.
FAMILY = {n: "accesskit" for n in "accesskit accesskit_consumer accesskit_windows accesskit_winit".split()} | {n: "egui" for n in "ecolor eframe egui egui-wgpu egui-winit egui_system_font_provider emath epaint epaint_default_fonts".split()}
DEEPER = {"epaint_default_fonts": ["fonts/*.txt"], "libwebp-sys": ["vendor/COPYING", "vendor/PATENTS"], "tracing-core": ["src/spin/LICENSE"]}
NO_FILE = {"ffmpeg-sys-next", "libwebp-sys"} # their projects name a licence, but have no licence file

def run(*a, **k): print(">", *a); subprocess.run(a, check=True, **k)

args = argparse.ArgumentParser()
args.add_argument("--sign", metavar="FINGERPRINT")
args.add_argument("--timestamp", default="http://timestamp.sectigo.com")
args = args.parse_args()
signer = []
if args.sign:
    tools = sorted(glob.glob(r"C:\Program Files (x86)\Windows Kits\10\bin\*\x64\signtool.exe"))
    assert tools, "signtool.exe was not found. It is part of the Windows SDK."
    signer = [tools[-1], "sign", "/sha1", args.sign, "/fd", "sha256", "/tr", args.timestamp, "/td", "sha256", "/d", "Viewper Duper"]
version = re.search(r'^version = "(.+?)"', open("Cargo.toml", encoding="utf-8").read(), re.M)[1]
# The compiler writes the folders of this PC into the program, for its error messages. Shorten them, so that no user name gets published.
# This needs its own build folder, because other settings make cargo build everything again.
home = os.path.expanduser("~")
hide = [f"--remap-path-prefix={home}=~", f"--remap-path-prefix={ROOT}=viewper-duper"] + [f"--remap-path-prefix={d}=crates" for d in glob.glob(os.path.join(os.environ.get("CARGO_HOME") or home + r"\.cargo", r"registry\src\*"))]
run("cargo", "build", "--release", "-p", "viewper-duper", "--target-dir", "target/package", env=dict(os.environ, CARGO_ENCODED_RUSTFLAGS="\x1f".join(hide)))
out = "dist/ViewperDuper"
shutil.rmtree(out, ignore_errors=True)
os.makedirs(out + "/licences")
shutil.copy2("target/package/release/ViewperDuper.exe", out)
for d in DLLS:
    f = glob.glob(f"{LIBS}/bin/{d}.dll")
    assert len(f) == 1, f"{d}: {f}"
    shutil.copy2(f[0], out)

def linker(path):
    """The version of the Microsoft tools that made a program file."""
    d = open(path, "rb").read(4096)
    return struct.unpack_from("BB", d, struct.unpack_from("<I", d, 60)[0] + 26)
# The GPL does not allow Microsoft's runtime DLLs in the package. They must be installed, at least as new as the tools used here.
runtime = max(map(linker, glob.glob(out + "/*.exe") + glob.glob(out + "/*.dll")))
print("Needs the Visual C++ runtime", "%d.%d" % runtime)

for f in glob.glob(out + "/*.exe") + glob.glob(out + "/*.dll"):
    data = open(f, "rb").read().lower()
    for private in (home, ROOT):
        for text in (private, private.replace("\\", "/")):
            assert text.lower().encode() not in data and text.lower().encode("utf-16-le") not in data, f"{f} contains {text}. For a DLL, build the native libraries in a neutral folder: see BUILDING.md."
# All files in one go, so that a token asks for its password once.
if signer: run(*signer, *(os.path.abspath(f) for f in glob.glob(out + "/*.exe") + glob.glob(out + "/*.dll")))
shutil.copy2("LICENSE", f"{out}/licences/LICENSE.txt")
for lib in "ffmpeg dav1d libheif libde265 libjpeg-turbo libspng zlib".split(): shutil.copy2(f"{LIBS}/share/{lib}/copyright", f"{out}/licences/{lib}.txt")
sources = f"ViewperDuper-{version}-library-sources.zip"
with open(out + "/README.txt", "w", encoding="utf-8") as f:
    f.write(f"""Viewper Duper {version}

It needs Windows 10 (version 2004) or 11, 64-bit, a graphics card with DirectX 12,
and Microsoft's Visual C++ runtime (x64), version {runtime[0]}.{runtime[1]} or newer. Most PCs already have the runtime.

If Windows says that VCRUNTIME140.dll or MSVCP140.dll was not found, or HEIC pictures
make the program close, install the runtime from Microsoft:
{RUNTIME_LINK}

Licences are in the folder "licences".
""")
with open(out + "/licences/README.txt", "w", encoding="utf-8") as f:
    f.write(f"""Viewper Duper is free software under the GNU General Public License, version 3 or (at your option) any later version. It comes without any warranty. The full text is in LICENSE.txt.
Copyright 2026 Infinidim Enterprises LLC.

FFmpeg, libheif and libde265 are used under the LGPL. They are separate DLL files, so you can replace them with your own builds.
rawler is used under the LGPL 2.1 and is inside the program. With the source code of Viewper Duper you can build the program with your own version.
The source code of these four libraries, and how they were built, is in {sources}, which is offered next to this download.

rust-crates.txt lists the Rust libraries inside the program, including the fonts. rust-standard-library.html is about Rust itself.
""")
shutil.copy2(subprocess.run(["rustc", "--print", "sysroot"], capture_output=True, text=True, check=True).stdout.strip() + "/share/doc/rust/COPYRIGHT-library.html", out + "/licences/rust-standard-library.html")
used = {tuple(l.split()[:2]) for l in subprocess.run(["cargo", "tree", "-p", "viewper-duper", "-e", "normal", "--prefix", "none", "--target", "x86_64-pc-windows-msvc"], capture_output=True, text=True, check=True).stdout.splitlines() if l.strip()}
with open(out + "/licences/rust-crates.txt", "w", encoding="utf-8") as f:
    for p in sorted(json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1"], capture_output=True, encoding="utf-8", check=True).stdout)["packages"], key=lambda p: p["name"]):
        if (p["name"], "v" + p["version"]) not in used or p["source"] is None: continue
        f.write(f"{'=' * 80}\n{p['name']} {p['version']}\nLicence: {p['license'] or p['license_file']}\n{p['repository'] or ''}\n\n")
        folder = os.path.dirname(p["manifest_path"])
        texts = [t for t in sorted(glob.glob(folder + "/*")) if re.match(r"(?i)(licen[sc]e|copying|notice|unlicense)", os.path.basename(t)) and os.path.isfile(t)]
        texts += sorted(glob.glob(f"deps/licences/{FAMILY.get(p['name'], p['name'])}/*"))
        for d in DEEPER.get(p["name"], []):
            found = sorted(glob.glob(f"{folder}/{d}"))
            assert found, f"{p['name']}: {d} not found"
            texts += found
        assert texts or p["name"] in NO_FILE, f"{p['name']} {p['version']} has no licence file. Add it to deps/licences."
        if p["name"] in NO_FILE: f.write(f"The project names this licence but has no licence file of its own. Authors: {', '.join(p['authors']) or 'not named'}\n\n")
        for t in texts: f.write(f"--- {os.path.basename(t)}\n\n" + open(t, encoding="utf-8", errors="replace").read().strip() + "\n\n")

# The LGPL wants the source code of its libraries offered in the same place as the program.
with zipfile.ZipFile(f"dist/{sources}", "w", zipfile.ZIP_DEFLATED) as z:
    ports, notes = {"ffmpeg": "deps/ports/ffmpeg", "libheif": ".tools/vcpkg/ports/libheif", "libde265": ".tools/vcpkg/ports/libde265"}, []
    for lib, port in ports.items():
        recipe = open(port + "/portfile.cmake", encoding="utf-8").read()
        repo, sha = re.search(r"REPO\s+(\S+)", recipe)[1], re.search(r"SHA512\s+([0-9a-f]{128})", recipe)[1]
        archive = [a for a in glob.glob(f".tools/vcpkg/downloads/{repo.replace('/', '-')}-*.tar.gz") if hashlib.sha512(open(a, "rb").read()).hexdigest() == sha]
        assert len(archive) == 1, f"{lib}: the source archive that belongs to the recipe was not found"
        z.write(archive[0], os.path.basename(archive[0]), zipfile.ZIP_STORED)
        for x in sorted(glob.glob(port + "/*")): z.write(x, f"recipes/ports/{lib}/{os.path.basename(x)}")
        notes.append(f"{os.path.basename(archive[0])}\n  from https://github.com/{repo}\n  SHA-512 {sha}\n")
    v, sha = re.search(r'name = "rawler"\nversion = "(.+?)"\n.*\nchecksum = "(.+?)"', open("Cargo.lock", encoding="utf-8").read()).groups()
    crate = glob.glob(os.path.join(os.environ.get("CARGO_HOME") or os.path.expanduser("~/.cargo"), "registry/cache/*", f"rawler-{v}.crate"))[0]
    assert hashlib.sha256(open(crate, "rb").read()).hexdigest() == sha, "rawler: wrong checksum"
    z.write(crate, os.path.basename(crate), zipfile.ZIP_STORED)
    notes.append(f"{os.path.basename(crate)} (a .tar.gz file)\n  from https://crates.io/crates/rawler\n  SHA-256 {sha}\n")
    z.write("vcpkg.json", "recipes/vcpkg.json")
    for x in glob.glob("deps/triplets/*"): z.write(x, f"recipes/triplets/{os.path.basename(x)}")
    vcpkg = subprocess.run(["git", "-C", ".tools/vcpkg", "rev-parse", "HEAD"], capture_output=True, text=True, check=True).stdout.strip()
    z.writestr("README.txt", f"The source code of the LGPL libraries in Viewper Duper {version}, exactly as used.\n\n" + "\n".join(notes) + f"\nThe folder recipes has the settings and the patches they were built with, for vcpkg (https://github.com/microsoft/vcpkg) at commit {vcpkg}.\nBUILDING.md in the source code of Viewper Duper shows the commands. rawler is built by cargo, unchanged.\n")
print("dist/" + sources, os.path.getsize("dist/" + sources) >> 20, "MB")

run(sys.executable, "-I", "tools/check_network.py", out + "/*.exe", out + "/*.dll")
name = f"dist/ViewperDuper-{version}-portable.zip"
with zipfile.ZipFile(name, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    for b, _, fs in os.walk(out):
        for x in fs: z.write(os.path.join(b, x), os.path.relpath(os.path.join(b, x), "dist"))
print(name, os.path.getsize(name) >> 20, "MB")
iscc = os.path.abspath(".tools/inno/ISCC.exe")
if os.path.exists(iscc):
    # Inno Setup runs this for the uninstaller and the installer. It writes $q for a quote and $f for the file.
    sign = ["/DSigned", "/Ssign=" + " ".join(f"$q{a}$q" if " " in a else a for a in signer) + " $f"] if signer else []
    run(iscc, "/Qp", f"/DVersion={version}", f"/DSource={os.path.abspath(out)}", f"/DRuntimeMajor={runtime[0]}", f"/DRuntimeMinor={runtime[1]}", f"/DRuntimeLink={RUNTIME_LINK}", *sign, "tools/installer.iss")
    print(f"dist/ViewperDuper-{version}-setup.exe", os.path.getsize(f"dist/ViewperDuper-{version}-setup.exe") >> 20, "MB")
