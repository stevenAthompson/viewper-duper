# Viewper Duper: specification

Status: built, 2026-12-23.

A fast, native Windows viewer for images, animations and video. The browsing and viewing features are modelled on XnView MP. It is written in Rust. It only views: it never changes your files or folders, and it never uses the internet.

Changes from draft 1: all editing, organising, file operations and batch features are removed. The catalogue is removed. HDR is not a requirement.

## 1. Rules for the whole project

1. **View only.** The app never writes to the folders it shows. Section 6 says how this is enforced.
2. **No history.** It remembers the last place you were browsing and your settings, and nothing else.
3. **No internet.** Local drives and LAN shares are allowed. Section 7 says how this is enforced.
4. **The window never freezes.** The UI thread does no file access or decoding.
5. **Independent work.** XnView MP is proprietary, so this spec comes from public documentation only (section 12). Do not decompile XnView or copy its code, icons, text or name.
6. **Open source.** Licence: GPL-3.0-or-later. Dependencies must be permissive or LGPL. Each release includes the source code of the LGPL libraries and all licence texts. Microsoft's runtime DLLs are not bundled, because the GPL does not allow it; the installer checks for them and never downloads anything.

## 2. Framework decision

**egui for the interface, wgpu on DirectX 12 for drawing, FFmpeg for video.**

The deciding factor is video. FFmpeg can decode into DirectX 12 textures, and wgpu can draw those textures directly, so frames never pass through the CPU.

### What was tested (Ryzen 7 9800X3D, RTX 4070 Ti SUPER)

| Check | Result |
|---|---|
| Import a 4K DX12 video texture into wgpu 30 and draw it, 8-bit (NV12) and 10-bit (P010) | Pass, every pixel correct, about 65 µs per frame |
| Hand-over from a separate GPU queue using a fence, as a decoder does | Pass |
| FFmpeg decodes 4K60 H.264 through DX12 | About 250 fps |
| FFmpeg decodes 4K60 10-bit HEVC through DX12 | Works. Speed not established, because the test did not wait for the GPU |
| Networking DLLs or crates in the test program | None |

**Not tested yet:** FFmpeg decoding on wgpu's own device, end to end. That is milestone 0, and nothing else starts until it passes.

### Alternatives

| Option | Why not |
|---|---|
| gpui 0.3 | Its video surface is an empty stub on Windows |
| windows-reactor (WinUI 3) | Most native look, but Microsoft labels it a preview, and it needs the Windows App Runtime |
| Slint | Credible. Its licence is GPL, royalty-free with conditions, or commercial. Video import not tested |
| iced | Also uses wgpu, but its last release was December 2025 |
| Qt (cxx-qt) | Mature, but adds C++, a second build system and large DLLs |
| Electron, Tauri | Browser-based, so ruled out |

### Costs of this choice

- egui draws its own controls, so the app will not look like a standard Windows app. It needs a deliberate theme.
- egui makes breaking releases often. Pin versions and upgrade on purpose.

## 3. Layout

```
+--------------+--------------------------------------+
|              |                                      |
|  Folder      |  Viewer                              |
|  tree        |  (image, animation or video)         |
|              |                                      |
|              +--------------------------------------+
|              |  Files                               |
|              |  (thumbnails or details)             |
+--------------+--------------------------------------+
|  Status: position, name, size, dimensions, zoom     |
+-----------------------------------------------------+
```

- All dividers can be dragged, and the layout is remembered.
- An optional Info panel shows metadata and a histogram.
- Full screen shows only the viewer. The current file stays the same on entry and exit.

### Folder tree

- Shows drives, mapped drives and `\\server\share` paths. Folders load when expanded.
- Selecting a folder lists its files. "Show files in subfolders" is on the right-click menu.

### Files pane

- Views: thumbnails, filmstrip and details with selectable columns. Thumbnail size has a slider.
- Sort by name (natural order), date modified, date taken, size, type or dimensions.
- Filter by type or typed text.

### Selection and navigation

**The selected file is always the file in the viewer.** Selecting a file displays it. Moving in the viewer moves the selection in the files pane.

| Key | Viewer has focus | Files pane has focus |
|---|---|---|
| Left / Right | Previous / next file | Previous / next file |
| Up / Down | Previous / next file | Up / down one row |
| Page Up / Page Down | Previous / next file | Up / down one page |
| Home / End | First / last file | First / last file |

