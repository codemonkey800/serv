"""Writes the launch kit's generated data: the sales CSV and the photo's EXIF. Seeded, so reruns match.

    make-data.py csv OUT.csv     2,500 orders, 815 of them for the Lumen Lamp
    make-data.py exif PHOTO.jpg  adds camera, lens and location tags to the JPEG, in place
"""

import random
import struct
import sys

# The first Lumen Lamp orders, fixed so the filtered table opens on the same rows every time.
FIRST = {
    10004: "02-11,North,1,199", 10008: "10-03,East,2,199", 10009: "10-23,East,3,349",
    10022: "07-04,South,9,129", 10024: "01-18,East,9,349", 10028: "08-19,North,7,49",
    10030: "03-03,Central,4,49", 10031: "11-22,East,9,89", 10033: "03-11,Central,8,349",
    10034: "11-03,Central,10,49", 10037: "04-11,West,3,199", 10042: "10-30,Central,3,49",
    10043: "08-23,Central,10,89", 10044: "10-08,West,12,29", 10047: "03-08,Central,11,29",
}


def sales(out):
    rnd = random.Random(2026)
    ids = range(10001, 12501)
    lumen = set(FIRST) | set(rnd.sample([i for i in ids if i > max(FIRST)], 815 - len(FIRST)))
    with open(out, "w", newline="") as f:
        f.write("order_id,date,region,product,units,unit_price,total\n")
        for i in ids:
            date = f"{rnd.randint(1, 11):02d}-{rnd.randint(1, 28):02d}"
            region = rnd.choice(["North", "South", "East", "West", "Central"])
            units = rnd.randint(1, 12)
            price = rnd.choice([29, 49, 89, 129, 199, 349])
            product = "Lumen Lamp" if i in lumen else rnd.choice(["Arc Desk", "Orbit Chair"])
            if i in FIRST:
                date, region, u, p = FIRST[i].split(",")
                units, price = int(u), int(p)
            f.write(f"ORD-{i},2026-{date},{region},{product},{units},{price},{units * price}\n")


def exif(path):
    """A little-endian TIFF with IFD0, an Exif IFD and a GPS IFD, wrapped in an APP1 segment."""
    ascii_ = lambda s: (2, len(s) + 1, s.encode() + b"\0")
    short = lambda v: (3, 1, struct.pack("<H", v))
    long_ = lambda v: (4, 1, struct.pack("<I", v))
    rationals = lambda *v: (5, len(v), b"".join(struct.pack("<II", *r) for r in v))

    def ifd(tags, offset):
        entries, data = b"", b""
        data_at = offset + 2 + 12 * len(tags) + 4
        for tag, (kind, count, value) in sorted(tags.items()):
            if len(value) > 4:
                field = struct.pack("<I", data_at + len(data))
                data += value + b"\0" * (len(value) % 2)
            else:
                field = value.ljust(4, b"\0")
            entries += struct.pack("<HHI", tag, kind, count) + field
        return struct.pack("<H", len(tags)) + entries + b"\0\0\0\0" + data

    sub = {
        0x829A: rationals((1, 250)),  # exposure
        0x829D: rationals((28, 10)),  # aperture
        0x8827: short(200),           # ISO
        0x9003: ascii_("2026:10:14 17:42:10"),
        0x920A: rationals((23, 1)),   # focal length
        0xA434: ascii_("XF23mmF1.4 R LM WR"),
    }
    gps = {
        0x0001: ascii_("N"), 0x0002: rationals((37, 1), (46, 1), (2964, 100)),
        0x0003: ascii_("W"), 0x0004: rationals((122, 1), (25, 1), (984, 100)),
    }
    main = {0x010F: ascii_("FUJIFILM"), 0x0110: ascii_("X-T5"), 0x8769: long_(0), 0x8825: long_(0)}
    sub_at = 8 + len(ifd(main, 8))
    gps_at = sub_at + len(ifd(sub, sub_at))
    main[0x8769], main[0x8825] = long_(sub_at), long_(gps_at)
    tiff = b"II*\0" + struct.pack("<I", 8) + ifd(main, 8) + ifd(sub, sub_at) + ifd(gps, gps_at)
    body = b"Exif\0\0" + tiff
    with open(path, "rb") as f:
        jpeg = f.read()
    assert jpeg[:2] == b"\xff\xd8", "not a JPEG"
    if b"Exif\0\0" in jpeg[:64]:
        return
    with open(path, "wb") as f:
        f.write(jpeg[:2] + b"\xff\xe1" + struct.pack(">H", len(body) + 2) + body + jpeg[2:])


{"csv": sales, "exif": exif}[sys.argv[1]](sys.argv[2])
