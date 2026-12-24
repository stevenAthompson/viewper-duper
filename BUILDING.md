# Building Viewper Duper

You need 64-bit Windows 10 or 11, and several gigabytes of free space.

1. Install Rust 1.95 or later, Visual Studio Build Tools with the C++ workload, CMake, NASM and LLVM.
2. Get vcpkg and build the native libraries. This takes about 7 minutes, once.

   ```powershell
   git clone https://github.com/microsoft/vcpkg .tools/vcpkg
   .tools\vcpkg\bootstrap-vcpkg.bat -disableMetrics
   .tools\vcpkg\vcpkg.exe install --triplet x64-windows-viewer --host-triplet x64-windows-viewer --x-install-root=.tools/installed
   New-Item .tools\.vcpkg-root   # An empty file. Without it the build does not find the libraries.
   ```

   The DLLs contain the path of the folder they were built in. If you plan to publish them, copy `deps`, `vcpkg.json` and vcpkg to a folder whose name says nothing about you, such as `D:\vb`. Build there with `--binarysource=clear`, then copy the DLLs back. `tools/package.py` stops if it finds your own folders in a file.

3. Run `cargo build --release`. To start the program from `target\release`, add `.tools\installed\x64-windows-viewer\bin` to `PATH`, or copy the DLLs from there.

| Command | Does |
|---|---|
| `python tools/check.py` | Runs all tests and lints, proves that no networking code is in the program, and browses a test folder with the program's features to prove that nothing in it changes |
| `python tools/package.py` | Makes a portable zip in `dist`, a zip with the source code of the LGPL libraries, and an installer if Inno Setup is in `.tools\inno`. Publish all of them together. `--sign FINGERPRINT` signs the program and the installer with your certificate |
| `cargo run --release -p decode --example make_icon -- Viewper-Duper.svg crates/app/assets` | Draws the program's icons from `Viewper-Duper.svg` |

## Publishing a release

`tools/package.py` puts three files in `dist`: the installer, the portable zip and the `library-sources` zip. Publish all three together. The LGPL asks for the source code of FFmpeg, libheif, libde265 and rawler to be offered next to the program.

Microsoft's runtime DLLs are not in the package, because [the GPL does not allow it](https://www.gnu.org/licenses/gpl-faq.html#WindowsRuntimeAndGPL). The installer checks for them and says what is missing.