When keys are held down, the viewer shows the best image it already has and drops decodes that are out of date. It never queues them.

## 4. Very large folders and network shares

Design size: 100,000 files in normal use, tested at 500,000. In a quick test, Windows listed 100,000 local files in about 0.13 s, so listing is not the problem. Reading every file for thumbnails is.

1. **Listing streams in.** The first files appear at once, and the rest arrive in the background. Only visible rows are drawn.
2. **Thumbnails are made on demand:** visible files first, then one screen ahead. Scrolling away cancels the work.
3. **Automatic background thumbnails have a limit:** 5,000 files in a local folder, 500 on a network folder. Both are settings.
4. **Above the limit, a bar appears** and does not block anything:

   > This folder has 48,210 files. Thumbnails will load as you scroll. [Generate all]

5. **"Generate all" and subfolder view ask first when over the limit.** The prompt gives the number of files found so far. Both have progress, pause and cancel.
6. **Sorting by date taken or dimensions reads every file,** so it asks first in the same way.
7. **Background work gives way.** It runs at low priority, leaves two CPU cores free, and pauses while a video plays.

### Extra rules for network folders

- At most four reads at once per share, fewer if the share responds slowly.
- Use the small preview embedded in the photo when there is one, instead of reading the whole file.
- Each share has its own worker threads. A dead share shows "Not responding" and does not affect other folders.
- Change notifications are unreliable on some shares, so also refresh on F5 and when the window regains focus.

## 5. Viewer

### Images

- Zoom: fit, fit width, fit height, 100%, in and out at the pointer, and lock zoom between files. Drag to pan, with an overview box when zoomed in.
- Rotate and flip the view. This is never saved.
- EXIF orientation and ICC colour profiles are applied.
- Images larger than the GPU texture limit are drawn in tiles.
- The next and previous files are decoded in advance, within a memory limit.
- Multi-page TIFF and ICO have page controls.
- Overlays: file information, pixel values, histogram, and shadow and highlight clipping.

### Animations (GIF, WebP, APNG, animated AVIF)

- Play from a small buffer of decoded frames, so long animations do not fill memory. Short ones stay in memory.
- Follow the timing and loop count in the file.
- Controls: play and pause buttons, step one frame, change speed. In the normal layout they always show.
- Animations of two seconds or more have a progress bar that can be clicked and dragged.

### Video

- Containers: MP4, MOV, MKV, WebM, AVI, WMV, MPEG and TS. Codecs: whatever our FFmpeg build decodes, including H.264, HEVC, VP9 and AV1.
- Uses hardware decoding, with automatic fallback to the CPU.
- Controls: play, pause, seek with preview, step one frame, speed, volume, mute, loop, audio track, subtitle track.
- In the normal layout the control bar always shows, below the picture. In full screen and viewer only it lies over the picture, and hides until the pointer moves.
- Audio is the master clock. Video starts muted or with sound, as set by the user.
- Moving to the next file stops playback at once.
- HDR output is not required. HDR files are converted to normal range so their colours look right.

### Other viewing features

- **Metadata:** show EXIF, IPTC and XMP.
- **Compare:** two to four images with linked zoom and pan. Ctrl+click selects them.
- **Slideshow:** interval, order, loop, full screen, fade.
- **Hand-off:** copy the image or file path to the clipboard, show in Explorer, open in another program. "Show in Explorer" always uses Explorer itself, because other file managers that take over folders do not learn which file to select.
- **Interface:** dark and light themes, editable shortcuts, start with a file or folder, optional file associations.

### Not included

- Editing, saving, converting, lossless JPEG changes and metadata editing.
- Rename, copy, move, delete and new folder.
- Ratings, labels, tags, favourites, catalogue, catalogue search and duplicate finder.
- Batch tools, contact sheets, printing, scanning, screen capture and uploads.

These can be reconsidered later. Nothing in the first version should be built for them in advance.

## 6. What the app writes, and where

| What | Where | Contents |
|---|---|---|
| Settings | `%APPDATA%\ViewperDuper` | Options, shortcuts, window layout |
| Last place | Same folder | One folder, the selected file and the scroll position. Each new place replaces the old one |
| Temporary files | `%TEMP%\ViewperDuper` | Thumbnails |

