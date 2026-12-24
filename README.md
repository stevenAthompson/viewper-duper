<p align="center"><img src="Viewper-Duper.svg" width="200" alt="The mascot: a photo print with googly eyes and a smile"></p>

<h1 align="center">Viewper Duper</h1>

<p align="center"><b>Looks at your pictures. Keeps its hands off them.</b></p>

Viewper Duper is a picture and video viewer for Windows. It opens in a third of a second, flips through huge folders without choking, and has no way to edit, rename, move or delete your files. The mascot has two eyes and no hands. That is also the security model.

**[Download the latest version](../../releases/latest)** (free, open source, Windows 10 and 11)

![Viewper Duper showing a selfie taken by the Curiosity rover on Mars, with folders on the left and thumbnails below](docs/screenshot.webp)

## Why this one?

You already have a program that opens JPEGs. Here is what might make you switch.

**Your originals are safe from you.** Most viewers can also crop, rotate and save, which is handy until a stray key press does it to the only copy of your wedding photos. Here, there is nothing to press. An automated test browses a folder with the program's features, then checks that every name, date and byte is still the same.

**It is quick.** A 24-megapixel photo is on screen in 17 milliseconds as a preview and in under 70 as the full picture. The next one is usually ready before you ask for it.

**It is not scared of your Downloads folder.** It lists and sorts 100,000 files in about a tenth of a second. When a folder is so large that making thumbnails would keep your disk or network busy, it asks first.

<img src="docs/movie.svg" align="right" width="190" alt="The mascot with 3D glasses and a bucket of popcorn">

**Video lives here too.** Pictures, videos and animations share one window and the same arrow keys. Your graphics card does the decoding: in our test, 4K video at 60 frames per second used half a percent of the processor and skipped none of its 1,801 frames. GIFs get a pause button, a progress bar and single-frame stepping, so you can finally find out what the cat was looking at.

**It minds its own business.** There is no networking code in it, and the build fails if any sneaks in. That means no account, no telemetry and no "What's new" window. It also leaves online-only cloud files alone, so scrolling past them does not download them. It remembers your settings and the last folder you had open. Thumbnails go in your temp folder, and when you close the program it offers to throw them away.

**It is free at work, too.** [XnView MP](https://www.xnview.com/en/xnview-mp/) and [IrfanView](https://www.irfanview.com/main_what_is_engl.htm) are excellent, and free at home, but companies have to buy a licence. This one is GPL everywhere.

![Playing the video of the Perseverance rover's parachute opening above Mars, with play, step, volume, speed and loop controls](docs/video.webp)

## When to use something else

- **You want to edit, convert or rename pictures.** Use XnView MP or IrfanView. We will still be here when you want to look at the result.
- **You want albums, tags and face recognition.** [digiKam](https://www.digikam.org/) is free and does all three.
- **You are on a Mac, on Linux, or on a PC without DirectX 12.** Sorry. The eyes only work on Windows.

This is version 0.1.0, and so far it has been tested on one PC with Windows 11. If it misbehaves on yours, please [open an issue](../../issues).

## What it opens

| Kind | Formats |
|---|---|
| Pictures | JPEG, PNG, WebP, HEIC, AVIF, JPEG XL, TIFF, BMP, GIF, ICO, PSD, TGA, SVG |
| Camera RAW | CR2, CR3, NEF, ARW, DNG, ORF, RAF, RW2 |
| Animations | GIF, WebP, APNG, AVIF |
| Video | MP4, MOV, MKV, WebM, AVI, WMV, MPEG, TS |

You can also zoom, rotate and flip the view, compare up to four pictures side by side, run a slideshow, and see the histogram and camera details. Rotating only turns what you see. The file never finds out.

## Install

Get the installer or the portable zip from the [releases page](../../releases/latest). The program and its installer are signed by Infinidim Enterprises LLC. Windows may still warn you, because it is wary of programs that few people have downloaded yet.

You need 64-bit Windows 10 (version 2004) or 11, a graphics card with DirectX 12, and Microsoft's [Visual C++ runtime](https://aka.ms/vc14/vc_redist.x64.exe). Most PCs already have the runtime, and the installer tells you if yours does not.

## Keys

| Key | Action | Key | Action |
|---|---|---|---|
| Arrows, Page Up / Down | Next and previous file | Space | Play / pause |
| `+` `-` `*` `/` | Zoom in, out, 100%, fit | `,` `.` | Previous / next frame |
| Enter | Viewer only | F11 | Full screen |
| Ctrl+F | Filter files | Ctrl+L | Slideshow |
| I | File information | Ctrl+C | Copy picture |

The rest are in Settings, where you can change all of them.

<img src="docs/asleep.svg" align="right" width="190" alt="The mascot asleep">

## The small print on the numbers

They were measured on a Ryzen 7 9800X3D with an RTX 4070 Ti SUPER and files on a local SSD, so expect less from an older PC. [SPEC.md](SPEC.md) has the full table, and `tools/benchmark.py` measures your own. When you stop touching it, Viewper Duper stops drawing and uses about 0% of the processor. It is asleep. Do not feel bad about waking it.

## Building it yourself

It is written in Rust, with FFmpeg for video and DirectX 12 for drawing. [BUILDING.md](BUILDING.md) has the steps, and [SPEC.md](SPEC.md) explains what the program does and why.

## Licence and credits

Copyright 2026 Infinidim Enterprises LLC. Free software under the [GNU General Public License](LICENSE), version 3 or any later version, without any warranty.

FFmpeg, libheif, libde265 and rawler are used under the LGPL. Their source code is in the `library-sources` zip of each release, and all licence texts are in the program's `licences` folder.

The space pictures in the screenshots come from NASA: NASA/JPL-Caltech/MSSS (rovers), NASA/JPL-Caltech (parachute, helicopter), NASA/JPL/Space Science Institute (Saturn), NASA/JHUAPL/SwRI (Pluto), and NASA, ESA, CSA and STScI (nebulae). NASA does not endorse Viewper Duper. It has Mars to worry about.
