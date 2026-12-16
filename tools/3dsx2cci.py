#!/usr/bin/env python3
"""Turn a homebrew .3dsx into a .3ds (NCSD/CCI) the build takes like a game.

usage: 3dsx2cci.py in.3dsx out.3ds [title id]
The segments are laid out and relocated as the Homebrew Launcher loads them,
the icon and RomFS inside the .3dsx come along. Without a title id one is
made from the file, in the homebrew range.
"""
import struct
import sys
import zlib

MU = 0x200
PAGE = 0x1000
BASE = 0x00100000


def pages(size):
    return (size + PAGE - 1) // PAGE


def pad(data, align):
    return data + bytes(-len(data) % align)


def load(raw):
    if raw[:4] != b"3DSX":
        sys.exit("not a .3dsx")
    header_size, reloc_size, _, _, code, rodata, data, bss = struct.unpack_from("<HHIIIIII", raw, 4)
    smdh = romfs = None
    if header_size > 0x20:
        smdh_at, smdh_size, romfs_at = struct.unpack_from("<III", raw, 0x20)
        smdh = raw[smdh_at:smdh_at + smdh_size] if smdh_size else None
        romfs = raw[romfs_at:] if romfs_at else None
    tables = reloc_size // 4
    counts = [struct.unpack_from("<%dI" % tables, raw, header_size + i * reloc_size) for i in range(3)]
    at = header_size + 3 * reloc_size
    sizes = [code, rodata, data - bss]
    image = bytearray()
    for size in sizes:
        image += pad(raw[at:at + size], PAGE)
        at += size
    starts = [0, pages(code) * PAGE, (pages(code) + pages(rodata)) * PAGE]
    ends = [starts[1], starts[2], len(image)]
    # each table is runs of (words to skip, words to patch); the words hold
    # offsets into the image, absolute ones become addresses, relative ones
    # the distance from where they sit
    for segment in range(3):
        for table in range(tables):
            pos = starts[segment]
            for _ in range(counts[segment][table]):
                skip, patch = struct.unpack_from("<HH", raw, at)
                at += 4
                if table >= 2:
                    continue
                pos += skip * 4
                while patch and pos < ends[segment]:
                    word = struct.unpack_from("<I", image, pos)[0]
                    target = BASE + (word & 0x0FFFFFFF)
                    if table == 0:
                        value = target
                    else:
                        value = (target - (BASE + pos)) & 0xFFFFFFFF
                        if word >> 28 == 1:
                            value &= 0x7FFFFFFF
                    struct.pack_into("<I", image, pos, value)
                    pos += 4
                    patch -= 1
    return bytes(image), sizes, bss, smdh, romfs


def exheader(title_id, name, sizes, bss):
    sci = bytearray(0x200)
    sci[0:8] = name[:8].encode("ascii", "replace").ljust(8, b"\0")
    address = BASE
    for i, size in enumerate(sizes):
        struct.pack_into("<III", sci, 0x10 + i * 0x10, address, pages(size), size)
        address += pages(size) * PAGE
    struct.pack_into("<I", sci, 0x1C, 0x40000)
    struct.pack_into("<I", sci, 0x3C, bss)
    struct.pack_into("<Q", sci, 0x1C8, title_id)
    aci = bytearray(0x200)
    # program id, core version 2, one core, priority 0x30
    struct.pack_into("<QIBBBB", aci, 0, title_id, 2, 0, 0, 0x04, 0x30)
    # every SVC allowed, 0 to 0x7F, 24 a descriptor
    caps = [0xF0FFFFFF | i << 24 for i in range(5)] + [0xF50000FF, 0xFE000200]
    caps += [0xFFFFFFFF] * (28 - len(caps))
    struct.pack_into("<28I", aci, 0x170, *caps)
    return bytes(sci + aci) + bytes(0x400)


def exefs(files):
    header = bytearray(0x200)
    body = bytearray()
    for i, (name, data) in enumerate(files):
        struct.pack_into("<8sII", header, i * 16, name, len(body), len(data))
        body += pad(data, MU)
    return bytes(header + body)


def ivfc(level3):
    # one master hash and level 3 on a block of its own, which is all the
    # loader reads of it
    header = bytearray(0x60)
    struct.pack_into("<4sII", header, 0, b"IVFC", 0x10000, 0x20)
    for i, size in enumerate([0x20, 0x20, len(level3)]):
        struct.pack_into("<QQI", header, 0x0C + i * 0x18, 0, size, 12)
    struct.pack_into("<I", header, 0x54, 0x5C)
    return pad(bytes(header), PAGE) + level3


def main():
    raw = open(sys.argv[1], "rb").read()
    code, sizes, bss, smdh, romfs = load(raw)
    if len(sys.argv) > 3:
        title_id = int(sys.argv[3], 16)
    else:
        title_id = 0x0004000000000000 | (0xF0000 | zlib.crc32(raw[:0x10000]) & 0xFFFF) << 8
    name = "Homebrew"
    if smdh and smdh[:4] == b"SMDH":
        # the English short title, else the Japanese one
        for at in (0x208, 0x08):
            found = smdh[at:at + 0x80].decode("utf-16-le", "replace").split("\0")[0]
            if found:
                name = found
                break
    exe = exefs([(b".code", code)] + ([(b"icon", smdh)] if smdh else []))
    ex = exheader(title_id, name.replace(" ", "")[:8], sizes, bss)
    romfs_part = ivfc(romfs) if romfs else b""
    exefs_at = MU + len(ex)
    romfs_at = exefs_at + len(exe)
    ncch = bytearray(MU)
    struct.pack_into("<4sIQ2sH", ncch, 0x100, b"NCCH", 0, title_id, b"00", 2)
    struct.pack_into("<Q", ncch, 0x118, title_id)
    ncch[0x150:0x160] = b"CTR-P-HBRW".ljust(16, b"\0")
    struct.pack_into("<I", ncch, 0x180, 0x400)
    # no crypto, an application with code and data
    ncch[0x188:0x190] = bytes([0, 0, 0, 0, 1, 0x03, 0, 0x04 | (0 if romfs else 0x02)])
    struct.pack_into("<III", ncch, 0x1A0, exefs_at // MU, len(exe) // MU, 1)
    if romfs:
        struct.pack_into("<III", ncch, 0x1B0, romfs_at // MU, pages(len(romfs_part)) * PAGE // MU, 1)
    body = bytearray(pad(bytes(ncch) + ex + exe + romfs_part, PAGE))
    struct.pack_into("<I", body, 0x104, len(body) // MU)
    first = 0x4000
    ncsd = bytearray(first)
    struct.pack_into("<4sIQ", ncsd, 0x100, b"NCSD", (first + len(body)) // MU, title_id)
    struct.pack_into("<II", ncsd, 0x120, first // MU, len(body) // MU)
    with open(sys.argv[2], "wb") as out:
        out.write(ncsd)
        out.write(body)
    print("%016X %s" % (title_id, name))


main()
