#!/bin/sh
#
# OpenRig FX, the in-house LV2 effects, into the app's folder of bundled
# plugins (the app loads them, see src/plugins/bundled.rs):
#
#   os/openrig-fx.sh <arch> <folder> <download dir>
#
# The release pinned in openrig-fx.lock, downloaded once into the download
# dir and checked against its SHA-256; its .lv2 bundles are copied to
# <folder> with bundled.json, the list the app reads. Run by the app's
# package (package/pedalboard/pedalboard.mk): the plugins are part of the
# app, so an app update carries them (board/common/make-bundle.sh).

set -eu

[ $# -eq 3 ] || {
	sed -n '7s/^# \{0,1\}//p' "$0" >&2
	exit 2
}
arch=$1
folder=$2
downloads=$3
lock=$(cd "$(dirname "$0")" && pwd)/openrig-fx.lock

value() {
	sed -n "s/^$1=\\([0-9A-Za-z.+-]*\\)\$/\\1/p" "$lock"
}
version=$(value VERSION)
sha256=$(value "SHA256_$arch")
if [ -z "$version" ] || [ -z "$sha256" ]; then
	echo "openrig-fx: no release for $arch in $lock" >&2
	exit 1
fi
name=openrig-fx-$version-$arch
archive=$downloads/$name.tar.gz
url=https://github.com/Siryu6/openrig-fx/releases/download/v$version/$name.tar.gz

checked() {
	echo "$sha256  $1" | sha256sum -c --status 2>/dev/null
}
mkdir -p "$downloads"
if ! checked "$archive"; then
	rm -f "$archive.part"
	wget -q -O "$archive.part" "$url"
	if ! checked "$archive.part"; then
		rm -f "$archive.part"
		echo "openrig-fx: $url does not match the SHA-256 of $lock" >&2
		exit 1
	fi
	mv "$archive.part" "$archive"
fi

unpacked=$folder.unpacked
rm -rf "$folder" "$unpacked"
mkdir -p "$unpacked" "$folder"
tar -C "$unpacked" --no-same-owner -xzf "$archive"
bundles=
for bundle in "$unpacked/$name"/*.lv2; do
	[ -d "$bundle" ] || continue
	cp -R "$bundle" "$folder/"
	bundles="$bundles${bundles:+, }\"$(basename "$bundle")\""
done
rm -rf "$unpacked"
if [ -z "$bundles" ]; then
	echo "openrig-fx: no LV2 bundle in $archive" >&2
	exit 1
fi
printf '[{"package": "openrig-fx", "version": "%s", "bundles": [%s]}]\n' \
	"$version" "$bundles" >"$folder/bundled.json"
chmod -R u=rwX,go=rX "$folder"
echo "OpenRig FX $version ($arch): $folder"
