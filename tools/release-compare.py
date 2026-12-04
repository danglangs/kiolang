#!/usr/bin/env python3
"""Compare two builds of a binary (REL5): `tools/release-compare.py A B` prints `identical` or
each section (ELF64, or 64-bit Mach-O) whose bytes differ, with both sizes. Exit 0 when
identical, 1 when not."""
import hashlib
import struct
import sys


def elf_sections(b):
    shoff, = struct.unpack_from("<Q", b, 0x28)
    shentsize, shnum, shstrndx = struct.unpack_from("<HHH", b, 0x3A)
    heads = [struct.unpack_from("<IIQQQQ", b, shoff + i * shentsize) for i in range(shnum)]
    strtab = heads[shstrndx][4]
    for name, kind, _, _, off, size in heads:
        end = b.index(b"\0", strtab + name)
        data = b"" if kind == 8 else b[off:off + size]  # SHT_NOBITS holds no bytes
        yield b[strtab + name:end].decode(), data


def macho_sections(b):
    ncmds, = struct.unpack_from("<I", b, 16)
    at = 32
    for _ in range(ncmds):
        cmd, size = struct.unpack_from("<II", b, at)
        if cmd == 0x19:  # LC_SEGMENT_64
            nsects, = struct.unpack_from("<I", b, at + 64)
            for i in range(nsects):
                s = at + 72 + i * 80
                sect, seg = b[s:s + 16].rstrip(b"\0"), b[s + 16:s + 32].rstrip(b"\0")
                _, length, off = struct.unpack_from("<QQI", b, s + 32)
                data = b"" if off == 0 else b[off:off + length]  # zero-fill sections
                yield f"{seg.decode()},{sect.decode()}", data
        elif cmd == 0x1D:  # LC_CODE_SIGNATURE
            off, length = struct.unpack_from("<II", b, at + 8)
            yield "code signature", b[off:off + length]
        at += size


def sections(b):
    if b[:4] == b"\x7fELF":
        return dict(elf_sections(b))
    if b[:4] == b"\xcf\xfa\xed\xfe":
        return dict(macho_sections(b))
    sys.exit("neither ELF64 nor a 64-bit Mach-O")


a, b = (open(p, "rb").read() for p in sys.argv[1:3])
if a == b:
    print(f"identical: sha256 {hashlib.sha256(a).hexdigest()}")
    sys.exit(0)
sa, sb = sections(a), sections(b)
print(f"differ: {len(a)} and {len(b)} bytes")
names = [n for n in sorted(set(sa) | set(sb)) if sa.get(n) != sb.get(n)]
for name in names:
    size = lambda d: "absent" if d is None else f"{len(d)} bytes"
    print(f"  {name}: {size(sa.get(name))}, {size(sb.get(name))}")
if not names:
    print("  outside every section (headers, load commands, symbol tables)")
sys.exit(1)
