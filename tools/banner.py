#!/usr/bin/env python3
"""Puts a decrypted .3ds/.cci image's HOME Menu look beside its build, for
frontends: icon.png and name.txt from its SMDH, and from its banner
banner.bin as it is, banner.cgfx (the 3D model and its animations, the
regional ones as banner.<region>.cgfx), banner.bcwav and banner.wav (the
jingle).

usage: banner.py game.3ds folder
"""
import os
import struct
import sys
import zlib

REGIONS = ["eur-english", "eur-french", "eur-german", "eur-italian", "eur-spanish", "eur-dutch", "eur-portuguese",
           "eur-russian", "jpn-japanese", "usa-english", "usa-french", "usa-spanish", "usa-portuguese"]


def exefs(path):
    with open(path, "rb") as rom:
        header = rom.read(0x200)
        if header[0x100:0x104] != b"NCSD":
            return {}
        first = struct.unpack_from("<I", header, 0x120)[0] * 0x200
        rom.seek(first)
        ncch = rom.read(0x200)
        if ncch[0x100:0x104] != b"NCCH":
            return {}
        at = first + struct.unpack_from("<I", ncch, 0x1A0)[0] * 0x200
        rom.seek(at)
        table = rom.read(0x200)
        files = {}
        for entry in range(10):
            name, offset, size = struct.unpack_from("<8sII", table, entry * 16)
            name = name.rstrip(b"\0").decode("ascii", "replace")
            if name and size:
                rom.seek(at + 0x200 + offset)
                files[name] = rom.read(size)
        return files


def png(path, width, height, rgb):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    lines = b"".join(b"\0" + rgb[y * width * 3:(y + 1) * width * 3] for y in range(height))
    with open(path, "wb") as out:
        out.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
                  + chunk(b"IDAT", zlib.compress(lines, 9)) + chunk(b"IEND", b""))


def icon(smdh, folder):
    if smdh[:4] != b"SMDH" or len(smdh) < 0x36C0:
        return
    # English, else Japanese: the long name where the short one is cut off
    for language in (1, 0):
        at = 0x8 + language * 0x200
        short, full = (" ".join(smdh[start:start + size].decode("utf-16-le", "replace").split("\0")[0].split())
                       for start, size in ((at, 0x80), (at + 0x80, 0x100)))
        if len(full) > len(short) and full.startswith(short.rstrip("…")):
            short = full
        if short:
            with open(os.path.join(folder, "name.txt"), "w", encoding="utf-8") as out:
                out.write(short)
            break
    # the large icon: 48x48 RGB565, in 8x8 tiles, each in Morton order
    rgb = bytearray(48 * 48 * 3)
    for index in range(48 * 48):
        tile, inside = divmod(index, 64)
        x, y = tile % 6 * 8, tile // 6 * 8
        for bit in range(3):
            x += (inside >> 2 * bit & 1) << bit
            y += (inside >> 2 * bit + 1 & 1) << bit
        value = struct.unpack_from("<H", smdh, 0x24C0 + index * 2)[0]
        r, g, b = value >> 11 & 31, value >> 5 & 63, value & 31
        rgb[(y * 48 + x) * 3:(y * 48 + x) * 3 + 3] = bytes((r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2))
    png(os.path.join(folder, "icon.png"), 48, 48, bytes(rgb))


def lz11(data):
    if not data or data[0] != 0x11:
        return None
    size, at = int.from_bytes(data[1:4], "little"), 4
    if size == 0:
        size, at = int.from_bytes(data[4:8], "little"), 8
    out = bytearray()
    while len(out) < size:
        flags = data[at]
        at += 1
        for bit in range(8):
            if len(out) >= size:
                break
            if not flags & 0x80 >> bit:
                out.append(data[at])
                at += 1
                continue
            kind = data[at] >> 4
            if kind == 0:
                length = ((data[at] & 0xF) << 4 | data[at + 1] >> 4) + 0x11
                distance = ((data[at + 1] & 0xF) << 8 | data[at + 2]) + 1
                at += 3
            elif kind == 1:
                length = ((data[at] & 0xF) << 12 | data[at + 1] << 4 | data[at + 2] >> 4) + 0x111
                distance = ((data[at + 2] & 0xF) << 8 | data[at + 3]) + 1
                at += 4
            else:
                length = kind + 1
                distance = ((data[at] & 0xF) << 8 | data[at + 1]) + 1
                at += 2
            for _ in range(length):
                out.append(out[-distance])
    return bytes(out)


