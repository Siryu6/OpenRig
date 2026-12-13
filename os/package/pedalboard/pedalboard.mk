################################################################################
#
# pedalboard
#
################################################################################

# Built from this checkout (working tree included), not from a release
PEDALBOARD_VERSION = local
PEDALBOARD_SITE = $(BR2_EXTERNAL_PEDALBOARD_PATH)/..
PEDALBOARD_SITE_METHOD = local
PEDALBOARD_LICENSE = GPL-3.0-or-later
PEDALBOARD_DEPENDENCIES = \
	host-pkgconf \
	$(BR2_CMAKE_HOST_DEPENDENCY) \
	alsa-lib jack2 lilv libinput libxkbcommon libdrm \
	fontconfig mesa3d # fontconfig-sys runs pkg-config, the KMS backend links -lgbm

# Build outputs, Buildroot trees, the compiler cache (os/.ccache, gigabytes
# by the time the app builds) and the app's fallback data folder of the
# checkout: none of them is needed to build the app
PEDALBOARD_OVERRIDE_SRCDIR_RSYNC_EXCLUSIONS = \
	--exclude /target --exclude /os/output --exclude /os/.cache \
	--exclude /os/.ccache --exclude /os/keys --exclude /pedalboard-data

PEDALBOARD_FEATURES = kms,headless,lv2,nam,tone3000,midi,splash,update,store,rigs-online,remote
ifeq ($(BR2_PACKAGE_PEDALBOARD_GPIO),y)
PEDALBOARD_FEATURES += gpio
endif

PEDALBOARD_CARGO_BUILD_OPTS = \
	--no-default-features \
	--features $(subst $(space),$(comma),$(strip $(PEDALBOARD_FEATURES)))

# The cc / cmake crates build NeuralAudio, ring and aws-lc-sys (TLS, built
# with cc and its pregenerated bindings: no bindgen) with the cross compiler
# (CC / CXX); host tools keep the host compiler. alsa-sys finds alsa-lib
# through Buildroot's pkg-config, which points at the staging tree.
PEDALBOARD_CARGO_ENV = \
	HOST_CC="$(HOSTCC)" \
	HOST_CXX="$(HOSTCXX)" \
	PKG_CONFIG_ALLOW_CROSS=1 \
	TARGET_CMAKE_TOOLCHAIN_FILE="$(HOST_DIR)/share/buildroot/toolchainfile.cmake"

# Buildroot sets the release profile from the global options, over
# Cargo.toml: opt-level 2 from BR2_OPTIMIZE_2, LTO off without
# BR2_ENABLE_LTO. The app wants opt-level 3 (remote frames encode about 3x
# faster); LTO stays off: neither thin nor fat made the DSP, the UI or
# the frames measurably faster, and they make the binary larger or the
# link twice as long (see docs/OS.md). Later on the command line than
# Buildroot's, so these win.
PEDALBOARD_CARGO_ENV += \
	CARGO_PROFILE_RELEASE_OPT_LEVEL=3 \
	CARGO_PROFILE_RELEASE_LTO=false

# Incremental for the quick app builds (pedalboard-app below): a one-line
# change then rebuilds in about half the time. Images and releases are not.
# Going from one to the other compiles every crate again, once.
ifeq ($(PEDALBOARD_INCREMENTAL),y)
PEDALBOARD_CARGO_ENV += CARGO_PROFILE_RELEASE_INCREMENTAL=true
endif

# The cargo infrastructure vendors the crates when it downloads a source
# archive; a local source is not downloaded, so vendor it before each
# build (cargo is ready by then, unlike at the rsync step). Before the
# build rather than the configure step, so `pedalboard-rebuild` picks up a
# changed Cargo.lock. Needs network access for new crates (they are cached
# in the Buildroot download dir). Only when Cargo.lock changed since the
# last vendoring: vendoring writes every crate again, and the build scripts
# that watch their files (aws-lc-sys, Slint's compiler) would run again,
# with all that depends on them.
define PEDALBOARD_VENDOR_CRATES
	cd $(@D) && mkdir -p .cargo $(BR_CARGO_HOME) && \
	if ! cmp -s Cargo.lock .cargo/vendored.lock; then \
		$(HOST_MAKE_ENV) CARGO_HOME=$(BR_CARGO_HOME) \
		flock $(BR_CARGO_HOME)/.br-lock \
		cargo vendor --locked VENDOR > .cargo/config.toml && \
		cp Cargo.lock .cargo/vendored.lock; \
	fi
endef
PEDALBOARD_PRE_BUILD_HOOKS += PEDALBOARD_VENDOR_CRATES

# Install the binary built above rather than rebuilding it with cargo install
define PEDALBOARD_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 \
		$(@D)/target/$(RUSTC_TARGET_NAME)/$(if $(BR2_ENABLE_DEBUG),debug,release)/pedalboard \
		$(TARGET_DIR)/usr/bin/pedalboard
	$(INSTALL) -D -m 0755 \
		$(@D)/target/$(RUSTC_TARGET_NAME)/$(if $(BR2_ENABLE_DEBUG),debug,release)/pedalboard-splash \
		$(TARGET_DIR)/usr/libexec/pedalboard/splash
	$(INSTALL) -D -m 0755 \
		$(@D)/target/$(RUSTC_TARGET_NAME)/$(if $(BR2_ENABLE_DEBUG),debug,release)/pedalboard-bench \
		$(TARGET_DIR)/usr/bin/pedalboard-bench
endef

# OpenRig FX, bundled with the app (os/openrig-fx.sh, version pinned in
# os/openrig-fx.lock): in lib/pedalboard/lv2 of its prefix, where it finds
# them, and in app updates (board/common/make-bundle.sh)
define PEDALBOARD_INSTALL_OPENRIG_FX
	$(BR2_EXTERNAL_PEDALBOARD_PATH)/openrig-fx.sh $(BR2_ARCH) \
		$(TARGET_DIR)/usr/lib/pedalboard/lv2 $(DL_DIR)/openrig-fx
endef
PEDALBOARD_POST_INSTALL_TARGET_HOOKS += PEDALBOARD_INSTALL_OPENRIG_FX

$(eval $(cargo-package))

# The app alone, to try a change on a pedalboard running this build's
# system (`make -C os app-<board>`, docs/OS.md "Try an app change"): the
# app built again, stripped as in the image, then images/app.raucb for the
# system of the last image build. No root filesystem, images or system
# update.
.PHONY: pedalboard-app
pedalboard-app: pedalboard-rebuild
	@test -f $(TARGET_DIR)/etc/pedalboard-release || \
		{ echo "pedalboard-app: build the image first" >&2; exit 1; }
	$(STRIPCMD) $(TARGET_DIR)/usr/bin/pedalboard
	PATH=$(BR_PATH) BUILD_DIR=$(BUILD_DIR) BINARIES_DIR=$(BINARIES_DIR) \
		TARGET_DIR=$(TARGET_DIR) HOST_DIR=$(HOST_DIR) \
		$(BR2_EXTERNAL_PEDALBOARD_PATH)/board/common/make-bundle.sh \
		$$(sed -n 's/^compatible=//p' $(TARGET_DIR)/etc/rauc/system.conf)
