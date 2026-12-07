#!/bin/sh
#
# OS_ID of a board: a fingerprint of the system without the app.
#
#   os/os-id.sh <board>     prints 16 hex digits
#
# Inputs: Buildroot's version, the board's defconfig and the pedalboard
# tree (scripts, overlays, kernel fragments, packages, the libraries the
# app's package selects) except the app's build recipe. An app built for
# one system runs on every system with the same OS_ID, so an update between
# them only replaces the app (docs/OS.md, "Updates"). The image records it
# in /etc/pedalboard-release (board/common/post-build.sh), and releases
# reuse the build of a system whose OS_ID has not changed
# (.github/workflows/build-release.yml).

set -eu

[ $# -eq 1 ] || {
	sed -n '5s/^# \{0,1\}//p' "$0" >&2
	exit 2
}
cd "$(dirname "$0")"
defconfig=configs/pedalboard_$1_defconfig
[ -f "$defconfig" ] || {
	echo "os-id: no $defconfig" >&2
	exit 1
}
{
	grep -E '^BR_(VERSION|SHA256) ' Makefile
	sha256sum "$defconfig"
	find board package Config.in external.desc external.mk -type f \
		! -path 'package/pedalboard/pedalboard.mk' | LC_ALL=C sort | xargs sha256sum
} | sha256sum | cut -c1-16
