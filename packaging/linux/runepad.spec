Name: runepad
Version: %{runepad_version}
Release: 1
Summary: Lightweight desktop text editor
License: MIT
Requires: vulkan-loader, libxkbcommon, zenity
Recommends: xdg-desktop-portal

%description
Lightweight native desktop text editor with multiple tabs and draft recovery.

%install
mkdir -p "%{buildroot}"
cp -a "%{payload}" "%{buildroot}/"

%files
/usr/bin/runepad
/usr/share/applications/Runepad.desktop
/usr/share/pixmaps/com.zyqzyq.runepad.png
%license /usr/share/doc/runepad/copyright
