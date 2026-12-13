# Rigs

A rig is a preset you can share: one `.openrig` file holding the chain
(blocks, parameters, splits, scenes, tempo) and the list of what it needs,
meaning the plugins and the model files with where each one comes from. On
another OpenRig, importing the rig installs what is missing and adds the
chain as a new preset.

The file format is described, versioned and validated by the
[`openrig-rig`](../crates/openrig-rig/README.md) crate. The app and the
community site both use that crate, and its README is the reference for
the format.

How to use rigs on the pedalboard is in the user guide:
[Rigs on openrig.eu](https://docs.openrig.eu/using/rigs/) and
[Rig files](https://docs.openrig.eu/using/rig-files/). This page covers how
they work.

## On openrig.eu

The Rigs panel has two tabs: **openrig.eu**, the community site, and
**This pedalboard** (export and import of files, see
[below](#rig-files-on-the-pedalboard)). Builds without the
`rigs-online` feature have no second tab.

- **Browse**: search (on-screen keyboard), sort (trending, new, top of
  the week, downloads), style chips and pages of 24 rigs with **Load
  more**. Each card shows the name, author, style, votes,
  downloads, and a STORE or TONE3000 badge when the rig needs them.
- **Rig detail**: description, scenes, versions and the rig's address on
  the site, with what it needs on the right (each item marked when this
  pedalboard already has it). **Install** downloads the `.openrig` file
  and runs it through the same import as a file (plan, store, TONE3000,
  new preset), with its progress and errors.
- **Link**: the account lives in **Settings → openrig.eu**, a card like
  the TONE3000 one, just above it; the account button of the tab opens
  it. **Link** shows a code and a QR code of `openrig.eu/link?code=…`
  (`verification_uri_complete`): the site asks to sign in or sign up if
  needed, then to approve. The card then shows **Signed in as @login**. The code
  expires after a few minutes; **Cancel** stops waiting. **Unlink** (then
  **Unlink** again to confirm) revokes the token on the site and deletes
  it here.
- When linked, **My favourites** lists your favourite rigs (tap one, then
  **Install**), and **Add to favourites** on a rig detail adds it (tap
  **Favourite** again to remove it). The detail asks the site whether
  the rig is a favourite (`favourited`); with a site that does not say,
  the marks come from the favourites list.
- **Publish preset** exports the current preset (MIDI CCs left out), asks
  for a style and a short description, and publishes it. If you already
  published a rig with that name (case and spaces aside, found in your
  own rigs on the site, `GET /me/rigs`, hidden ones included; or by a
  search kept to your rigs with a site that lacks it), it offers to
  publish a new version of it, with an optional changelog. The site's
  address of the rig is shown when done. The site takes rig files of
  512 KiB at most (`MAX_PUBLISH_BYTES`); a larger one is refused before
  upload. Items only this pedalboard has (`local` sources below)
  cannot be had by others, so they block publishing and are listed.

### My board (Linux)

The site keeps a page per board: what it is built from (computer, sound
card, screen, MIDI controllers…). The pedalboard can fill in the parts it
sees itself (`src/rigs/detect.rs`), read from sysfs and procfs only:

| Kind | Read from | Value | Label |
|---|---|---|---|
| `dt` | `/proc/device-tree/model` | the model (`Raspberry Pi 5 Model B Rev 1.0`) | |
| `dmi` | `/sys/class/dmi/id/sys_vendor`, `product_name` | vendor + product | `product_version` unless a placeholder |
| `usb` | `/sys/bus/usb/devices/*/idVendor`, `idProduct` | `1397:0508` | manufacturer + product strings |
| `alsa` | `/proc/asound/cards` | the card's short name | its long name |
| `edid` | `/sys/class/drm/*/edid` of connected outputs | `gsm:5b09` (PNP id + product code) | the monitor name |
| `dt` | enabled `/proc/device-tree` nodes named `*panel*` | their first `compatible` (`raspberrypi,7inch-dsi`) | |

Display panels have no EDID: the official Raspberry Pi Touch Display
(`raspberrypi,7inch-dsi`, overlay `vc4-kms-dsi-7inch`) and Touch Display 2
(`raspberrypi,dsi-7inch` or `raspberrypi,dsi-5inch`, overlays
`vc4-kms-dsi-ili9881-7inch` / `-5inch`) are read from the device tree the
overlay sets up, as any other DSI panel. A node under a disabled one does
not count.

Hubs and root hubs are left out, and so are the cards a part already
names (USB audio, HDMI audio, the Pi's own audio). The site matches these
identifiers to the parts of its hardware list and shows each part's
display name. An identifier it does not know shows raw on the board (the
label and the identifier) until the owner names it on the site
(**Register hardware** in the board settings, the report's `review_url`)
or a moderator does. Other systems find nothing and the section is hidden.

The site makes a board ("<login>'s board", renamed at will) when a
pedalboard is linked; linking is the user's go for the pedalboard to
keep that board in step on its own (`POST /api/v1/me/hardware`), with
no button:

- The hardware is read every 5 s and counts once three reads in a row
  agree (~10 s), so a hub's devices arriving one by one make one report.
- It is sent when linked and it differs, labels aside, from what was
  sent last, or when that was sent by another version of the app (an
  update reports once more). What was sent is kept in
  `<data>/board_hardware.json`: identifiers, time, board address, app
  version (missing in files from before: counted as changed) and the
  result line; deleted on unlink.
- A failure (no network, 429) is retried quietly after 1, 2, 4… minutes,
  up to an hour (at least 20 minutes after a 429); the card says "Not
  sent yet: trying again later". A 401 unlinks. Never a popup.

The card shows the last result line and when it was sent: how many
parts the site recognised and, with identifiers it does not know, "N
not named yet: name them on" the board settings address, otherwise the
board's address. An account without a board (`applied: false`, a site
before boards were made at link time) is told to add it on the site,
where the parts found are proposed.

### TONE3000 on the profile

With TONE3000 connected too, **Show my TONE3000 profile** puts a link to
`tone3000.com/<username>` on the openrig.eu profile (`PUT` /
`DELETE /api/v1/me/tone3000`); the switch starts from what the site says
(`GET /me`, `tone3000`). A site without these endpoints answers 404 and
the card says it does not support this yet.

The account is kept in `<data>/openrig.json`, readable by its owner only
(mode 0600 on Linux and macOS), and the token is never logged. A 401 from
the site (token revoked from the site) unlinks the pedalboard.

The site is `https://openrig.eu`, or `$OPENRIG_RIGS_URL` (for a local
server, `http://` is accepted; any other address must be `https://`). An
account linked to one site is not used with another.

Every call runs on a worker thread, with a 10 s connection and a 30 s
overall timeout: without network the tab says so and the pedalboard keeps
playing. Browsing needs no account; favourites and publishing do. The
site's API is described in the community site repository
(`docs/API.md`).

## Rig files on the pedalboard

Presets page → share button (next to Save) opens the Rigs panel.

- **Export** writes the current chain to `<data>/rigs/<name>.openrig`, and
  to a USB drive when one is mounted (**To USB**, to the first drive by
  name, at its top, or in its `OpenRig` folder on an ext4 drive; **Eject**
  next to it ejects that drive, on the OpenRig OS, before pulling it out). MIDI CCs learned by the
  blocks fit one controller setup, so they are left out unless the
  **MIDI CCs** toggle is on. The note under the title lists what only this
  pedalboard has (see below). **Author** sets, once, the name written in
  every rig you export; it is kept with the session (empty: anonymous).
  The rig also records how the rack draws each block (shape, family,
  colour name and hex), and the community site draws it with exactly
  those values.
- **Import** lists the `.openrig` files of `<data>/rigs` and of mounted
  USB drives (their top and their `OpenRig` folder), each with its file name and export date
  under the rig name (two rigs may share a name). Tap one to see what it
  needs:
  - **On board**: already here.
  - **Store**: a plugin the store installs.
  - **TONE3000**: a model downloaded with your TONE3000 account.
  - **Missing**: cannot be had here, so the preset is imported without it.

  **Install rig** installs and downloads what it can and keeps going when
  one item fails. It then saves the chain as a new preset, with the paths
  of this pedalboard, and loads it. Each item then shows whether it was
  installed or failed, and why. Blocks left without their model say so in
  the same message as the import summary.

  A TONE3000 model the import could not get (no account, download failed)
  stays referenced by the preset: exporting it again writes its TONE3000
  source, not `local`, until the model is downloaded or replaced.

`<data>` is `$PEDALBOARD_DATA_DIR`, else the platform data directory
(`~/.local/share/pedalboard` on Linux, `/data/pedalboard` on the OS
image).

USB drives are found where the system mounts them: `/media/*` on the
OpenRig OS (see [OS.md](OS.md#usb-drives)), `/media/<user>/*` and
`/run/media/<user>/*` on Linux desktops, `/Volumes/*` on macOS. On Windows,
copy files to `<data>/rigs` instead. `PEDALBOARD_MEDIA_DIR` replaces these
places: each of its subfolders is taken as a drive. The list follows the
drives plugged in and pulled out, without Refresh (the app looks every two
seconds). The Rigs panel and Settings → Backup always show the same drive
(the first one, by name), and a message about a drive (", and on
<drive>") loses that part once the drive is ejected or pulled out.

## Where blocks come from

When a rig is exported, each plugin and file is resolved to a source:

| Source | For | How it is found |
|--------|-----|-----------------|
| `builtin` | NAM, IR, Send/Return blocks | Built into OpenRig |
| `store` | LV2 plugins listed in the [store](STORE.md) catalog | Catalog package and plugin id. Installed by hand also counts if the catalog has it |
| `tone3000` | Models downloaded from TONE3000 | Tone and model ids, from the tone's `tone.json` (or the `[id]` in the file name for older downloads) |
| `local` | Anything else: sideloaded plugins, your own models and IRs | Only the name. The rig still imports, without that item |

Model paths are relative to the models directory. A file outside it is
left out of the rig, and the export note says so.

### Plugin states

LV2 plugins that keep settings in their state (see
[FEATURES.md](FEATURES.md), "LV2 plugin state") take it along in
`chain.states`. A state travels only when another pedalboard can restore
it as it is: every file it names is a file of a plugin bundle (`lv2/`) or a
model the same block also loads as a file parameter, and so travels in the
manifest. A state naming a file the plugin made itself
(`lv2-state/files/`) or a file outside the data directory stays home: the
export note names the plugin ("saved settings of … not shared"), and the
block imports with its controls and files only. A state is at most 64 KiB
in a rig.

On import the crate refuses a rig whose state names a file outside
`lv2/` and `models/`, a relative IRI or a path written as text (see the
crate README). The state is still read by the plugin's own code, like any
preset of that plugin: that is a plugin installed from the signed store,
the same trust as running it.

## Safety

Importing never runs anything from the file, whether it comes from a
drive or from openrig.eu. The rig is size-checked
(1 MiB at most, the format's `MAX_RIG_BYTES`, whether read from a drive or
downloaded; publishing is stricter, 512 KiB, see above) and validated by the crate before anything is installed.
Paths must be plain relative paths (no `..`, no absolute or drive paths,
no control characters). Downloads go where the app decides, not where the
rig says. Plugins come only from the signed store catalog, and models only
from TONE3000.