def adpcm(data, coefficients, count):
    samples, old, older = [], 0, 0
    for frame in range(0, len(data), 8):
        scale, index = 1 << (data[frame] & 0xF), data[frame] >> 4 & 7
        first, second = coefficients[index * 2], coefficients[index * 2 + 1]
        for byte in data[frame + 1:frame + 8]:
            for nibble in (byte >> 4, byte & 0xF):
                if len(samples) == count:
                    return samples
                nibble -= 16 if nibble >= 8 else 0
                sample = max(-32768, min(32767, (nibble * scale * 2048 + first * old + second * older) >> 11))
                older, old = old, sample
                samples.append(sample)
    return samples


def wav(cwav, path):
    """the jingle as 16-bit PCM: DSP-ADPCM, PCM16 or PCM8."""
    if cwav[:4] != b"CWAV":
        return
    u16 = lambda at: struct.unpack_from("<H", cwav, at)[0]
    u32 = lambda at: struct.unpack_from("<I", cwav, at)[0]
    info = data = None
    for entry in range(min(u16(0x10), 4)):
        kind, offset, size = u16(0x14 + entry * 12), u32(0x18 + entry * 12), u32(0x1C + entry * 12)
        if kind == 0x7000:
            info = offset + 8
        elif kind == 0x7001:
            data = (offset + 8, offset + size)
    if info is None or data is None:
        return
    encoding, rate, count, table = cwav[info], u32(info + 4), u32(info + 12), info + 0x14
    channels = u32(table)
    if encoding > 2 or not 1 <= channels <= 2 or not rate or not count:
        return
    decoded = []
    for channel in range(channels):
        about = table + u32(table + 8 + channel * 8)
        start = data[0] + u32(about + 4)
        if encoding == 2:
            coefficients = struct.unpack_from("<16h", cwav, about + u32(about + 0xC))
            decoded.append(adpcm(cwav[start:data[1]], coefficients, count))
        elif encoding == 1:
            decoded.append(list(struct.unpack_from(f"<{min(count, (data[1] - start) // 2)}h", cwav, start)))
        else:
            decoded.append([struct.unpack_from("<b", cwav, start + i)[0] * 256 for i in range(min(count, data[1] - start))])
    frames = min(len(samples) for samples in decoded)
    pcm = struct.pack(f"<{frames * channels}h", *(samples[i] for i in range(frames) for samples in decoded))
    with open(path, "wb") as out:
        out.write(b"RIFF" + struct.pack("<I", 36 + len(pcm)) + b"WAVEfmt " + struct.pack("<IHHIIHH", 16, 1, channels, rate, rate * channels * 2, channels * 2, 16)
                  + b"data" + struct.pack("<I", len(pcm)) + pcm)


def banner(cbmd, folder):
    with open(os.path.join(folder, "banner.bin"), "wb") as out:
        out.write(cbmd)
    if cbmd[:4] != b"CBMD":
        return
    for name, offset in [("banner.cgfx", struct.unpack_from("<I", cbmd, 0x8)[0])] + [
            (f"banner.{region}.cgfx", struct.unpack_from("<I", cbmd, 0xC + index * 4)[0]) for index, region in enumerate(REGIONS)]:
        model = lz11(cbmd[offset:]) if offset else None
        if model:
            with open(os.path.join(folder, name), "wb") as out:
                out.write(model)
    at = struct.unpack_from("<I", cbmd, 0x84)[0]
    if at and cbmd[at:at + 4] == b"CWAV":
        cwav = cbmd[at:at + struct.unpack_from("<I", cbmd, at + 0xC)[0]]
        with open(os.path.join(folder, "banner.bcwav"), "wb") as out:
            out.write(cwav)
        wav(cwav, os.path.join(folder, "banner.wav"))


if __name__ == "__main__":
    files = exefs(sys.argv[1])
    os.makedirs(sys.argv[2], exist_ok=True)
    if "icon" in files:
        icon(files["icon"], sys.argv[2])
    if "banner" in files:
        banner(files["banner"], sys.argv[2])
