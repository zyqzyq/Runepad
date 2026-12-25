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
stage=$(mktemp -d "$(cd "$target" && pwd)/bundle.XXXXXXXX")
case "$(uname -s)" in
Darwin)
    machine=$(uname -m)
    case "$machine" in
        arm64) arch=arm64 ;;
        x86_64) arch=x64 ;;
        *) echo "Unsupported macOS architecture" >&2; exit 1 ;;
    esac
    # lipo consumes all arguments after -verify_arch as architecture names.
    lipo "$binary" -verify_arch "$machine"
    app="$stage/dmg/Runepad.app"
    contents="$app/Contents"
    mkdir -p "$contents/MacOS" "$contents/Resources"
    install -m 755 "$binary" "$contents/MacOS/runepad"
    cp packaging/icons/icon.icns LICENSE "$contents/Resources/"
    sed "s/__VERSION__/$version/g" packaging/macos/Info.plist > "$contents/Info.plist"
    plutil -lint "$contents/Info.plist"
    test "$(plutil -extract CFBundleIdentifier raw "$contents/Info.plist")" = com.zyqzyq.runepad
    test "$(plutil -extract CFBundleShortVersionString raw "$contents/Info.plist")" = "$version"
    test "$(plutil -extract CFBundleVersion raw "$contents/Info.plist")" = "$version"
    test "$(plutil -extract CFBundleExecutable raw "$contents/Info.plist")" = runepad
    # Local test signature only. Distribution requires Developer ID and notarization.
    codesign --force --sign - "$app"
    codesign --verify --strict "$app"
    zip="$out/Runepad-$version-macos-$arch.zip"
    ditto -c -k --keepParent "$app" "$zip"
    archive="$out/Runepad-$version-macos-$arch.app.tar.gz"
    tar -czf "$archive" -C "$stage/dmg" Runepad.app
    mkdir "$stage/check-tar" "$stage/check-zip"
    tar -xzf "$archive" -C "$stage/check-tar"
    ditto -x -k "$zip" "$stage/check-zip"
    for copy in "$stage/check-tar/Runepad.app" "$stage/check-zip/Runepad.app"; do
        test -x "$copy/Contents/MacOS/runepad"
        cmp "$copy/Contents/MacOS/runepad" "$contents/MacOS/runepad"
        codesign --verify --strict "$copy"
    done
    ln -s /Applications "$stage/dmg/Applications"
    dmg="Runepad-$version-macos-$arch.dmg"
    hdiutil create -volname Runepad -srcfolder "$stage/dmg" -format UDZO "$stage/$dmg"
    hdiutil verify "$stage/$dmg"
    cp "$stage/$dmg" "$out/"
    ;;
Linux)
    arch=$(dpkg --print-architecture)
    case "$arch" in
        amd64) bundle_arch=x64 ;;
        arm64) bundle_arch=arm64 ;;
        *) echo "Unsupported Linux architecture" >&2; exit 1 ;;
    esac
    root="$stage/runepad"
    id=com.zyqzyq.runepad
    desktop-file-validate "packaging/linux/$id.desktop"
    install -Dm755 "$binary" "$root/usr/bin/runepad"
    # Existing mimeapps.list entries refer to the v0.6.4 desktop file by name.
    install -Dm644 "packaging/linux/$id.desktop" "$root/usr/share/applications/Runepad.desktop"
    install -Dm644 packaging/icons/icon.png "$root/usr/share/pixmaps/$id.png"
    install -Dm644 LICENSE "$root/usr/share/doc/runepad/copyright"
    mkdir -p "$root/DEBIAN" "$stage/debian"
    echo 'Source: runepad' > "$stage/debian/control"
    deps=$(cd "$stage" && dpkg-shlibdeps -O runepad/usr/bin/runepad | sed -n 's/^shlibs:Depends=//p')
    test -n "$deps"
    cat > "$root/DEBIAN/control" <<EOF
Package: runepad
Version: $version
Section: editors
Priority: optional
Architecture: $arch
Maintainer: Runepad <zyqzyq@users.noreply.github.com>
Depends: $deps, libvulkan1, libxkbcommon0, zenity
Recommends: xdg-desktop-portal
Description: Lightweight desktop text editor
EOF
    package="$out/Runepad-$version-linux-$bundle_arch.deb"
    dpkg-deb --build --root-owner-group "$root" "$package"
    dpkg-deb --info "$package"
    test "$(dpkg-deb -f "$package" Package)" = runepad
    test "$(dpkg-deb -f "$package" Version)" = "$version"
    dpkg-deb -f "$package" Depends | grep -Eq '(^|, *)zenity(,|$)'
    dpkg-deb --extract "$package" "$stage/check-deb"
    cmp "$binary" "$stage/check-deb/usr/bin/runepad"
    if [[ "$arch" == amd64 ]]; then
        mkdir -p "$stage/rpm"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}
        rpmbuild -bb --define "_topdir $stage/rpm" --define "payload $root/usr" \
            --define "runepad_version $version" packaging/linux/runepad.spec
        rpm="$stage/rpm/RPMS/x86_64/runepad-$version-1.x86_64.rpm"
        test "$(rpm -qp --qf '%{NAME}-%{VERSION}-%{RELEASE}.%{ARCH}' "$rpm")" = "runepad-$version-1.x86_64"
        rpm -qp --list "$rpm" > "$stage/rpm-files"
        rpm -qp --requires "$rpm" | grep -Fx zenity
        grep -Fx /usr/bin/runepad "$stage/rpm-files"
        grep -Fx /usr/share/applications/Runepad.desktop "$stage/rpm-files"
        cp "$rpm" "$out/Runepad-$version-linux-$bundle_arch.rpm"

        # Type 2 AppImage. Pin both the launcher and its license before use.
        appdir="$stage/Runepad.AppDir"
        mkdir "$appdir"
        cp -a "$root/usr" "$appdir/"
        ln -s usr/bin/runepad "$appdir/AppRun"
        ln -s usr/share/applications/Runepad.desktop "$appdir/Runepad.desktop"
        ln -s "usr/share/pixmaps/$id.png" "$appdir/$id.png"
        ln -s "$id.png" "$appdir/.DirIcon"
        runtime="$stage/runtime-x86_64"
        license="$appdir/usr/share/doc/runepad/AppImage-LICENSE"
        curl -fsSL --retry 3 --proto '=https' -o "$runtime" \
            https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
        curl -fsSL --retry 3 --proto '=https' -o "$license" \
            https://raw.githubusercontent.com/AppImage/type2-runtime/20251108/LICENSE
        echo "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d  $runtime" | sha256sum -c -
        echo "aa154fc9070614bbe7921f89db11efd1dba7a1f3a41685958110e2230f9c0ca1  $license" | sha256sum -c -
        mksquashfs "$appdir" "$stage/app.squashfs" -noappend -all-root -comp zstd
        image="$stage/Runepad-$version-linux-$bundle_arch.AppImage"
        cat "$runtime" "$stage/app.squashfs" > "$image"
        chmod 755 "$image"
        (cd "$stage" && "$image" --appimage-extract)
        cmp "$binary" "$stage/squashfs-root/AppRun"
        cp "$image" "$out/"
    fi
    ;;
*) echo "Unsupported platform" >&2; exit 1 ;;
esac