Nothing else is written anywhere, apart from registry entries if the user turns on file associations.

### Last place

- The app opens where you left off. Starting it with a file or folder goes there instead.
- If the last folder is missing or its share is offline, the app opens the nearest folder that exists, without waiting on the share.

### Temporary files

- On exit, if temporary files exist, the app asks:

  > Clear temporary files? Thumbnails are using 1.2 GB. Keeping them makes these folders open faster next time. [Clear] [Keep]

- A setting can change this to always clear or always keep. The default is to ask.
- Thumbnails are in one database file, so clearing is quick even after viewing 100,000 files.
- File and folder names are stored only as hashes. Kept thumbnails still show what was viewed, and the settings page says so.
- The cache has a size limit, 2 GB by default. The oldest thumbnails go first.
- If Windows shuts down or the app crashes, there is no prompt. The next normal exit asks instead.
- Clearing removes only the app's own files, and waits if another window of the app is still using them.

### No other history

- No recent files list. Folder back and forward works during a session and is forgotten on exit.
- The app does not add entries to Windows "Recent" lists. Windows may add its own when a file is opened from Explorer.
- Logs and crash reports are off by default and never contain file names.

### How view only is enforced

1. Media files are opened read-only and shared, so other programs can still rename or delete them.
2. One small module does all writing, and it accepts only the two folders above. A lint rule fails the build if other code calls a file-writing function.
3. An automated test records a folder's names, sizes, dates and contents, browses it with every feature, then checks that nothing changed.

Windows may update a file's "last accessed" time when any program reads it, if that option is on. The app does not control this.

## 7. No internet: how it is enforced

1. **No networking code.** The build fails if a networking crate enters the dependency tree, or if our program or a bundled DLL imports a Windows networking library (`ws2_32`, `winhttp`, `wininet`). If a needed library breaks this rule, it must be reviewed and recorded, not silently allowed.
2. **FFmpeg is built with networking off** and without playlist formats. The app hands it file data, so FFmpeg never opens a path or address itself.
3. **Links inside files are never followed.** This covers SVG references, playlists and metadata links.
4. **LAN shares go through Windows** as ordinary file paths. WebDAV paths (`@SSL`, `DavWWWRoot`) are refused, because they can reach internet servers.
5. **Online-only cloud files are not opened.** Reading an online-only OneDrive file makes Windows download it. These files show a cloud icon.
6. No update check, telemetry, crash upload or online help.

## 8. Formats

| Group | Read |
|---|---|
| First | JPEG, PNG, APNG, GIF, WebP, BMP, TIFF, ICO, AVIF, HEIC, and the video formats in section 5 |
| Second, still version 1 | Camera RAW (CR2, CR3, NEF, ARW, DNG, ORF, RAF, RW2), JPEG XL, PSD (flattened image), TGA, SVG |
| On request | JPEG 2000, OpenEXR, PDF, DICOM and others |

- RAW files show the camera's embedded preview first. Full development runs only when asked.
- File type is detected from content, not only from the extension.
- A damaged file shows an error tile. It must never crash the app.

## 9. Performance targets

Goals for the reference PC with local SSD files. `tools/benchmark.py` measures them in the real window.

| Action | Target | Measured 2026-12-23 |
|---|---|---|
| Start to usable window | under 0.5 s | 0.32 to 0.36 s (20 starts) |
| Next image, already prepared | next screen refresh | ready 8 of 8 times |
| Next image, not prepared (24 MP JPEG) | preview under 30 ms, full image under 100 ms | preview 17 ms, full image 50 to 67 ms (camera files, 6 to 16 MB) |
| Open a folder of 100,000 files | first rows under 100 ms, sorted by name under 1 s | 80 ms, 0.11 s |
| Scroll a folder of 500,000 files | no frame over 16 ms | slowest 5 ms |
| 4K60 video | no dropped frames, under 10% total CPU | 2 (H.264) and 4 (10-bit HEVC) of 36,000 in 10 minutes, both playing at once, 0.6% each |
| Memory, browsing 100,000 files | under 1.5 GB including caches | 1.1 GB |
| Idle | no redraws, about 0% CPU | none, 0% |

