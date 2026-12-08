#!/bin/sh
#
# Shrinks a board's build output to what rebuilding the app on it needs:
#
#   os/prune-output.sh <board>
#
# The host tools, staging and target trees and the images stay; package
# build directories keep only Buildroot's stamps (.stamp_*, file lists),
# so `make <board>-pedalboard-dirclean <board>` builds the app alone, then
# the root filesystem and the images again (with LINUX_VERSION_PROBED, see
# below). The output can no longer rebuild other packages: the files of
# os/ must not be newer than its stamps (a fresh checkout is: the kconfig
# packages, BusyBox and the kernel, would be configured again from their
# fragments). The release workflow caches it per OS_ID and dates them back
# after a restore (.github/workflows/build-release.yml).

set -eu

[ $# -eq 1 ] || {
	sed -n '5s/^# \{0,1\}//p' "$0" >&2
	exit 2
}
out=$(cd "$(dirname "$0")" && pwd)/output/$1
build=$out/build
if [ ! -f "$out/.config" ] || [ ! -d "$build" ]; then
	echo "prune-output: no build in $out" >&2
	exit 1
fi

# The kernel's version: Buildroot asks the kernel's build tree for it when
# it runs depmod on the target (LINUX_VERSION_PROBED), and that tree goes.
# Give it back on the command line of the next build:
#   make <board> LINUX_VERSION_PROBED="$(cat output/<board>/kernel.release)"
release=
for file in "$build"/linux-*/include/config/kernel.release; do
	case ${file#"$build"/} in
	linux-headers-* | linux-firmware-*) continue ;;
	esac
	[ -f "$file" ] || continue
	if [ -n "$release" ]; then
		echo "prune-output: two kernel trees: $release, $file" >&2
		exit 1
	fi
	release=$file
done
if [ -z "$release" ]; then
	echo "prune-output: no kernel.release in $build" >&2
	exit 1
fi
cp "$release" "$out/kernel.release"

# The Raspberry Pi's post-image copies the device tree overlays from the
# kernel's build directory
keep=$build/.prune-keep
rm -rf "$keep"
mkdir -p "$keep"
for dir in "$build"/*/arch/*/boot/dts/overlays; do
	[ -d "$dir" ] || continue
	rel=${dir#"$build"/}
	mkdir -p "$keep/$(dirname "$rel")"
	mv "$dir" "$keep/$rel"
done

# Sources and objects of every package; Kconfig's tools stay
for dir in "$build"/*/; do
	dir=${dir%/}
	case ${dir##*/} in
	buildroot-config) continue ;;
	esac
	find "$dir" -mindepth 1 -maxdepth 1 \( -type d -o ! -name '.*' \) -exec rm -rf {} +
done

cp -a "$keep/." "$build/"
rm -rf "$keep"

# Made again by every build
rm -f "$out"/images/rootfs.ext2 "$out"/images/rootfs.ext4 "$out"/images/sdcard.img \
	"$out"/images/disk.img "$out"/images/*.raucb
