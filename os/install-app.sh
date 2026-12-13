#!/bin/sh
#
# Installs the app of a build on a running pedalboard and restarts it, the
# quick way to try an app change (docs/OS.md, "Try an app change"):
#
#   os/install-app.sh <board> [<ssh destination>]
#
# The destination defaults to the QEMU test VM, ssh://root@127.0.0.1:2222.
# It goes through the app updates of the image (pedalboard-update
# install-app): the pedalboard must run the system the app was built for
# (same OS_ID) and trust the key that signed it (os/keys). SSH runs as
# $SSH (default ssh), e.g. SSH="ssh -i key".

set -eu

if [ $# -lt 1 ] || [ $# -gt 2 ]; then
	sed -n '6s/^# \{0,1\}//p' "$0" >&2
	exit 2
fi
bundle=$(cd "$(dirname "$0")" && pwd)/output/$1/images/app.raucb
dest=${2:-ssh://root@127.0.0.1:2222}
[ -f "$bundle" ] || {
	echo "install-app: no $bundle: build the app first" >&2
	exit 1
}

# One connection: the bundle on its standard input. The app restarts
# through init, which runs the update just installed. The script runs on
# the pedalboard, not here.
# shellcheck disable=SC2016
${SSH:-ssh} "$dest" 'f=/data/app.raucb
cat >"$f" || exit 1
pedalboard-update install-app "$f"
s=$?
rm -f "$f"
[ "$s" = 0 ] || exit "$s"
pid=$(pidof pedalboard) && kill $pid
echo "install-app: app restarting"' <"$bundle"
