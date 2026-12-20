# Backup and restore

A backup is one file that holds your presets, setlists, rigs, loops and
settings. Use it to move your sounds to a new SD card, to another OpenRig,
or to go back after a mistake.

## Using it

How to back up, restore and undo, on the pedalboard and from the remote
control, is in the user guide:
[Backup and restore](https://docs.openrig.eu/setup/backup/). What matters
for the code:

- The panel writes `openrig-backup-<date>-<time>.tar.gz` to the write
  folder of the drive shown (the top, or its `OpenRig` folder on ext4, see
  [OS.md](OS.md#usb-drives)), and lists backups from both places. With no
  drive, it goes to `<data>/backups`, where the last 3 are kept. **Eject**
  goes through the OS drives helper.
- Without "Include models and plugins", the backup lists the store plugins
  and TONE3000 models in use, and **Download** fetches them after a
  restore. Models of your own and hand-copied plugins only survive in a
  full backup.
- **Restore and restart** stages the archive; the app swaps the data at its
  next start, before it loads anything. **Undo restore** is one step:
  undoing again brings the restore back.
- The remote control serves `GET /api/backup` (`?full=true` for models and
  plugins) and takes `POST /api/restore` with the file as the body, for
  signed-in users only. The file is built in memory: 512 MiB at most each
  way.

## What is in a backup

| Part | Files in `<data>` | In a backup |
|---|---|---|
| Settings | `session.json`, `routing.json`, `eq-profiles.json`, `hardware.json`, `network-midi.json`, `param-layout.json`, `favorite-blocks.json` | Always |
| Presets | `presets/`, `block-presets/` (block settings), `lv2-state/` (files that saved plugin states name) | Always |
| Setlists | `scenes/` | Always |
| Rigs | `rigs/` | Always |
| Loops | `loops/` | Always |
| Models | `models/` (NAM models, IRs, TONE3000 downloads) | With "Include models and plugins" |
| Plugins | `lv2/` (store and hand-copied LV2 bundles) | With "Include models and plugins" |

Never in a backup:

- Passwords and accounts: `remote.json` (remote control password),
  `tone3000.json` (TONE3000 sign-in), `openrig.json` (openrig.eu link).
  Sign in again after a restore on another pedal.
- Wi-Fi networks and their keys (kept by the OS, outside `<data>`).
- Caches: `store/` and `update/`.
- `lv2-state/scratch/`: what running plugins are making, removed at start.

A restore never touches these files either: they stay as they are.

## Archive format

A gzip-compressed tar file. Its first entry is `openrig-backup.json`, the
manifest:

| Field | What |
|---|---|
| `format` | Version of the layout (1). A newer one is refused |
| `app_version` | OpenRig version that wrote it |
| `created` | Date, RFC 3339 in UTC |
| `arch` | CPU of the pedal (`aarch64`, `x86_64`) |
| `parts` | Parts held (`settings`, `presets`, `setlists`, `rigs`, `loops`, `models`, `plugins`) |
| `files`, `bytes` | Every file, relative to `<data>`, and their total size |
| `store_plugins` | Store packages in use: package, version, bundle |
| `tone3000_models` | TONE3000 models in use: path, tone id, model id, name |
| `local_plugins`, `local_models` | What cannot be downloaded again |

The other entries are the files, with paths relative to `<data>`.

## Safety

Every archive is checked in full before anything changes:

- The manifest must come first, with a known format.
- Paths must be plain relative paths (no `..`, no absolute paths), inside
  a part the manifest names. Excluded files (passwords, accounts) are
  refused.
- Files and parts this version does not know, added by a newer OpenRig
  (a new settings file or folder), are left out with a warning in the log
  and the rest is restored. Their paths must still be safe.
- Only regular files and folders: links and devices are refused.
- Every file must be in the manifest, once, and every file of the manifest
  must be in the archive.
- Caps: 200,000 files, 4 GiB per file, 64 GiB in total, 8 MiB of manifest.
- Plugins built for another CPU (a Pi 5 backup on an x86 pedal) are left
  out; the confirm screen says so.

The restore is atomic:

1. The archive is unpacked into `<data>/.restore/staging`, then renamed to
   `pending` once it is complete.
2. At the next start, before the session loads, each part to replace is
   moved to `<data>/.restore/undo.next`, then the restored part is moved
   in. Moves are renames in the same file system: no copy.
3. A power cut at any step is safe: the next start finishes the swap.
4. `undo.next` becomes `undo`, the one-step undo. It replaces the previous
   undo.

A damaged or refused archive changes nothing; the panel shows why.

## On a computer

The same panel works in the desktop app. `<data>` is
`$PEDALBOARD_DATA_DIR`, else `~/.local/share/pedalboard` on Linux.
USB drives are found as for rigs (see [RIGS.md](RIGS.md)).
`PEDALBOARD_MEDIA_DIR` names a folder whose subfolders are taken as USB
drives, to test without one.

After a restore the desktop app starts itself again. On the OS image the
launcher does it.
