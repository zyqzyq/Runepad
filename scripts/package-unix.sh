#!/usr/bin/env bash
# Invoke from the repository root after cargo build --release --locked.
set -euo pipefail
target="${CARGO_TARGET_DIR:-target}"
binary="$target/release/runepad"
test -x "$binary"
version=$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.packages[] | select(.name == "runepad") | .version')
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
out="$PWD/dist"
mkdir -p "$out"
stage=$(mktemp -d "$target/bundle.XXXXXXXX")
case "$(uname -s)" in
Darwin)
    app="$stage/Runepad.app"
    contents="$app/Contents"
    mkdir -p "$contents/MacOS" "$contents/Resources"
    install -m 755 "$binary" "$contents/MacOS/runepad"
    cp packaging/icons/icon.icns LICENSE "$contents/Resources/"
    sed "s/__VERSION__/$version/g" packaging/macos/Info.plist > "$contents/Info.plist"
    plutil -lint "$contents/Info.plist"
    # Local test signature only. Distribution requires Developer ID and notarization.
    codesign --force --sign - "$app"
    codesign --verify --strict "$app"
    ditto -c -k --keepParent "$app" "$out/Runepad-$version-macOS-$(uname -m).zip"
    ;;
Linux)
    arch=$(dpkg --print-architecture)
    root="$stage/runepad"
    id=com.zyqzyq.runepad
    desktop-file-validate "packaging/linux/$id.desktop"
    install -Dm755 "$binary" "$root/usr/bin/runepad"
    install -Dm644 "packaging/linux/$id.desktop" "$root/usr/share/applications/$id.desktop"
    install -Dm644 packaging/icons/icon.png "$root/usr/share/pixmaps/$id.png"
    install -Dm644 LICENSE "$root/usr/share/doc/runepad/copyright"
    mkdir -p "$root/DEBIAN" "$stage/debian"
    echo 'Source: runepad' > "$stage/debian/control"
    deps=$(cd "$stage" && dpkg-shlibdeps -O -e runepad/usr/bin/runepad | sed -n 's/^shlibs:Depends=//p')
    test -n "$deps"
    cat > "$root/DEBIAN/control" <<EOF
Package: runepad
Version: $version
Section: editors
Priority: optional
Architecture: $arch
Maintainer: Runepad <zyqzyq@users.noreply.github.com>
Depends: $deps, libvulkan1, libxkbcommon0
Recommends: xdg-desktop-portal
Description: Lightweight desktop text editor
EOF
    package="$out/runepad_${version}_${arch}.deb"
    dpkg-deb --build --root-owner-group "$root" "$package"
    dpkg-deb --info "$package"
    ;;
*) echo "Unsupported platform" >&2; exit 1 ;;
esac
