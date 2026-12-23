#!/usr/bin/env bash
# Builds the Linux release files from compiled binaries:
#   downweave-linux-<arch>.tar.gz   (used by install.sh, or unpack anywhere)
#   downweave-linux-<arch>.deb      (Debian, Ubuntu, Mint, Pop!_OS, ...)
#   downweave-linux-<arch>.rpm      (Fedora, openSUSE, RHEL, ...)
#
#   packaging/linux/package.sh <version> <x64|arm64> <dir with downweave and downweave-gui> <output dir>
#
# Needs dpkg-deb, rpmbuild (apt install rpm) and objdump.
set -euo pipefail

version=$1
arch=$2
bin=$(realpath "$3")
out=$(realpath -m "$4")
root=$(realpath "$(dirname "$0")/../..")

case $arch in
  x64) deb_arch=amd64; rpm_arch=x86_64 ;;
  arm64) deb_arch=arm64; rpm_arch=aarch64 ;;
  *) echo "unknown architecture: $arch" >&2; exit 1 ;;
esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$out"

# The newest glibc symbol the binaries need decides the minimum distribution.
glibc=$(objdump -T "$bin/downweave" "$bin/downweave-gui" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -1)
echo "Needs glibc $glibc or newer"

# Shared file tree under a prefix: bin/, share/applications, share/icons, ...
stage() {
  local prefix=$1
  install -Dm755 "$bin/downweave" "$prefix/bin/downweave"
  install -Dm755 "$bin/downweave-gui" "$prefix/bin/downweave-gui"
  install -Dm644 "$root/packaging/linux/dev.downweave.Downweave.desktop" "$prefix/share/applications/dev.downweave.Downweave.desktop"
  sed -e "s/@VERSION@/$version/" -e "s/@DATE@/$(date -u +%F)/" "$root/packaging/linux/dev.downweave.Downweave.metainfo.xml" \
    > "$work/metainfo.xml"
  install -Dm644 "$work/metainfo.xml" "$prefix/share/metainfo/dev.downweave.Downweave.metainfo.xml"
  install -Dm644 "$root/assets/icon.png" "$prefix/share/icons/hicolor/512x512/apps/dev.downweave.Downweave.png"
  for size in 128 48 32 16; do
    install -Dm644 "$root/extension/icons/icon$size.png" "$prefix/share/icons/hicolor/${size}x$size/apps/dev.downweave.Downweave.png"
  done
}

copyright() {
  printf 'Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/\nUpstream-Name: downweave\nSource: https://github.com/anand34577/downweave\n\nFiles: *\nCopyright: Downweave contributors\nLicense: MIT or Apache-2.0\n\n'
  cat "$root/LICENSE-MIT"
  printf '\n\n'
  cat "$root/LICENSE-APACHE"
}

# ---- tar.gz ---------------------------------------------------------------
name="downweave-$version-linux-$arch"
stage "$work/$name"
cp "$root/README.md" "$root/CHANGELOG.md" "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$work/$name/"
echo "$glibc" > "$work/$name/GLIBC_MIN"
tar -C "$work" -czf "$out/downweave-linux-$arch.tar.gz" "$name"

# ---- deb ------------------------------------------------------------------
deb="$work/deb"
stage "$deb/usr"
install -d "$deb/usr/share/doc/downweave"
copyright > "$deb/usr/share/doc/downweave/copyright"
gzip -9n -c "$root/CHANGELOG.md" > "$deb/usr/share/doc/downweave/changelog.gz"
install -d "$deb/DEBIAN"
cat > "$deb/DEBIAN/control" <<EOF
Package: downweave
Version: $version
Section: net
Priority: optional
Architecture: $deb_arch
Maintainer: Downweave contributors <76194471+anand34577@users.noreply.github.com>
Installed-Size: $(du -sk "$deb/usr" | cut -f1)
Depends: libc6 (>= $glibc), libgcc-s1
Conflicts: stewardget, velox
Replaces: stewardget, velox
Recommends: libgl1, libegl1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libx11-6, libxcursor1, libxrandr2, libxi6, xdg-utils, xdg-desktop-portal
Homepage: https://github.com/anand34577/downweave
Description: Fast, modern download manager
 Downweave splits each download across several connections, resumes after
 crashes and restarts, and never throws partial data away. It has a desktop
 app (downweave-gui), a terminal dashboard and command line (downweave), and a
 browser extension. No telemetry.
EOF
dpkg-deb --root-owner-group -Zxz --build "$deb" "$out/downweave-linux-$arch.deb"

# ---- rpm ------------------------------------------------------------------
rpmroot="$work/rpm"
mkdir -p "$rpmroot"/{BUILD,RPMS,SOURCES,SPECS,SRPMS,stage}
stage "$rpmroot/stage/usr"
cat > "$rpmroot/SPECS/downweave.spec" <<EOF
%global debug_package %{nil}
%global __strip /bin/true
%define _build_id_links none

Name:           downweave
Version:        $version
Release:        1
Summary:        Fast, modern download manager
License:        MIT OR Apache-2.0
URL:            https://github.com/anand34577/downweave
AutoReqProv:    no
Requires:       glibc >= $glibc
Obsoletes:      stewardget < 0.17.0, velox < 0.7.0
Recommends:     xdg-utils

%description
Downweave splits each download across several connections, resumes after
crashes and restarts, and never throws partial data away. It has a desktop
app (downweave-gui), a terminal dashboard and command line (downweave), and a
browser extension. No telemetry.

%install
cp -a $rpmroot/stage/. %{buildroot}/

%files
/usr/bin/downweave
/usr/bin/downweave-gui
/usr/share/applications/dev.downweave.Downweave.desktop
/usr/share/metainfo/dev.downweave.Downweave.metainfo.xml
/usr/share/icons/hicolor/*/apps/dev.downweave.Downweave.png
EOF
rpmbuild --quiet --define "_topdir $rpmroot" --target "$rpm_arch" -bb "$rpmroot/SPECS/downweave.spec"
cp "$rpmroot"/RPMS/"$rpm_arch"/downweave-*.rpm "$out/downweave-linux-$arch.rpm"

ls -l "$out"
