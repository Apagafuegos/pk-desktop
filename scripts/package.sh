#!/usr/bin/env bash
# Builds the app for the system that this runs on, and puts what people install into `dist`:
# a .deb on Linux, a .dmg on macOS, an installer on Windows (in Git Bash, with Inno Setup).
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
machine=$(uname -m)
# Both next to each other, because the app looks there for the relay that browsers start.
programs=(oriel-desktop oriel-nm-host)
rm -rf dist target/package
mkdir -p dist target/package
case "$(uname -s)" in
  # The Perl of Git Bash has too little to build OpenSSL.
  MINGW* | MSYS*) export OPENSSL_SRC_PERL="${OPENSSL_SRC_PERL:-C:/Strawberry/perl/bin/perl.exe}" ;;
esac
cargo build --release --locked -p oriel-app -p oriel-nm-host

linux() {
  local root=target/package/root arch
  arch=$(dpkg --print-architecture)
  install -Dm755 -t "$root/usr/lib/oriel-desktop" "${programs[@]/#/target/release/}"
  install -d "$root/usr/bin"
  ln -s ../lib/oriel-desktop/oriel-desktop "$root/usr/bin/oriel-desktop"
  install -Dm644 packaging/linux/com.oriel.desktop.desktop -t "$root/usr/share/applications"
  install -Dm644 packaging/linux/com.oriel.desktop.policy -t "$root/usr/share/polkit-1/actions"
  install -Dm644 packaging/icon.svg "$root/usr/share/icons/hicolor/scalable/apps/com.oriel.desktop.svg"
  install -Dm644 LICENSE "$root/usr/share/doc/oriel-desktop/copyright"

  # What the programs are linked with. It wants to be in a source package.
  mkdir -p target/package/debian "$root/DEBIAN"
  echo 'Source: oriel-desktop' > target/package/debian/control
  local depends
  depends=$(cd target/package && dpkg-shlibdeps -O "${programs[@]/#/root/usr/lib/oriel-desktop/}" | sed -n 's/^shlibs:Depends=//p')
  cat > "$root/DEBIAN/control" <<CONTROL
Package: oriel-desktop
Version: $version
Architecture: $arch
Maintainer: Apagafuegos <noreply@github.com>
Homepage: https://github.com/Apagafuegos/oriel-desktop
Section: utils
Priority: optional
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $depends, libvulkan1
Recommends: mesa-vulkan-drivers | vulkan-icd, xdg-desktop-portal, gnome-keyring | kwalletmanager, fprintd, polkitd
Description: Password manager for your own server
 Keeps logins, passkeys, cards and notes, encrypted on this computer before
 they go to your Oriel server. Unlocks and fills in your browser, and finds
 every login with one keyboard shortcut.
CONTROL
  dpkg-deb --root-owner-group --build "$root" "dist/oriel-desktop_${version}_$arch.deb"
}

macos() {
  local app=target/package/disk/Oriel.app size
  mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" target/package/oriel.iconset
  cp "${programs[@]/#/target/release/}" "$app/Contents/MacOS"
  sed "s/VERSION/$version/" packaging/macos/Info.plist > "$app/Contents/Info.plist"
  for size in 16 32 128 256 512; do
    sips -z $size $size packaging/macos/icon.png --out "target/package/oriel.iconset/icon_${size}x$size.png" > /dev/null
    sips -z $((size * 2)) $((size * 2)) packaging/macos/icon.png --out "target/package/oriel.iconset/icon_${size}x$size@2x.png" > /dev/null
  done
  iconutil -c icns target/package/oriel.iconset -o "$app/Contents/Resources/oriel.icns"
  # Nobody vouches for this signature, but without one, Macs with Apple's processors start nothing.
  codesign --force --sign - "$app/Contents/MacOS/oriel-nm-host"
  codesign --force --sign - "$app"
  ln -s /Applications target/package/disk/Applications
  hdiutil create -quiet -volname Oriel -srcfolder target/package/disk -format UDZO \
    "dist/oriel-desktop-$version-macos-$machine.dmg"
}

windows() {
  PATH="$PATH:/c/Program Files (x86)/Inno Setup 6"
  MSYS2_ARG_CONV_EXCL='*' iscc.exe /Qp "/DVersion=$version" 'packaging\windows\oriel.iss'
}

case "$(uname -s)" in
  Linux) linux ;;
  Darwin) macos ;;
  *) windows ;;
esac
ls -l dist
