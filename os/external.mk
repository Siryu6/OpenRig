include $(sort $(wildcard $(BR2_EXTERNAL_PEDALBOARD_PATH)/package/*/*.mk))

# Fail right after the kernel is configured when it lost an option our
# fragments ask for: Kconfig drops one whose dependencies are not met
# without a word (board/common/check-kernel-config.sh)
define PEDALBOARD_LINUX_CHECK_CONFIG
	$(BR2_EXTERNAL_PEDALBOARD_PATH)/board/common/check-kernel-config.sh \
		$(LINUX_DIR)/.config $(LINUX_KCONFIG_FRAGMENT_FILES)
endef
LINUX_POST_CONFIGURE_HOOKS += PEDALBOARD_LINUX_CHECK_CONFIG
