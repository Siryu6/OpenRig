# Patches for the x86_64 image

Applied by Buildroot (`BR2_GLOBAL_PATCH_DIR`), one directory per package,
in file name order.

`linux/linux.hash` is the sha256 of the pinned kernel tarball
(`BR2_DOWNLOAD_FORCE_CHECK_HASHES`): update it with the version in
`configs/pedalboard_x86_64_defconfig`.

## linux: Intel graphics (i915) on the real-time kernel

Mainline i915 `depends on !PREEMPT_RT`, so with our `PREEMPT_RT` kernel
Kconfig dropped `CONFIG_DRM_I915` without a word and Intel PCs had no
display. The PREEMPT_RT patch set still carries the patches that make i915
safe on RT and lift that dependency (the "DRM" section of its `series`).
They are taken as-is, in the order of the series, from
[patches-6.18.63-rt10.tar.xz](https://cdn.kernel.org/pub/linux/kernel/projects/rt/6.18/patches-6.18.63-rt10.tar.xz)
(sha256 `16e9027bab06e690d728b2b06526edef83dac846a516ac622e3c2fbd96bf1a1e`,
from that directory's `sha256sums.asc`), with only a number added in
front of their names:

```
431dcc53a0ceadb38c285697a09103353639f395486fdae27e81484961af92ee  0001-drm-i915-Use-preempt_disable-enable_rt-where-recomme.patch
f3c613e7baecb18b1604e50a4e6e6a46bd4695c29b46d32f52e762c5a8f603a4  0002-drm-i915-Don-t-disable-interrupts-on-PREEMPT_RT-duri.patch
1a6e19728c8124392c0da29b1366d2cd6e74c15708c963f600e986c7bd494822  0003-drm-i915-Disable-tracing-points-on-PREEMPT_RT.patch
14cbd175d5944c6b646bd5f042e4a85366cd05aa0dc6fc55341aa6c2f0b09edb  0004-drm-i915-gt-Use-spin_lock_irq-instead-of-local_irq_d.patch
f03e93e4bf783f4a063a2e79e919b88bc21682a3cc699d7b8f2aaa6078ed8adc  0005-drm-i915-Drop-the-irqs_disabled-check.patch
05e4c50cb734ee3b1f0d133d41c1a0f2055d45df8bdca5bf33b1781e6346f7ee  0006-drm-i915-guc-Consider-also-RCU-depth-in-busy-loop.patch
a7584c71965ad842f4d1b08479a4fc942b11113f5b3447aa1da8f726f8f75c44  0007-drm-i915-Consider-RCU-read-section-as-atomic.patch
698525ed06c0f33ef25276d2846c608722ba383a52c1dfab82a51914d5cf6362  0008-Revert-drm-i915-Depend-on-PREEMPT_RT.patch
```

Check them with `sha256sum -c` on that block (from `linux/`).

When the kernel version changes, take the same patches from the matching
`patches-<version>-rt<n>.tar.xz` (or the closest older one), or drop them
once mainline i915 no longer depends on `!PREEMPT_RT`. If they no longer
apply, the build stops at the kernel; if i915 is left out some other way,
`board/common/check-kernel-config.sh` stops it right after the kernel is
configured.
