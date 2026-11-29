#!/usr/bin/env python3
"""Recompresses PNG files losslessly, keeping every pixel identical.

  python3 scripts/optimize-png.py website/og.png website/apple-touch-icon.png

For each file it tries every PNG row filter strategy with zlib at maximum
compression, keeps only the chunks that affect how the image looks, converts to
a palette when there are 256 colours or fewer, and writes the smallest result.
It decodes the result again and refuses to write anything whose pixels differ.
Standard library only. Handles 8-bit, non-interlaced RGB, RGBA, grey and
palette images, which is what this project uses.
"""
import struct
import sys
import zlib

SIGNATURE = b"\x89PNG\r\n\x1a\n"
# Chunks that change how browsers render an image. Everything else (bKGD,
# tEXt, tIME, pHYs, ...) is metadata and is dropped.
KEEP = {"PLTE", "tRNS", "gAMA", "cHRM", "sRGB", "iCCP", "sBIT"}
CHANNELS = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}


def chunks(data: bytes):
    assert data[:8] == SIGNATURE, "not a PNG"
    i = 8
    while i < len(data):
        (n,) = struct.unpack(">I", data[i:i + 4])
        yield data[i + 4:i + 8].decode("latin-1"), data[i + 8:i + 8 + n]
        i += 12 + n


def paeth(a: int, b: int, c: int) -> int:
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    return a if pa <= pb and pa <= pc else b if pb <= pc else c


def decode(data: bytes):
    """Returns (header fields, chunks to keep, rows of raw RGBA-or-index bytes)."""
    parts = list(chunks(data))
    w, h, depth, ctype, _, _, interlace = struct.unpack(">IIBBBBB", parts[0][1])
    if depth != 8 or interlace:
        raise SystemExit("only 8-bit, non-interlaced PNGs are supported")
    raw = zlib.decompress(b"".join(c for t, c in parts if t == "IDAT"))
    bpp = CHANNELS[ctype]
    stride = w * bpp
    rows, prev, i = [], bytearray(stride), 0
    for _ in range(h):
        kind, line = raw[i], bytearray(raw[i + 1:i + 1 + stride])
        i += 1 + stride
        for x in range(stride):
            a = line[x - bpp] if x >= bpp else 0
            b = prev[x]
            if kind == 1:
                line[x] = (line[x] + a) & 255
            elif kind == 2:
                line[x] = (line[x] + b) & 255
            elif kind == 3:
                line[x] = (line[x] + ((a + b) >> 1)) & 255
            elif kind == 4:
                line[x] = (line[x] + paeth(a, b, prev[x - bpp] if x >= bpp else 0)) & 255
        rows.append(bytes(line))
        prev = line
    extra = [(t, c) for t, c in parts if t in KEEP]
    return (w, h, ctype, bpp), extra, rows


