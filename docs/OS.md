# Pedalboard OS

A small Linux image that boots straight into the pedalboard: no desktop, no
login, the UI full screen on the display (DRM/KMS) and JACK on the audio
interface with a real-time kernel. Built with [Buildroot](https://buildroot.org)
from `os/`, for:

| Board | Image | Kernel |
|---|---|---|
| Raspberry Pi 5 (and Pi 500) | `os/output/rpi5/images/sdcard.img` | Raspberry Pi 6.18 (rpi-6.18.y), `PREEMPT_RT` |
| x86_64 mini PC, UEFI, Intel graphics, x86-64-v3 CPU (AVX2) | `os/output/x86_64/images/disk.img` | mainline 6.18 LTS, `PREEMPT_RT` |

The x86_64 image is built for x86-64-v3: the CPU needs AVX2 and FMA
(Intel Haswell, 2013, and later, e.g. the N100; AMD Excavator / Zen and
later). It does not start on older CPUs or on low-power Celerons and
Pentiums without AVX2 (J4125, N4020, J3455…): check with
`grep -o avx2 /proc/cpuinfo` before buying. The neural amp models run
about 1.8 times faster than with the baseline instruction set.

Kernel fixes taken from newer Raspberry Pi kernels go in `os/board/rpi5/patches`
(why each one is there: its README).

On x86_64, the Intel graphics driver (i915) is not allowed on a
`PREEMPT_RT` kernel in mainline: the image carries the PREEMPT_RT patch
set's i915 patches (`os/board/x86_64/patches`, see its README). i915 is a
module, loaded by udev once the root file system is mounted, so it finds
its firmware (GuC, HuC, DMC). Until then, and for good on a GPU the image
has no driver for (AMD, a future Intel), `simpledrm` drives the
firmware's framebuffer: the splash and the UI still show, at the
resolution the firmware chose, and the UI renders on the CPU (llvmpipe),
which leaves less of it for the audio.

Network on x86_64: the kernel fragment lists each Wi-Fi chip, not only
its family (`CONFIG_RTW88` alone builds no driver): Intel (DVM, MVM, MLD),
Realtek (rtw89, rtw88, rtlwifi, rtl8xxxu, rtl8187), MediaTek and Ralink
(mt76, rt2800), Qualcomm Atheros (ath9k, ath10k, ath11k, ath12k,
carl9170), built into the PC (PCIe) or plugged in (USB), plus Ethernet
(r8169, e1000/e1000e, igb, igc) and USB Ethernet adapters (r8152,
ax88179, CDC ECM/NCM). Their firmware comes from
`pedalboard_x86_64_defconfig`, and from `os/external.mk` for the files
Buildroot has no option for. Broadcom and Marvell cards are not covered.
When adding a chip, add its option to `os/board/x86_64/linux.fragment`
and its firmware in the same change. Right after configuring the kernel,
the build checks that every option of the kernel fragments made it into
the configuration (`os/board/common/check-kernel-config.sh`) and stops if
one was dropped.

## Build

On Linux, with Buildroot's
[host requirements](https://buildroot.org/downloads/manual/manual.html#requirement-mandatory)
(`build-essential`, `bc`, `cpio`, `rsync`, `unzip`, `wget`…):

```bash
git submodule update --init --recursive    # NeuralAudio
make -C os rpi5                             # or: make -C os x86_64
```

Besides the image, a build writes `update.raucb` next to it: the same
system as an update (see [Updates](#updates)).

The first run downloads Buildroot (pinned, checked by sha256) into
`os/.cache`, then every source into `os/.cache/dl`. A first build takes about
20 GB of disk and one to three hours (the x86_64 image also builds LLVM, for
the Intel graphics driver); later ones reuse what is built.

On macOS, Windows (WSL 2) or a Linux without the requirements, build in a
container (Docker, or Podman with `DOCKER=podman`; the checkout must be on
a case-sensitive file system, e.g. inside WSL rather than on `C:`):

```bash
make -C os docker-rpi5               # Podman: make -C os DOCKER=podman docker-rpi5
```

Other targets, for one board: `make -C os rpi5-menuconfig`,
`rpi5-linux-menuconfig`, `rpi5-pedalboard-rebuild rpi5` (rebuild the app,
then the image), `app-rpi5` (the app alone, see
[Try an app change](#try-an-app-change)), `rpi5-clean`. `make -C os help` lists them.

The app is built with `--no-default-features --features
kms,headless,lv2,nam,tone3000,midi,splash,update,store,rigs-online,remote` (plus
`gpio` on the Pi): no X11 / Wayland. Its
dependencies are vendored from `Cargo.lock` at build time; the image's rustc
is 1.99 (`RUST_BIN_VERSION` in `os/Makefile`, newer than Buildroot's own),
the app's `rust-version`. Update the lockfile with `cargo update
--ignore-rust-version` and build with rustc 1.99: plain `cargo update` takes
the lowest `rust-version` of the workspace (1.80, the shared
`crates/openrig-rig`) and would pick old versions of many crates.
Buildroot builds every Rust package with the release profile its own
options give (`opt-level` 2 from `BR2_OPTIMIZE_2`, no LTO), over
`Cargo.toml`; `pedalboard.mk` sets the app back to `opt-level` 3, still
without LTO. Measured on x86_64 (thread CPU time, same machine): opt-level
3 encodes the remote's PNG frames about 3x faster (855 µs to 287 µs for
1024x600) and leaves the audio path as it was (the NAM C++ is `-O3`
anyway); thin LTO added nothing measurable and 8 MB to the binary, fat LTO
nothing either and doubled the app's link time.
Slint's KMS backend is a patched copy in `third_party/` (see its
`PATCHED.md`): it could not display on drivers without framebuffer
modifiers (virtio-gpu in QEMU), and touch did not turn with the screen.

### Test in QEMU

The x86_64 image (built first, `make -C os x86_64`) boots in QEMU, in a
container (Docker, or Podman with `DOCKER=podman`; KVM when `/dev/kvm`
exists):

```bash
make -C os qemu-x86_64 QEMU_KEYS=~/.ssh/id_ed25519.pub
ssh -p 2222 root@127.0.0.1       # 127.0.0.1, not localhost (IPv6)
```

The screen is on VNC `127.0.0.1:5900`. The test works on a copy of the
image in `os/output/x86_64/qemu`, with a root shell on the serial console
(`serial.sock`, logged to `serial.log`) and QMP on `qmp.sock`; delete
`disk.img` there to start again from a first boot (the keys are only copied
then). `QEMU_SCREEN=1024x600` sets
the display size. `QEMU_GPU=std` swaps virtio-gpu for a plain VGA card the
image has no driver for, to check the `simpledrm` fallback, and
`QEMU_GPU=none` boots with no display at all (no VNC), as a pedal without a
screen: the app runs headless and only the web remote shows it. The copy's JACK buffer is
1024 x 3: QEMU's sound card cannot keep up with 128 x 2.

### Try an app change

Once an image is built and running (in QEMU, or on a pedalboard flashed
with it), an app change does not need a new image: build the app alone and
install it as an app update (see [Updates](#updates)):

```bash
make -C os app-x86_64              # or docker-app-x86_64, app-rpi5
make -C os install-app-x86_64      # the QEMU VM
make -C os install-app-rpi5 PEDAL=root@openrig-1a2b.local
```

`app-<board>` builds the app again, then `images/app.raucb` for the system
of the last image build; nothing else of the image is touched. A one-line
change takes about two minutes on x86_64, against five to six for
`x86_64-pedalboard-rebuild x86_64` and a new image. `install-app-<board>`
sends the bundle over SSH (`SSH="ssh -i key"` for another key), installs it
and restarts the app, which then runs the new build as a trial, like any app
update.

The app is built incrementally there (images and releases are not): going
from one to the other compiles every crate again, once, and a later image
build takes this app as it is until `x86_64-pedalboard-rebuild`. The
pedalboard must run the same system (`OS_ID`) as the last image build and
trust its update key: after a change under `os/board` or `os/package`,
build and install the image again.

## Flash

Installing a release image, on a Pi or a mini PC, is in the user guide:
[Raspberry Pi 5](https://docs.openrig.eu/getting-started/raspberry-pi/),
[mini PC](https://docs.openrig.eu/getting-started/mini-pc/). A local build
is written the same way, for instance:

```bash
sudo dd if=os/output/rpi5/images/sdcard.img of=/dev/sdX bs=4M conv=fsync status=progress
```

The mini PC boots it in UEFI mode, with Secure Boot off.

## Settings

The first partition (FAT, readable from any computer) holds
`pedalboard.txt`:

| Key | Default | |
|---|---|---|
| `audio_device` | `auto` | First USB interface or sound HAT (HDMI is skipped), or a card name from `/proc/asound/cards`: `AudioBox`, `pisound`… |
| `sample_rate` | `48000` | Hz |
| `period`, `periods` | `128`, `2` | JACK buffer: 128 × 2 at 48 kHz adds about 5 ms each way |
| `display_rotation` | `0` | 0, 90, 180 or 270 (clockwise; touch turns too) |
| `display_zoom` | `100` | Size of the whole UI in percent, 100 to 300. Brought down to what leaves the UI 800 x 480 of its own pixels: 125 on 1024 x 600, 150 on 1280 x 720, no zoom on 800 x 480. Also in Settings → Audio & system → Screen zoom, applied at once |
| `display` | `auto` | Where the UI is: `auto` (any connected display, touch or not; headless when none is connected), `screen`, or `remote` (headless: the UI runs offscreen and is streamed to the Editor in the browser). A display that cannot be opened makes the app run headless, never stop |
| `wifi_country` | empty | Two letters (`FR`, `US`…): the Wi-Fi channels allowed there |
| `keyboard_layout` | `us` | Layout of a USB keyboard, xkb names: `us`, `fr`, `de`, `gb`, `ch`… |
| `remote_password` | empty (off) | Remote control password, 8 to 63 characters, also the hotspot's key; `off` turns it off |
| `remote_hotspot` | `auto` | The remote control's Wi-Fi hotspot: `auto` (after 45 s without a network, until a network is joined), `on` or `off` |
| `wifi_ssid`, `wifi_password` | empty | A Wi-Fi network to join without a screen |

`remote_password`, `wifi_ssid` and `wifi_password` are read once, at the
next start, as root (`S00storage` runs `pedalboard remote-setup`): the
password is kept as an Argon2id hash in `/data/pedalboard/remote.json`, the
network and the hotspot as NetworkManager profiles in `/data/network`, and
the lines become `(saved)` so the card holds no secret. Quotes around a
value are removed; these values may contain any character. See
[REMOTE.md](REMOTE.md).

Values are read at boot; restart after editing. Keys are lowercase and
values plain (letters, digits, `_ . : , -`): anything else is ignored and the
default is used. Wi-Fi networks are chosen in
Settings → Wi-Fi, as on Raspberry Pi OS.

On the Pi, firmware settings of your own (a sound HAT's overlay, e.g.
`dtoverlay=pisound`) go in `extra.txt` on the boot partition in use (the
`SYSTEM` partition numbered `boot_partition` in `autoboot.txt`: 2 on a new
card), which `config.txt` includes. Updates keep it, and the kernel
arguments added to `cmdline.txt` there.

### Raspberry Pi Touch Display 2

The official DSI touch display (5", 7" or 10.1") works on a Pi 5 without
any setting: the firmware detects it and loads its overlay.

- **Cable**: the 22-way to 15-way cable for the 5" and 7" models (the
  15-way to 15-way one does not fit the Pi 5), the 22-way to 22-way cable
  for the 10.1". Either `DISP` connector works.
- **Bootloader**: the Pi 5 detects the display in its EEPROM bootloader;
  the 10.1" needs a recent one. Update it once with Raspberry Pi Imager
  (Misc utility images → Bootloader) or `sudo rpi-eeprom-update -a` on
  Raspberry Pi OS.
- **Rotation**: the panel is portrait (720 x 1280, or 1200 x 1920 for the
  10.1"). Set `display_rotation=90` (or `270`, depending on which way the
  display is mounted) in `pedalboard.txt`, or in Settings → Audio & system
  → Screen rotation: the picture and the touch turn together.
- **Without detection** (old bootloader, or detection fails on `DISP0`),
  load the overlay in `extra.txt`, adding `,dsi0` for the `DISP0`
  connector, e.g. `dtoverlay=vc4-kms-dsi-ili9881-7inch,dsi0`. The others
  are `vc4-kms-dsi-ili9881-5inch` and `vc4-kms-dsi-ili79600-10-1inch`.

With an HDMI screen connected too, the UI opens on the first one found:
leave only one display connected.

## Storage

Two copies of the system (slots A and B, for [updates](#updates)) and one
data partition:

| Raspberry Pi | x86_64 | Mounted | |
|---|---|---|---|
| 1, FAT `PEDALBOARD` | 1, FAT (EFI) `PEDALBOARD` | `/boot`, read-only | `pedalboard.txt`, `authorized_keys`, the slot to start (`autoboot.txt` / GRUB's `grubenv`) |
| 2, 3, FAT `SYSTEM` | | | Firmware and kernel of slots A and B |
| 4, 5, ext4 | 2, 3, ext4 | `/`, read-only | System of slots A and B (1 GB partitions, 512 MB file systems on the Pi and 768 MB on x86_64, the kernel in `/boot` on x86_64): never written while running, so a power cut cannot damage it |
| 6, ext4 | 4, ext4 | `/data` | Created on first boot over the rest of the disk |

System B and the data partition are created on first boot.

`/data` holds what changes: `/data/pedalboard` (presets, setlists, session,
NAM models, IRs, TONE3000 sign-in, LV2 bundles in `lv2/`), the Wi-Fi networks,
root's `authorized_keys` (`/data/ssh`), the SSH host keys, the update state
(`/data/update`, `/data/rauc`), app updates (`/data/app`) and `/var/lib`. It is checked at every boot. When it cannot
be mounted, the pedalboard runs on a RAM disk (logged): nothing is kept.

The app runs as user `pedalboard`, uid and gid 1000. Users that own files
on `/data` have fixed ids in `os/board/common/users.table`, so that the
files keep their owner across updates:

| User | uid and gid | Directory |
|---|---|---|
| `pedalboard` | 1000 | `/data/pedalboard` |
| `chrony` | 1001 | `/data/var/lib/chrony` |

Buildroot gives the other system users automatic ids from 100 to 999, which
can change between images; the fixed ids are above that range. Images up to
0.17.0 picked all ids at build time. At every boot, `S00storage` gives every
file in these directories that its user does not own back to it: owners
only, modes are kept, links are not followed. Nothing outside these
directories is changed. A new user that keeps files on `/data` gets a line
in `users.table` and in `S00storage`.

### USB drives

A USB stick, card reader or USB disk is mounted when it is plugged in, for
rigs ([RIGS.md](RIGS.md)) and backups ([BACKUP.md](BACKUP.md)): each FAT
(FAT16, FAT32), exFAT or ext4 file system on it, in `/media/<label>` (the
file system's label, else its UUID; `-2`, `-3`… when two drives have the
same). `/media` is a RAM disk: the root file system stays read-only.

- **Mount**: a udev rule (`/etc/udev/rules.d/90-pedalboard-drives.rules`)
  runs `/usr/libexec/pedalboard/drives add` for USB block devices only,
  so the internal disks (NVMe, SATA, SD card) are never mounted, nor the
  disk the system runs from when it is a USB stick or SSD. Options:
  `nosuid,nodev,noexec,noatime`; FAT and exFAT files belong to the
  `pedalboard` user, and FAT is written at each file close (`flush`);
  ext4 keeps the owners of the drive and commits every second. On ext4
  the app writes in an `OpenRig` folder at the top of the drive: the
  script makes it at mount time (or takes the one there) and gives that
  folder alone to `pedalboard` (`chown -h`, not recursive, a link is left
  alone). Files already in it keep their owners; nothing else on the drive
  changes. The app writes at the top when it may (FAT, exFAT), else in
  `OpenRig`, and looks for rigs and backups in both.
- **Eject**: the Eject button (Rigs panel, Settings → Backup) ejects the
  drive the panel shows and writes to (the first one, by name, when there
  are several), and only that one. It asks the same script, run by init as root (`drives serve`, FIFO
  `/run/pedalboard/drives/request`): it writes what is cached, unmounts
  every file system of the drive and powers it off. A drive in use (a
  backup being written) is not ejected; try again once it is done.
- **Pulled out without Eject**: it is unmounted at once (lazily, so files
  still open cannot hang anything). Files the app wrote completely are on
  the drive (backups and rigs are written aside, synced, then renamed);
  one being written is lost.
- The app sees drives come and go without restarting (it looks at
  `/media` every two seconds).

`grep /media /proc/mounts` lists the drives mounted, and
`grep pedalboard-drives /var/log/messages` what was done (also in
`pedalboard-report`).

## Start-up and services

BusyBox init, no systemd. After mounting the storage, init starts and
restarts two services:

- **jackd**, on the audio interface, real-time priority 80. Without an
  interface it waits for one (plug it in at any time). The kernel's RCU
  threads run at priority 90 (`rcutree.kthread_prio=90`): an overloaded
  audio thread would otherwise starve them and hang the system (network,
  updates), not only crackle.
- **pedalboard**, the UI, full screen on the first display, as user
  `pedalboard`. When JACK stops or starts, the UI exits and is restarted with
  the audio, keeping the session. Menu ⋮ → Power off switches the board
  off (or restarts it) cleanly: the app saves the session and quits, then
  its launcher runs `poweroff` / `reboot` as root. An update being tried
  is kept first, and Restart also starts an installed update. A short
  press on the computer's power button (a mini PC's ACPI button, the Pi 5's
  button) does the same as Power off: the app reads the input devices that
  have a power key (its user is in `input`), no acpid is needed. On a Pi 5,
  its power button starts it again, and holding it still cuts the power.
  Before starting the app, the launcher loads the ALSA sequencer (MIDI)
  and opens `/dev/snd/seq` to the `audio` group itself
  (`/usr/libexec/pedalboard/alsa-seq`, also run before rtpmidid): the
  kernel creates it for root only and udev fixes that about a second later,
  too late for an app opening it at once.

NetworkManager (Wi-Fi, Ethernet), chrony (time) and dropbear (SSH) run as
well, with what they need (udev, syslog, D-Bus); nothing else by default.

### Mixer settings

A sound card's mixer (its inputs, routing and gains) starts with the
driver's defaults, and some codecs route nothing then: JACK times out on
the card (`ALSA: poll time out` in the log). So when a card appears, before
jackd starts at boot or when it is plugged in, a udev rule runs
`/usr/libexec/pedalboard/mixer restore`, which applies, in this order:

1. the settings saved for that card in `/var/lib/alsa/asound.state` (on
   `/data`);
2. the image's default for the card, in `/usr/share/pedalboard/alsa/`.
   The Raspberry Pi Codec Zero (card `Zero`, or `IQaudIOCODEC` for the
   IQaudIO board) gets AUX IN as the input and the headphone jack as the
   output, from Raspberry Pi's
   [Pi-Codec](https://github.com/raspberrypi/Pi-Codec) states;
3. otherwise the driver's defaults stay, as before.

Settings changed over SSH (`amixer`) are saved at power off
(`/etc/init.d/S02mixer`), for the changed cards only: a card left alone
keeps following the image's default, which an update can improve. After a
power cut nothing is saved: run `alsactl store` to save every card at
once. Removing `/var/lib/alsa/asound.state` goes back to the defaults at
the next boot. A default for another card is one more `.state` file in
`os/board/common/rootfs-overlay/usr/share/pedalboard/alsa/`
(`alsactl -f <file> store <card>` writes one).

**The pedal's name.** Each pedal has its own host name, `openrig-xxxx`,
chosen once by `/etc/init.d/S11name` (after udev, before NetworkManager)
and kept in `/data/pedal-id`: the end of the Wi-Fi card's address (the
same four characters as the hotspot `OpenRig-XXXX`), else of the wired
card's, else random. A new network card or address does not change it;
recreating `/data` may. `/etc/hostname` links to
`/run/pedalboard/hostname`, which that script writes, together with
`/run/pedalboard/hosts` for the hotspot's DNS (dnsmasq answers
`openrig-xxxx.local` and `openrig.local` with `10.42.0.1`). Two pedals on
one network have two names.

**avahi-daemon**, started by `/usr/libexec/pedalboard/mdns` from inittab
(respawned), runs only while the remote control (a password is set) or
Network MIDI is on: mDNS on the wired and Wi-Fi interfaces (UDP 5353), to
announce `openrig-xxxx.local` and the Network MIDI session
(`_apple-midi._udp`), IPv4 only (no IPv6 address record either, even over
IPv4): a global IPv6 address published there
would send phones to an address the remote control refuses (it serves
private and link-local clients). It starts again when a network card comes
or goes.
No host info, no workstation service, no wide-area, no reflector, no
avahi-autoipd.

Network MIDI (off by default, Settings → MIDI, see [MIDI.md](MIDI.md#network-midi))
adds one more, started by `/usr/libexec/pedalboard/network-midi` from
inittab (respawned) only while it is on:

- **rtpmidid** 26.01 (`os/package/rtpmidid`), as user `pedalboard`: RTP-MIDI
  on UDP 5004–5005, each session an ALSA sequencer port the app listens to
  once the device is allowed. Configuration in `/etc/rtpmidid/default.ini`
  (no ALSA port exported to the network), control socket
  `/run/rtpmidid/control.sock`. Three local patches: the version from the
  build, numeric peer addresses on the control socket, and the session
  announced when avahi becomes ready after rtpmidid started (else it is
  never published). The switch and the session name are kept in
  `/data/network-midi/` and written by the settings helper
  (`<id> network-midi on|off [name]`), which checks the name again.

The UI may serve the remote control ([REMOTE.md](REMOTE.md)): its launcher
gives it `CAP_NET_BIND_SERVICE` for port 80, and nothing else. Without a
display (`display=auto` and no display connected), with `display=remote`,
or when the display cannot be opened, the UI runs headless: drawn in memory
and streamed to the remote control's Editor; a display, if any, keeps the
boot logo. Plugged in later, a display gets the UI after an in-place
restart (see [REMOTE.md](REMOTE.md), "When the display cannot be used"). `/usr/libexec/pedalboard/hotspot`, run by init
as root, starts the remote control's hotspot as `remote_hotspot` says and
writes its state to `/run/pedalboard/remote/hotspot`. NetworkManager runs
dnsmasq for the hotspot's addresses (no dnsmasq service of its own), with no
firewall backend (no NAT: the hotspot reaches only the pedal).

A boot logo shows from early in the boot until the UI appears:
`/usr/libexec/pedalboard/splash` (the `pedalboard-splash` binary), started
by `/etc/init.d/S01splash`, draws
`/usr/share/pedalboard/splash.png` centered on the app background, turned
like `display_rotation`, and scaled down if it does not fit. The
firmware's framebuffer comes first (on a Pi 5 under a second after
power-on; on x86_64 through `simpledrm`), then the display driver replaces
it (about half a second later on a Pi 5; on x86_64 when udev loads the
Intel driver, a second or two later): the splash watches
the framebuffer for 10 s and draws the logo again on each new one. The logo
comes from `os/board/common/splash/splash.svg`, rendered by hand (command
in the SVG); the build does not render it again. Any PNG works. Before Linux drives the display, the screen may show its own
"No signal" message.

## SSH and logs

Logging in with a key (`authorized_keys` on the FAT partition, copied at
each boot) and the everyday commands are in the user guide:
[SSH and logs](https://docs.openrig.eu/help/ssh/). Behind them:

syslogd keeps up to 1024 bytes of a message
(`board/common/busybox.fragment`; BusyBox defaults to 256, which cut the
reason off warnings about files with long paths).

`pedalboard-report` gathers the versions, settings, the display (outputs
and their modes, drivers, touch devices; on a PC the graphics chips with
their PCI ids and driver, and a line when the display runs on the simpledrm
fallback; on a Pi the bootloader and the display overlays applied), sound cards and how JACK opened them, the HAT
and `extra.txt` (Pi), the kernel's display and audio messages, the
footswitch and encoder pins (`hardware.json`) and the kernel's GPIO
messages, the Wi-Fi state (networks in range and their security, the
regulatory domain) with the NetworkManager and wpa_supplicant log, and the
log of jackd and the app. Attach its output to an issue.

`/var/log` is in RAM: the logs start again at each boot.

There is no password login. Files copied to `/data/pedalboard` must belong
to the user: `chown -R pedalboard:pedalboard /data/pedalboard` (the next
boot does it too).

## Troubleshooting

The steps for users (boot messages, screen modes, power, no sound, a silent
output) are in the user guide:
[Troubleshooting](https://docs.openrig.eu/help/troubleshooting/). What
lies behind them:

- **Boot messages on x86_64.** The kernel has no text console, so the
  **Pedalboard (boot messages)** entry of the boot menu (F4 or Escape)
  draws them on the firmware's framebuffer (`earlycon=efifb`), and an error
  stays on screen (`panic=0`). Images older than this menu keep their
  `grub.cfg`: updates do not change the boot loader.
- **Data partition.** It is created on the first boot: a disk that still
  has only 2 partitions afterwards stopped before the system started.
- **x86_64 display on `simpledrm`.** A low resolution, a sluggish UI or
  audio dropouts on a PC with a working picture: the GPU has no driver in
  the image, or the Intel driver failed (`dmesg | grep -iE "i915|drm"`;
  `ls /sys/class/drm` shows `card0` driven by `simpledrm`), and the UI is
  rendered on the CPU.
- **Wi-Fi refuses the password.** The app logs nmcli's own message and the
  security of the network (`grep -E "nmcli|Wi-Fi" /var/log/messages`), and
  `pedalboard-report` adds what NetworkManager and wpa_supplicant said.
  `wifi_country` matters for channels 12–13 and 5 GHz DFS channels.
- **JACK times out on a sound HAT** (`ALSA: poll time out`, then
  `Reached max retry cnt`): the codec's mixer routes nothing. Set it with
  `amixer -c <card> sset <control> <value>`, then `alsactl store`;
  `pedalboard-report` shows the saved cards and what `mixer` restored at
  boot. See
  [Mixer settings](#mixer-settings).
- **A silent output.** `cat /proc/asound/card<card>/pcm0p/sub0/hw_params`
  shows how many channels JACK opened the card with. After
  `killall jackd; speaker-test …`, init starts jackd again 2 s later and
  it waits for the card until the test ends.

## Updates

⋮ → Updates → **Check for updates** compares the app with the
latest [release](https://github.com/Siryu6/OpenRig/releases) and offers
what to install, over Wi-Fi or Ethernet:

- **App update**: when the release was built on the same system as the
  one running, only the app is replaced (a few MB, the app restarts in a
  few seconds).
- **System update**: when the release needs a new system (kernel,
  libraries, drivers, scripts…), the whole system is installed on the
  other slot and the pedalboard restarts on it.

Both keep `/data` (presets, setlists, models, Wi-Fi networks) and the first
partition (`pedalboard.txt`, `authorized_keys`). Nothing is checked or
downloaded without the button.

### App or system: `OS_ID`

Each image records in `/etc/pedalboard-release` its version, the app's
(`APP_VERSION`), its board and `OS_ID`: a fingerprint of everything in the
system but the app (Buildroot's version, the board's defconfig, and every
file of `os/board`, `os/package` but `package/pedalboard/pedalboard.mk`,
and the external tree; computed by `os/os-id.sh <board>`, which
`board/common/post-build.sh` calls). Two
releases with the same `OS_ID` have the same system, so the app alone can
go from one to the other. A change in the system, including a library the
app's package selects (`package/pedalboard/Config.in`), changes the
`OS_ID` by itself: the next release then requires a system update, with
nothing to remember.

Each build makes two signed bundles in `images/` (`board/common/make-bundle.sh`):
`update.raucb`, the whole system, and `app.raucb`, the app alone (with the
plugins bundled with it, see [LV2 plugins](#lv2-plugins)) and the `OS_ID`
it was built for. A release publishes per board
(`os/release-assets.sh`):

| File | |
|---|---|
| `openrig-os-<version>-<board>.img.xz` | Image to [flash](#flash) |
| `openrig-os-<version>-<board>.raucb` | System update |
| `openrig-os-<version>-<board>-app.raucb` | App update |
| `openrig-os-<version>-<board>.json` | What the pedalboard reads: version, board, `OS_ID`, and the two bundles (file, size, SHA-256) |
| `openrig-os-<version>-<board>.sha256` | Checksums |

The pedalboard picks the app update when the `.json`'s `OS_ID` is its own,
else the system update. Until the `.json` of its board is published (the
release images take hours to build), it reports the release as being
prepared.

### How it installs

The app runs as the `pedalboard` user and cannot install anything: it
downloads the bundle into `/data/pedalboard/update`, checks its SHA-256,
then asks `/usr/libexec/pedalboard/updater` (started by init, as root)
through the FIFO `/run/pedalboard/update/request`. The updater copies the
bundle out of the app's reach and runs `pedalboard-update`, which checks
its signature with RAUC like any update:

- a **system update** (`pedalboard-update install`) is written to the
  other slot and tried at the next restart (below);
- an **app update** (`pedalboard-update install-app`) is extracted to
  `/data/app/<version>` (the binary, and its bundled plugins in `lv2/`),
  refused if its `OS_ID` is not the system's, and tried at the next start
  of the app: the UI launcher (`/usr/libexec/pedalboard/ui`) runs it
  instead of `/usr/bin/pedalboard`.

The app tried is kept once it has run 30 seconds and still responds (it
writes `/run/pedalboard/app/alive` again every second; the launcher removes
it at 25 s and looks for it at 30 s), or when it is switched off or
restarted from its menu before. It is undone, and the previous app runs
again, when it crashes, hangs (the launcher stops it at 30 s), or the power
is cut before it was kept. When it quits by itself before (the JACK server
stopped or started), it is tried again, up to three times.

An app update runs only on the system it was installed on. After a system
update, the system's own app runs (it is at least as new); the app update
is used again if the board goes back to the previous system, and deleted
once the new one is kept.

### By hand

The same bundles install over SSH, e.g. from a release or a local build:

```bash
scp -O os/output/rpi5/images/update.raucb root@192.168.1.42:/data/
ssh root@192.168.1.42
pedalboard-update install /data/update.raucb   # written to the slot not running
pedalboard-update reboot                       # start it, once
pedalboard-update status                       # slots, versions, last update
rm /data/update.raucb
```

and `pedalboard-update install-app /data/app.raucb` for an app update,
used at the next start of the app. A system installed by hand replaces any
app update, like one installed from Settings.

### Trial and rollback

A system update is written to the other slot while the pedalboard keeps
playing (about a minute), then tried once at the next reboot. If the
pedalboard UI keeps running for 30 seconds on it, it becomes the default.
If it does not (the system does not start, crashes, or the UI does not
come up within four minutes), the board restarts on the previous system
and `pedalboard-update status` reports the update failed. A power cut
during the install or the trial start leaves the previous system in place.
Switching off or restarting from the menu during the trial keeps the
update: the UI was running. The one-time start uses the firmware's tryboot flag
on the Pi (set by `rpi-tryboot`, an image package) and GRUB's `grubenv` on
x86_64.

### Signing key

Updates are checked with [RAUC](https://rauc.io): the board installs only
bundles signed with the key of the build that made its image. That key is
created on the first build in `os/keys` (or `PEDALBOARD_UPDATE_KEYS`):
keep it, outside of git. Images built with another key refuse its
updates; to accept several keys, put their certificates together in
`/etc/rauc/keyring.pem` at build time. `PEDALBOARD_OS_VERSION` sets the
version shown (default: `git describe`).

The release images are built by GitHub Actions
(`.github/workflows/build-release.yml`) with the key and certificate of the
repository secrets `OS_UPDATE_KEY` and `OS_UPDATE_CERT` (the contents of
`os/keys/key.pem` and `cert.pem`); without them the build stops rather
than sign with a new key. An image built locally with another key only
takes updates from GitHub after flashing a release image once.

A release whose system did not change builds the app alone. After a full
build, the workflow prunes the board's output (`os/prune-output.sh`: host
tools, staging and target trees and images stay, package build directories
keep only Buildroot's stamps) and caches it under the `OS_ID`, the hash of
`os/Makefile` (Buildroot's Rust) and of the app's recipe
(`package/pedalboard/pedalboard.mk`). The next release with the same key
restores it, dates the checked-out `os/` files (and Buildroot) back to
2000 so that Buildroot does not take them for changes newer than its stamps
(it would configure BusyBox and the kernel again, whose sources are pruned),
runs `make <board>-pedalboard-dirclean`, then `make <board>`:
the app, the root filesystem, post-build (version, `OS_ID`) and the images,
about 15 minutes instead of one hour or more. If that fails, the same job
builds everything. A cache unused for 7 days is gone, and the next release
builds everything again.

What an update does not change: the partitions, the Raspberry Pi
EEPROM bootloader, and on x86_64 GRUB and `grub.cfg` (on the EFI
partition). The Pi's boot partition, `config.txt` included, is part of
the slot.

## LV2 plugins

The image ships OpenRig FX, the in-house LV2 effects
([openrig-fx](https://github.com/Siryu6/openrig-fx)), with the app: a fresh
board has drives, modulations, delays and reverbs at once, and rigs that use
them work without the store. They are part of the app, not of the system:

- The release is pinned in `os/openrig-fx.lock` (version, SHA-256 of the
  archive per architecture). The app's package
  (`package/pedalboard/pedalboard.mk`) runs `os/openrig-fx.sh`, which
  downloads that archive (kept in Buildroot's download folder), checks it,
  and copies its bundles to `/usr/lib/pedalboard/lv2` with `bundled.json`,
  the list the app reads. No plugin is built by Buildroot.
- `app.raucb` carries them in `lv2/` beside the binary, so an app update
  brings the OpenRig FX of its release. Neither file counts in `OS_ID` (nor
  in the release workflow's cache key): a new OpenRig FX release is a
  one-line change of the lock file, shipped as an app update.
- The app finds them by itself, beside its binary (`lv2/`, an app update)
  or in `lib/pedalboard/lv2` of its prefix (`/usr/bin/pedalboard`); the UI
  launcher's `LV2_PATH` does not list them. The app on a desktop has none
  and gets them from the store.
- A newer copy installed by the store wins, an older one is ignored, then
  deleted once no update is on trial: the UI launcher sets
  `PEDALBOARD_UPDATE_SETTLED=1` when `pedalboard-update settled` says so
  (see [STORE.md](STORE.md), "Built in").

The NAM, cabinet (IR) and built-in blocks work out of the box too. The Store
page installs plugins of the OpenRig catalog into `/data/pedalboard/lv2`
(see [STORE.md](STORE.md)). Bundles copied there
by hand are found at the next start, or from the Store's refresh button. They must be built for the board (aarch64 on the Pi, x86_64
on the mini PC) against a glibc no newer than the image's; the simplest way
is to add their Buildroot package to the defconfig.

## Without the image

The app also runs on Raspberry Pi OS or any Linux: build it as in the README
and start JACK, then `pedalboard` from the desktop. For a full-screen start
without a desktop, build with `--features kms` and run it from a console
with `SLINT_BACKEND=linuxkms`; for real-time audio, use a `PREEMPT_RT`
kernel and give the user real-time limits (`@audio - rtprio 95`,
`@audio - memlock unlimited` in `/etc/security/limits.d/audio.conf`).

## Not done yet

- The x86_64 image is tested in QEMU, and by some community members on
  their own PCs. The Pi 5 image runs on a Pi 5 (8 GB) with a Scarlett 2i2
  at 128 x 2, HDMI display, Wi-Fi and Ethernet, A/B updates and their
  rollback.
- Installing an update from a USB stick: updates come over the network
  (⋮ → Updates) or with `pedalboard-update` over SSH. Writing a whole image
  to the card replaces the partition table, so `/data` is recreated empty:
  make a backup first.
- AMD graphics on x86_64 (needs the amdgpu firmware and driver; until then
  the UI shows through `simpledrm`, rendered on the CPU), `.local` names
  (mDNS) while both the remote control and Network MIDI are off.
- The remote control's hotspot is not tested on hardware yet (QEMU has no
  Wi-Fi).
