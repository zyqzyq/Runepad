"""Read Runepad Windows x64 Release EXEs and adjacent MSVC PDBs, without running them."""

import argparse
import hashlib
import re
from collections import Counter, defaultdict
from pathlib import Path
from struct import iter_unpack, unpack_from


def pdb_streams(pdb):
    # MSF 7.00. Only support the small stream directory used by these builds.
    if not pdb.startswith(b"Microsoft C/C++ MSF 7.00\r\n"):
        raise ValueError("Expected an MSF 7.00 PDB")
    block, _, _, size, _, index = unpack_from("<6I", pdb, 32)
    if not block or size > block * (block // 4):
        raise ValueError("Unsupported PDB directory")

    def blocks(length):
        return (length + block - 1) // block

    def read(table, offset, length):
        pages = unpack_from(f"<{blocks(length)}I", table, offset)
        return b"".join(pdb[i * block : (i + 1) * block] for i in pages)[:length]

    directory = read(pdb, index * block, size)
    (count,) = unpack_from("<I", directory)
    sizes = unpack_from(f"<{count}i", directory, 4)

    def stream(i):
        if i >= count or sizes[i] < 0:
            raise ValueError("Missing PDB stream")
        prior = sum(blocks(n) for n in sizes[:i] if n > 0)
        return read(directory, 4 * (1 + count + prior), sizes[i])

    return stream


def image_sections(image, info):
    (pe,) = unpack_from("<I", image, 0x3C)
    if image[pe : pe + 6] != b"PE\0\0\x64\x86":
        raise ValueError("Expected a Windows x64 executable")
    # CodeView RSDS contains the PDB GUID and age, in that order.
    if b"RSDS" + info[12:28] + info[8:12] not in image:
        raise ValueError("PDB does not match this EXE")
    count, optional = unpack_from("<H12xH", image, pe + 6)
    sections = {}
    for i in range(count):
        name, raw = unpack_from("<8s8xI", image, pe + 24 + optional + 40 * i)
        sections[i + 1] = name.rstrip(b"\0"), raw
    return sections


def libraries(records):
    # DBI module records end in two NUL-terminated strings, then align to 4.
    offset = 0
    while offset < len(records):
        start = records.index(0, offset + 64) + 1
        end = records.index(0, start)
        yield re.split(rb"[/\\]", records[start:end])[-1]
        offset = (end + 4) & ~3


def public_functions(records):
    # Rust v0 identifiers include their byte length. Retain aliases at each
    # address so a folded function shared with another module can be excluded.
    names = defaultdict(list)
    offset = 0
    while offset < len(records):
        length, kind = unpack_from("<HH", records, offset)
        end = offset + 2 + length
        if kind == 0x110E:  # S_PUB32
            flags, addr, section = unpack_from("<IIH", records, offset + 4)
            if flags & 2:
                names[section, addr].append(records[offset + 14 : end].split(b"\0", 1)[0])
        offset = end
    return names


def measure(exe, catalog=None):
    image = exe.read_bytes()
    stream = pdb_streams(exe.with_suffix(".pdb").read_bytes())
    sections = image_sections(image, stream(1))
    dbi = stream(3)
    symbols, module_size, contrib_size = unpack_from("<H2xII", dbi, 20)
    modules = list(libraries(dbi[64 : 64 + module_size]))
    start = 64 + module_size
    contributions = dbi[start : start + contrib_size]
    if contributions[:4] != bytes.fromhex("2dba2ef1"):
        raise ValueError("Expected DBI section contributions version 60")
    names = public_functions(stream(symbols))
    tags = (b"explore", b"previewer", b"search", b"similar")
    patterns = {t: re.compile(rb"(?<!\d)" + str(len(t)).encode() + t) for t in tags}
    totals = defaultdict(Counter)
    previous_end = Counter()
    for sec, addr, size, module in iter_unpack("<H2xII4xH10x", contributions[4:]):
        section, raw = sections[sec]
        if addr < previous_end[sec]:
            raise ValueError("Overlapping or unsorted contributions")
        previous_end[sec] = addr + size
        size = max(0, min(size, raw - addr))  # skip zero-initialized virtual bytes
        lib = modules[module]
        match = re.fullmatch(rb"lib(tree_sitter_\w+|gpui_kit_assets|similar)-[0-9a-f]+\.rlib", lib)
        if match:
            totals[match[1]][section] += size
        elif section == b".text" and lib.startswith(b"runepad.runepad."):
            aliases = names.get((sec, addr))
            if aliases:
                hits = [t for t, pat in patterns.items() if all(map(pat.search, aliases))]
                if len(hits) == 1:
                    totals[b"Runepad tag " + hits[0]][section] += size
    if not totals[b"Runepad tag search"][b".text"]:
        raise ValueError("Expected Runepad release symbols with Rust v0 names")
    print(f"EXE {len(image)} bytes  SHA-256 {hashlib.sha256(image).hexdigest()}")
    # TS and TSX are separate entry points in the same static library.
    parsers = sorted(
        name.decode("ascii")
        for aliases in names.values()
        for name in aliases
        if name in {b"tree_sitter_typescript", b"tree_sitter_tsx", b"tree_sitter_bash",
                    b"tree_sitter_javascript", b"tree_sitter_sequel"}
    )
    print("Selected parser symbols:", ", ".join(parsers))
    if catalog is not None:
        # Optimized comparisons can store adjacent fragments of unrelated
        # paths. Exclude accidental concatenations that aren't actual names.
        icons = set(re.findall(rb"icons/[-a-zA-Z0-9_]+\.svg", image))
        print("Distinct Kit icon paths in EXE:", len(icons & catalog))
    print(f"{'object library / symbol tag':30} {'.text':>10} {'.rdata':>10} "
          f"{'.data':>8} {'other':>8} {'total':>10}")
    for label, counts in sorted(totals.items()):
        total = sum(counts.values())
        other = total - counts[b".text"] - counts[b".rdata"] - counts[b".data"]
        print(
            f"{label.decode():30} {counts[b'.text']:10} {counts[b'.rdata']:10} "
            f"{counts[b'.data']:8} {other:8} {total:10}"
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path, nargs="+")
    parser.add_argument("--icons", type=Path, help="gpui-kit-assets assets/icons directory")
    args = parser.parse_args()
    catalog = None
    if args.icons:
        catalog = {b"icons/" + path.name.encode() for path in args.icons.glob("*.svg")}
        if not catalog:
            parser.error("--icons must contain Kit SVG files")
    for path in args.exe:
        measure(path, catalog)
