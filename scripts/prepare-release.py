"""Validate the release tag and build the exact v0.6.4-format asset list, offline."""
from pathlib import Path
import re
import sys
import tomllib


def check_package(path: Path) -> None:
    # The build jobs inspect the actual payloads. Check again after merging
    # the four uploaded artifacts so a renamed/wrong package can't be shipped.
    if path.is_symlink() or not path.is_file() or path.stat().st_size < 512:
        raise SystemExit(f"Invalid or missing release file: {path.name}")
    signature = {
        ".exe": b"MZ",
        ".msi": bytes.fromhex("d0cf11e0a1b11ae1"),
        ".deb": b"!<arch>\ndebian-binary",
        ".rpm": bytes.fromhex("edabeedb"),
        ".AppImage": b"AI\x02",
        ".gz": b"\x1f\x8b\x08",
        ".dmg": b"koly",
    }[path.suffix]
    with path.open("rb") as package:
        if path.suffix == ".dmg":
            package.seek(-512, 2)  # UDIF trailer.
        elif path.suffix == ".AppImage":
            package.seek(8)  # Type 2 tag in the ELF header.
        if package.read(len(signature)) != signature:
            raise SystemExit(f"Wrong package format: {path.name}")


def prepare(tag: str) -> None:
    version = tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    if not re.fullmatch(r"\d+\.\d+\.\d+", version) or tag != f"v{version}":
        raise SystemExit(f"Expected tag v{version}")
    changelog = Path("CHANGELOG.md").read_text(encoding="utf-8")
    heading = rf"^## \[{re.escape(version)}\][^\n]*\n(.*?)(?=^## |\Z)"
    section = re.search(heading, changelog, re.MULTILINE | re.DOTALL)
    if not section or not section[1].strip():
        raise SystemExit(f"No release notes for {version}")

    files = [
        f"Runepad_{version}_x64-setup.exe",
        f"Runepad_{version}_x64_en-US.msi",
        f"Runepad_{version}_amd64.deb",
        f"Runepad-{version}-1.x86_64.rpm",
        f"Runepad_{version}_amd64.AppImage",
        f"Runepad_{version}_aarch64.dmg",
        f"Runepad_{version}_x64.dmg",
        "Runepad_aarch64.app.tar.gz",
        "Runepad_x64.app.tar.gz",
    ]
    for name in files:
        check_package(Path("dist") / name)
    Path("release-notes.md").write_text(f"## 更新内容\n\n{section[1].strip()}\n", encoding="utf-8")
    Path("release-files.txt").write_text("".join(f"dist/{name}\n" for name in files), encoding="utf-8")


if __name__ == "__main__":
    prepare(sys.argv[1])
