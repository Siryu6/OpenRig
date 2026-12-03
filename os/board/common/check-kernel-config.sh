#!/bin/sh
#
# Fails when the kernel configuration lost an option our fragments ask for.
# Kconfig drops an option whose dependencies are not met without a word
# (CONFIG_DRM_I915 once vanished that way from the real-time kernel), so
# Buildroot runs this right after configuring the kernel (os/external.mk).
#
# Usage: check-kernel-config.sh <kernel .config> <fragment>...
#
# Each `CONFIG_X=value` of a fragment must be in the .config as is, and
# each `# CONFIG_X is not set` must not be set there. When a fragment sets
# an option twice, the last one counts, as when the fragments are merged.

set -eu

config=$1
shift
[ -r "$config" ] || {
	echo "check-kernel-config: cannot read $config" >&2
	exit 2
}

missing=$(awk '
	# Later lines (and later fragments) override earlier ones
	FILENAME != config {
		if ($0 ~ /^CONFIG_[A-Za-z0-9_]+=/) {
			name = $0
			sub(/=.*/, "", name)
			want[name] = $0
		} else if ($0 ~ /^# CONFIG_[A-Za-z0-9_]+ is not set$/) {
			want[$2] = "unset"
		}
		next
	}
	/^CONFIG_[A-Za-z0-9_]+=/ {
		name = $0
		sub(/=.*/, "", name)
		got[name] = $0
	}
	END {
		for (name in want) {
			if (want[name] == "unset") {
				if ((name in got) && got[name] != name "=n")
					print "  " name ": asked unset, got " got[name]
			} else if (!(name in got)) {
				print "  " want[name] ": not set"
			} else if (got[name] != want[name]) {
				print "  " want[name] ": got " got[name]
			}
		}
	}
' config="$config" "$@" "$config" | sort)

if [ -n "$missing" ]; then
	echo "check-kernel-config: the kernel configuration ($config) lacks options our fragments ask for (an unmet 'depends on'?):" >&2
	echo "$missing" >&2
	exit 1
fi
echo "check-kernel-config: every option of the fragments is in $config"
