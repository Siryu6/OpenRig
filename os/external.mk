include $(sort $(wildcard $(BR2_EXTERNAL_PEDALBOARD_PATH)/package/*/*.mk))

# Fail right after the kernel is configured when it lost an option our
# fragments ask for: Kconfig drops one whose dependencies are not met
# without a word (board/common/check-kernel-config.sh)
define PEDALBOARD_LINUX_CHECK_CONFIG
	$(BR2_EXTERNAL_PEDALBOARD_PATH)/board/common/check-kernel-config.sh \
		$(LINUX_DIR)/.config $(LINUX_KCONFIG_FRAGMENT_FILES)
endef
LINUX_POST_CONFIGURE_HOOKS += PEDALBOARD_LINUX_CHECK_CONFIG

# Wi-Fi firmware Buildroot has no option for (x86_64 image): Qualcomm
# QCA6174 (ath10k, Killer 1535), WCN6855 / QCA6390 (ath11k, QCNFA765 in
# many AMD laptops and mini PCs), WCN7850 (ath12k), MediaTek MT7610U and
# MT7663U dongles. linux-firmware links the WCN6855 hw2.1 files to hw2.0
# from its WHENCE list.
ifeq ($(BR2_x86_64)$(BR2_PACKAGE_LINUX_FIRMWARE),yy)
LINUX_FIRMWARE_FILES += \
	ath10k/QCA6174/hw3.0/board.bin \
	ath10k/QCA6174/hw3.0/board-2.bin \
	ath10k/QCA6174/hw3.0/firmware-4.bin \
	ath10k/QCA6174/hw3.0/firmware-6.bin \
	ath11k/QCA6390/hw2.0/board-2.bin \
	ath11k/QCA6390/hw2.0/amss.bin \
	ath11k/QCA6390/hw2.0/m3.bin \
	ath11k/WCN6855/hw2.0/regdb.bin \
	ath11k/WCN6855/hw2.0/board-2.bin \
	ath11k/WCN6855/hw2.0/amss.bin \
	ath11k/WCN6855/hw2.0/m3.bin \
	ath11k/WCN6855/hw2.0/nfa765/amss.bin \
	ath11k/WCN6855/hw2.0/nfa765/m3.bin \
	ath12k/WCN7850/hw2.0/board-2.bin \
	ath12k/WCN7850/hw2.0/amss.bin \
	ath12k/WCN7850/hw2.0/m3.bin \
	ath12k/WCN7850/hw2.0/ncm865/amss.bin \
	ath12k/WCN7850/hw2.0/ncm865/m3.bin \
	mediatek/mt7610u.bin \
	mediatek/mt7663pr2h.bin \
	mediatek/mt7663_n9_v3.bin \
	mediatek/mt7663pr2h_rebb.bin \
	mediatek/mt7663_n9_rebb.bin
endif