- The picture test used eight unedited photos from Nikon, Canon, Sony and Panasonic cameras, some of them twice.
- The drivers of all graphics cards start side by side while the window is being made. One after the other, they took most of the start.
- Large JPEGs are decoded on all cores (`crates/decode/src/parallel.rs`). The pixels are exactly those of libjpeg-turbo, and files that do not fit this method are decoded the normal way.
- The pictures before and after the current one wait until the current one is on screen.
- A 60 fps video on a 59.94 Hz screen must lose one frame every 17 seconds.
- When other programs use every core, video can still skip frames. The program raises its priority a little while a video plays.

## 10. Structure

A Cargo workspace, so each part can be tested without the interface.

| Crate | Job | Main libraries |
|---|---|---|
| `app` | Window, panels, input | egui, eframe |
| `render` | Image tiles, video frames, colour | wgpu (DX12) |
| `decode` | Images, animations, thumbnails, metadata | libjpeg-turbo, image, gif, libwebp, libheif, jxl-oxide, rawler |
| `video` | Decode, audio, sync, seek | FFmpeg, cpal |
| `files` | Listing, watching, share handling. Read only | windows, notify |
| `storage` | Settings, last place, temporary thumbnails. The only crate that writes | rusqlite |

- Every job carries a priority and a cancel flag. Order: current file, visible thumbnails, next files, background.
- Decoders handle untrusted files. Set size and memory limits, and fuzz our own parsers.
- LGPL libraries such as FFmpeg and libheif ship as separate DLLs.

### Needed on the build PC

- Rust 1.95 or later, required by egui 0.38.
- NASM and LLVM (libclang), for libjpeg-turbo and the FFmpeg bindings.
- An LGPL FFmpeg development build, made by vcpkg from the settings in this repository. A GPL build cannot be used.

## 11. Milestones

| # | Delivers | Done when |
|---|---|---|
| 0 | **Prototype:** FFmpeg decoding on wgpu's device inside an egui window, plus a scrolling grid of 500,000 fake files | 4K60 H.264 and 10-bit HEVC play for 10 minutes with no dropped frames. Scrolling stays under 16 ms per frame |
| 1 | **Browse and view:** layout, tree, files pane, thumbnails, navigation, first image formats, large-folder and network rules, last place, exit prompt | Usable as a daily image viewer. The "nothing changed" test passes |
| 2 | **Motion:** animations, video with sound, seeking, video thumbnails | The animation and video parts of section 5 are complete |
| 3 | **Finish version 1:** metadata panel, compare, slideshow, second format group, associations, installer | Section 9 targets met |

If milestone 0 fails, the fallback is decoding with DX11 and sharing the textures with DX12. FFmpeg's DX11 decoding also works on the reference PC.

## 12. Default shortcuts and sources

All shortcuts can be changed. Most follow XnView's documented defaults.

| Key | Action | Key | Action |
|---|---|---|---|
| `+` / `-` | Zoom in / out | Space | Play / pause |
| `*` | 100% | `,` / `.` | Previous / next frame |
| `/` | Fit | Ctrl+L | Slideshow |
| Enter | Viewer only / normal layout | Ctrl+F | Filter files |
| F11 | Full screen | Ctrl+C | Copy image |
| Esc | Leave full screen or cancel | Ctrl+Shift+C | Copy file path |
| Shift+Left / Right | Rotate view. For video: seek 5 s | F5 | Refresh |
| Shift+H / Shift+V | Flip view | Backspace | Parent folder |
| I | File information | Alt+Left / Right | Folder back / forward |

Sources, read 2026-12-23:

- XnView MP product page: https://www.xnview.com/en/xnview-mp/
- XnView FAQ: https://www.xnview.com/en/faq/
- "XnViewMP for Beginners" (Roger Carter, 2017): https://www.xnview.com/download/XnViewMP%20for%20Beginners.pdf
- Release notes thread, part read as a summary: https://newsgroup.xnview.com/viewtopic.php?p=218982
- Shortcut pages of the old XnView wiki, from the Internet Archive. These describe XnView Classic, so MP may differ.

Where these sources are silent, this spec is our own design.

## 13. Open points for review

1. Page Up and Page Down change file in the viewer, but move one page in the files pane.
2. The automatic thumbnail limits are 5,000 local and 500 network files.
