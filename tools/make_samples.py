"""Makes the small test pictures in crates/decode/tests/samples. Needs Pillow and ffmpeg.

Every picture is 64x48 with red, green, blue and light grey quarters, so a test can check colours and orientation.
"""
import struct, subprocess, tempfile
from pathlib import Path
from PIL import Image
from PIL.TiffImagePlugin import IFDRational

OUT = Path(__file__).resolve().parent.parent / "crates/decode/tests/samples"
COLORS = [(200, 40, 40), (40, 180, 60), (40, 60, 200), (230, 230, 230)]
W, H = 64, 48


def pattern(mode="RGB"):
    im = Image.new("RGB", (W, H))
    for i, c in enumerate(COLORS):
        im.paste(c, (i % 2 * W // 2, i // 2 * H // 2, (i % 2 + 1) * W // 2, (i // 2 + 1) * H // 2))
    if mode == "RGBA":
        im.putalpha(255)
        im.paste((0, 0, 0, 0), (W // 2, H // 2, W, H))
    return im


def save(im, name, **kw): im.save(OUT / name, **kw)


def planar():
    """A TIFF with one plane per colour, written by hand because Pillow cannot make one."""
    data = b"".join(c.tobytes() for c in pattern().split()); n = W * H
    bits, offs, lens = 8 + len(data), 8 + len(data) + 6, 8 + len(data) + 18
    tags = [(256, 3, 1, W), (257, 3, 1, H), (258, 3, 3, bits), (259, 3, 1, 1), (262, 3, 1, 2), (273, 4, 3, offs), (277, 3, 1, 3), (278, 3, 1, H), (279, 4, 3, lens), (284, 3, 1, 2)]
    ifd = lens + 12
    out = struct.pack("<2sHI", b"II", 42, ifd) + data + struct.pack("<3H", 8, 8, 8) + struct.pack("<3I", 8, 8 + n, 8 + 2 * n) + struct.pack("<3I", n, n, n)
    out += struct.pack("<H", len(tags)) + b"".join(struct.pack("<HHII", *t) for t in tags) + struct.pack("<I", 0)
    (OUT / "planar.tif").write_bytes(out)


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    p, a = pattern(), pattern("RGBA")
    save(p, "rgb.jpg", quality=95, subsampling=0)
    save(p, "progressive.jpg", quality=92, progressive=True)
    save(p.convert("L"), "gray.jpg", quality=95)
    save(p.convert("CMYK"), "cmyk.jpg", quality=95)
    # Stored turned, with the EXIF tag that turns it back.
    back = {2: 0, 3: 3, 4: 1, 5: 5, 6: 2, 7: 6, 8: 4}  # Image.Transpose values
    for tag, op in back.items():
        ex = Image.Exif(); ex[0x0112] = tag; ex[0x010F] = "Maker"; ex[0x0110] = "Model"
        save(p.transpose(op), f"exif{tag}.jpg", quality=95, subsampling=0, exif=ex)
    ex = Image.Exif(); ex[0x010F] = "Maker"; ex[0x0110] = "Model"
    ex[0x8769] = {0x9003: "2024:05:06 07:08:09", 0x829A: IFDRational(1, 250), 0x829D: IFDRational(28, 10), 0x8827: 400}
    ex[0x8825] = {1: "S", 2: (33.0, 30.0, 0.0), 3: "E", 4: (151.0, 15.0, 0.0)}
    save(p, "meta.jpg", quality=95, subsampling=0, exif=ex)
    save(p, "rgb.png"); save(a, "alpha.png"); save(p.quantize(4), "palette.png")
    save(p.convert("L"), "gray.png");
    save(p, "rgb.bmp"); save(p.quantize(4), "palette.bmp")
    save(p, "rgb.tga"); save(p, "rle.tga", compression="tga_rle"); save(a, "alpha.tga")
    save(p, "rgb.gif"); save(p, "lossy.webp", quality=95); save(p, "lossless.webp", lossless=True); save(a, "alpha.webp", lossless=True)
    frames = [p, p.transpose(Image.Transpose.ROTATE_180), p]
    save(frames[0], "moving.gif", save_all=True, append_images=frames[1:], duration=[50, 200, 70], loop=0)
    save(frames[0], "moving.png", save_all=True, append_images=frames[1:], duration=[50, 200, 70], loop=2)
    save(frames[0], "moving.webp", save_all=True, append_images=frames[1:], duration=[50, 200, 70], loop=0, lossless=True)
    big = Image.new("RGB", (256, 256)); big.paste(p.resize((256, 256), Image.Resampling.NEAREST))
    save(big, "sizes.ico", sizes=[(16, 16), (48, 48), (256, 256)])
    save(big, "sizes_bmp.ico", sizes=[(16, 16), (48, 48)], bitmap_format="bmp")
    for name, comp in {"raw": None, "lzw": "tiff_lzw", "deflate": "tiff_adobe_deflate", "packbits": "packbits", "jpeg": "jpeg"}.items():
        save(p, f"{name}.tif", compression=comp)
    save(a, "alpha.tif"); save(p.convert("CMYK"), "cmyk.tif"); save(p.quantize(4), "palette.tif")
    save(p.convert("L").point(lambda v: 255 * (v > 120)).convert("1"), "bilevel.tif", compression="group4")
    save(p.quantize(4).quantize(4), "palette_lzw.tif", compression="tiff_lzw")
    # Icons with a palette and a see-through mask, as made by old Windows programs.
    q = p.resize((32, 24), Image.Resampling.NEAREST).quantize(4)
    rows = [q.crop((0, y, 32, y + 1)).tobytes() for y in reversed(range(24))]
    pal = q.getpalette()[:12] + [0] * 756
    dib = struct.pack("<IiiHHIIiiII", 40, 32, 48, 1, 8, 0, 0, 0, 0, 0, 0) + b"".join(bytes([pal[i * 3 + 2], pal[i * 3 + 1], pal[i * 3], 0]) for i in range(256))
    dib += b"".join(rows) + b"".join(b"\0\0\xff\xff" if y < 12 else b"\0\0\0\0" for y in range(24))
    (OUT / "alpha_mask.ico").write_bytes(struct.pack("<HHH", 0, 1, 1) + struct.pack("<BBBBHHII", 32, 24, 0, 0, 1, 8, len(dib), 22) + dib)
    save(p, "pages.tif", save_all=True, append_images=[p.transpose(Image.Transpose.ROTATE_180), p])
    (OUT / "drawing.svg").write_text('<svg xmlns="http://www.w3.org/2000/svg" width="64" height="48">' + "".join(
        f'<rect x="{i % 2 * 32}" y="{i // 2 * 24}" width="32" height="24" fill="rgb{c}"/>' for i, c in enumerate(COLORS))
        + '<image href="file:///C:/Windows/Web/Screen/img100.jpg" width="64" height="48"/><image href="http://127.0.0.1:9/x.png" width="64" height="48"/></svg>')
    for name, rle, mode in [("raw", False, 3), ("rle", True, 3), ("cmyk", True, 4)]:
        planes = p.split() if mode == 3 else [c.point(lambda v: 255 - v) for c in p.convert("CMYK").split()]
        data = [c.tobytes()[y * W:(y + 1) * W] for c in planes for y in range(H)]
        if rle:
            pack = [b"".join(struct.pack("bB", -31, r[i]) for i in (0, 32)) for r in data]
            body = struct.pack(">H", 1) + b"".join(struct.pack(">H", len(r)) for r in pack) + b"".join(pack)
        else: body = struct.pack(">H", 0) + b"".join(data)
        (OUT / f"{name}.psd").write_bytes(b"8BPS" + struct.pack(">H6xHIIHH", 1, len(planes), H, W, 8, mode) + struct.pack(">III", 0, 0, 0) + body)
    with tempfile.TemporaryDirectory() as t:
        for i, f in enumerate(frames): f.save(f"{t}/f{i}.png")
        def ff(*args): subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", *args], check=True)
        still = ["-i", f"{t}/f0.png"]
        yuv = "scale=out_color_matrix=bt709:out_range=pc,format="
        tags = ["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "iec61966-2-1", "-color_range", "pc"]
        ff(*still, "-vf", yuv + "yuv444p", *tags, "-c:v", "libaom-av1", "-still-picture", "1", "-crf", "10", str(OUT / "rgb.avif"))
        ff(*still, "-vf", yuv + "yuv420p10le", *tags, "-c:v", "libaom-av1", "-still-picture", "1", "-crf", "10", str(OUT / "ten_bit.avif"))
        ff("-framerate", "10", "-i", f"{t}/f%d.png", "-vf", yuv + "yuv444p", *tags, "-c:v", "libaom-av1", "-crf", "10", str(OUT / "moving.avif"))
        ff(*still, "-c:v", "libjxl", "-distance", "0.5", str(OUT / "rgb.jxl"))
        ff(*still, "-pix_fmt", "rgb48be", str(OUT / "rgb16.png"))
        ff(*still, "-pix_fmt", "rgb48le", str(OUT / "rgb16.tif"))
    planar()
    print(f"{len(list(OUT.iterdir()))} files, {sum(f.stat().st_size for f in OUT.iterdir()) // 1024} KB")


main()