def to_rgba(ctype: int, extra, rows) -> list[bytes]:
    """Every pixel as RGBA, to compare two encodings of the same image."""
    if ctype == 6:
        return rows
    out = []
    if ctype == 3:
        plte = dict(extra)["PLTE"]
        trns = dict(extra).get("tRNS", b"")
        table = [plte[i * 3:i * 3 + 3] + bytes([trns[i] if i < len(trns) else 255]) for i in range(len(plte) // 3)]
        return [b"".join(table[p] for p in r) for r in rows]
    for r in rows:
        if ctype == 2:
            out.append(b"".join(r[x:x + 3] + b"\xff" for x in range(0, len(r), 3)))
        elif ctype == 0:
            out.append(b"".join(bytes([v, v, v, 255]) for v in r))
        elif ctype == 4:
            out.append(b"".join(bytes([r[x], r[x], r[x], r[x + 1]]) for x in range(0, len(r), 2)))
    return out


def filter_row(kind: int, line: bytes, prev: bytes, bpp: int) -> bytes:
    if kind == 0:
        return line
    out = bytearray(len(line))
    for x in range(len(line)):
        a = line[x - bpp] if x >= bpp else 0
        b = prev[x]
        if kind == 1:
            p = a
        elif kind == 2:
            p = b
        elif kind == 3:
            p = (a + b) >> 1
        else:
            p = paeth(a, b, prev[x - bpp] if x >= bpp else 0)
        out[x] = (line[x] - p) & 255
    return bytes(out)


def candidates(rows: list[bytes], bpp: int):
    """Yields filtered image data for each filter strategy."""
    zero = bytes(len(rows[0]))
    filtered = []  # filtered[y][kind]
    prev = zero
    for line in rows:
        filtered.append([filter_row(k, line, prev, bpp) for k in range(5)])
        prev = line
    for kind in range(5):
        yield b"".join(bytes([kind]) + f[kind] for f in filtered)
    # The usual heuristic: per row, the filter with the smallest sum of
    # absolute (signed) values.
    def cost(row: bytes) -> int:
        return sum(v if v < 128 else 256 - v for v in row)
    yield b"".join(bytes([k]) + f[k] for f in filtered for k in [min(range(5), key=lambda k: cost(f[k]))])


def encode(w, h, ctype, bpp, extra, rows) -> bytes:
    best = None
    for data in candidates(rows, bpp):
        for strategy in (zlib.Z_DEFAULT_STRATEGY, zlib.Z_FILTERED):
            c = zlib.compressobj(9, zlib.DEFLATED, 15, 9, strategy)
            z = c.compress(data) + c.flush()
            if best is None or len(z) < len(best):
                best = z

    def chunk(kind: str, body: bytes) -> bytes:
        tag = kind.encode("latin-1")
        return struct.pack(">I", len(body)) + tag + body + struct.pack(">I", zlib.crc32(tag + body))

    header = struct.pack(">IIBBBBB", w, h, 8, ctype, 0, 0, 0)
    # Colour chunks must come before PLTE, and tRNS after it.
    order = ["iCCP", "sRGB", "gAMA", "cHRM", "sBIT", "PLTE", "tRNS"]
    extra = sorted(extra, key=lambda tc: order.index(tc[0]))
    return SIGNATURE + chunk("IHDR", header) + b"".join(chunk(t, c) for t, c in extra) + chunk("IDAT", best) + chunk("IEND", b"")


def variants(w, h, ctype, bpp, extra, rows):
    """The image in each colour type that represents it exactly."""
    yield ctype, bpp, extra, rows
    rgba = to_rgba(ctype, extra, rows)
    pixels = {r[x:x + 4] for r in rgba for x in range(0, len(r), 4)}
    colour_chunks = [(t, c) for t, c in extra if t not in ("PLTE", "tRNS")]
    if ctype == 6 and all(p[3] == 255 for p in pixels):
        yield 2, 3, colour_chunks, [b"".join(r[x:x + 3] for x in range(0, len(r), 4)) for r in rgba]
    if ctype != 3 and len(pixels) <= 256 and not any(t == "sBIT" for t, _ in extra):
        # Opaque colours last, so tRNS can stop at the last transparent one.
        table = sorted(pixels, key=lambda p: p[3] == 255)
        index = {p: i for i, p in enumerate(table)}
        plte = b"".join(p[:3] for p in table)
        trns = bytes(p[3] for p in table if p[3] != 255)
        chunks_ = colour_chunks + [("PLTE", plte)] + ([("tRNS", trns)] if trns else [])
        yield 3, 1, chunks_, [bytes(index[r[x:x + 4]] for x in range(0, len(r), 4)) for r in rgba]


def optimize(path: str) -> None:
    original = open(path, "rb").read()
    (w, h, ctype, bpp), extra, rows = decode(original)
    want = to_rgba(ctype, extra, rows)
    best = original
    for v_ctype, v_bpp, v_extra, v_rows in variants(w, h, ctype, bpp, extra, rows):
        out = encode(w, h, v_ctype, v_bpp, v_extra, v_rows)
        (_, _, c2, _), e2, r2 = decode(out)
        if to_rgba(c2, e2, r2) != want:
            raise SystemExit(f"{path}: re-encoding changed pixels; nothing written")
        if len(out) < len(best):
            best = out
    if best is original:
        print(f"{path}: already optimal ({len(original)} bytes)")
        return
    open(path, "wb").write(best)
    print(f"{path}: {len(original)} -> {len(best)} bytes ({100 * (len(original) - len(best)) // len(original)}% smaller), pixels identical")


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    for p in sys.argv[1:]:
        optimize(p)
