"""Check candidate metadata or prepare the nine GitHub Release assets offline."""
import argparse
from pathlib import Path
import re
import tomllib
import xml.etree.ElementTree as ET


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


def check_metadata(tag: str | None) -> tuple[str, str]:
    windows = Path("packaging/windows")
    manifests = [Path("Cargo.toml"), windows / "shell-ext/Cargo.toml"]
    app, extension = [tomllib.loads(path.read_text(encoding="utf-8"))["package"] for path in manifests]
    version = app["version"]
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise SystemExit("Expected a numeric X.Y.Z package version")
    if extension["version"] != version:
        raise SystemExit("Explorer extension version differs from Runepad")
    for manifest, package in zip(manifests, (app, extension)):
        lock = manifest.with_name("Cargo.lock")
        entries = tomllib.loads(lock.read_text(encoding="utf-8"))["package"]
        versions = [p["version"] for p in entries if p["name"] == package["name"] and "source" not in p]
        if versions != [version]:
            raise SystemExit(f"{lock} does not match {package['name']} {version}")
    identity = ET.parse(windows / "Package.appxmanifest").find("{*}Identity")
    if identity is None or identity.get("Version") != f"{version}.0":
        raise SystemExit("MSIX template version differs from Runepad")
    if tag is not None and tag != f"v{version}":
        raise SystemExit(f"Expected tag v{version}")
    changelog = Path("CHANGELOG.md").read_text(encoding="utf-8")
    heading = rf"^## \[{re.escape(version)}\][^\n]*\n(.*?)(?=^## |\Z)"
    section = re.search(heading, changelog, re.MULTILINE | re.DOTALL)
    if not section or not section[1].strip():
        raise SystemExit(f"No release notes for {version}")
    pending = re.search(r"^## \[未发布\]\s*\n(.*?)(?=^## |\Z)", changelog, re.MULTILINE | re.DOTALL)
    if pending and re.search(r"^[-*] ", pending[1], re.MULTILINE):
        print(f"Warning: checking v{version} only. Unreleased changes are not in these release notes.")
    return version, section[1].strip()


def prepare(tag: str) -> None:
    version, notes = check_metadata(tag)
    files = [
        f"Runepad-{version}-windows-x64-setup.exe",
        f"Runepad-{version}-windows-x64.msi",
        f"Runepad-{version}-linux-x64.deb",
        f"Runepad-{version}-linux-x64.rpm",
        f"Runepad-{version}-linux-x64.AppImage",
        f"Runepad-{version}-macos-arm64.dmg",
        f"Runepad-{version}-macos-x64.dmg",
        f"Runepad-{version}-macos-arm64.app.tar.gz",
        f"Runepad-{version}-macos-x64.app.tar.gz",
    ]
    for name in files:
        check_package(Path("dist") / name)
    Path("release-notes.md").write_text(f"## 更新内容\n\n{notes}\n", encoding="utf-8")
    Path("release-files.txt").write_text("".join(f"dist/{name}\n" for name in files), encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-metadata", action="store_true", help="Skip assets and allow an untagged RC")
    parser.add_argument("tag", nargs="?")
    args = parser.parse_args()
    if args.check_metadata:
        check_metadata(args.tag)
    elif args.tag is None:
        parser.error("a tag is required to prepare release assets")
    else:
        prepare(args.tag)
