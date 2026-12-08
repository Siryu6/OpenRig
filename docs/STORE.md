# Plugin store

The Store page (Add block → STORE) installs LV2 plugins from the OpenRig
catalog: a signed index of free plugins, built for the board and checked
to load in OpenRig. It is built with the `store` feature (on by default).

## Charter

- **Free software only.** Every package in the catalog is under a free
  license, and its source is linked from the index.
- **Sideloading stays open.** Any LV2 bundle placed in `<data>/lv2` is
  loaded, whether or not it comes from the store. The store never touches a
  bundle it did not install.
- **No account, no tracking.** The device downloads the index and the
  archives over HTTPS from GitHub releases (post-quantum key exchange
  X25519MLKEM768 when the server offers it); it calls no API and sends
  nothing about the user.

## Where things are

`<data>` is `$PEDALBOARD_DATA_DIR`, else the platform data directory
(`~/.local/share/pedalboard` on Linux, `/data/pedalboard` on the OS image).

| Path | What |
|------|------|
| `<data>/lv2/<bundle>.lv2/` | Installed bundles; also where bundles are copied by hand |
| `<data>/lv2/<bundle>.lv2/.openrig.json` | Receipt of a store install: package, version, archive sha256, plugins |
| `<data>/store/catalog-v1.json`, `.minisig` | Last index accepted, with its signature |
| `<data>/store/cache/<sha256>.<format>` | Archives of the packages of the current index |
| `<data>/store/media/<id>.png` | Pictures of the entries |
| `<data>/store/trusted-keys.pub` | Extra public keys trusted for the index (one per line) |

`<data>/lv2` is loaded even when it is not in `LV2_PATH`; when `LV2_PATH`
already lists it (the OS image), it is not loaded twice. The plugins
shipped with the app (OpenRig FX on the OS image, see "Built in") are in
`lv2/` beside its binary or in `lib/pedalboard/lv2` of its prefix, listed by
`bundled.json`.

## The index

The index is `catalog-v1.json` with its minisign signature
`catalog-v1.json.minisig`, on the `catalog` release of
[openrig-catalog](https://github.com/Siryu6/openrig-catalog), where its
format is described. `OPENRIG_CATALOG_URL` points the app at another index
(then plain HTTP is allowed too, for local tests).

An index is accepted when:

- its signature is a prehashed minisign signature (`ED`) by a trusted key:
  the keys built into the app (`CATALOG_KEYS` in `src/store/verify.rs`) or
  those of `trusted-keys.pub`;
- its schema is 1, its names, bundle folders and archive roots are plain
  relative names;
- its `serial` is not lower than the serial of the index already accepted
  (an old index cannot be replayed).

An index past its `expires` date is still shown, but installs are refused
until a fresh one is downloaded. The index is downloaded when the page opens
and none is cached, or the cached one is stale or more than 6 hours old, and
from the refresh button.

## Statuses

| Status | When | Actions |
|--------|------|---------|
| Available | Not on the board | Install |
| Installed | Installed by the store, same version as the index | Add to the chain, Remove |
| Update | Installed by the store, another version | Update, Remove |
| Built in | Shipped with the app, at least as new as the index | Add to the chain |
| Update (built in) | Shipped with the app, the index has a newer version | Add to the chain, Update |
| On board / Installed by hand | The plugin URI is loaded but the bundle has no receipt (system plugin or copied by hand) | Add to the chain |
| Unavailable | No build for this architecture, or the plugin needs a host feature OpenRig lacks | — |

## Install

1. The archive for the board (`aarch64` or `x86_64`) is taken from the
   cache, else downloaded to a `.part` file and checked against the size and
   sha256 of the index.
2. It is unpacked (`tar.gz`, `tar.xz`, `tar.bz2`, `zip`, or a Debian package `.deb` when a
   project publishes nothing else: its `data.tar.gz` or `data.tar.xz`) into
   a staging folder of `<data>/lv2`: only regular files and folders under `<root>/<bundle>/` are
   kept; links, devices, absolute paths and `..` are refused, and so is a
   bundle over 512 MB.
3. The receipt is written, then the staging folder is renamed into place;
   an update moves the old bundle aside first and deletes it once the new one
   is in. A bundle folder that exists without a receipt is never replaced.
4. The plugins are scanned again: the new ones can be added at once, without
   restarting.

Every entry of the index sharing the bundle is installed together, and
listed in the receipt.

## Removal

Only bundles with a receipt can be removed. The bundle is renamed aside,
deleted, then the plugins are scanned again. Blocks already in the chain
keep running until the chain is rebuilt; presets using the plugin keep its
settings (by port symbol), and get them back when it is installed again.

The libraries of earlier scans are kept loaded until the app exits, so a
running block never loses its code.

## Pictures

An entry's picture comes from the plugin's own sources, with its credit and
license in the index. It is downloaded on first use, checked against the
sha256 of the index and kept in `<data>/store/media`, a few at a time, the
plugins already on the board first. Once downloaded, it also shows:

- on the Add effect page, for every plugin the catalog lists (even one
  installed by hand or by the system);
- in the rack, instead of the drawn block, when the picture is the gear's
  face (`block_face` in the index: a pedal, an amp). It is fitted in the
  block's cell, framed in the block's colour, and faded when bypassed.

## Search

The Store page keeps the entries holding every word of the search, in the
name, maker, family, subcategory, tags, inspiration and summary; case and
accents do not count (`pedalboard::ui::search`). The Add effect page
searches the installed plugins by the same catalog words, and with no match
offers *Search the store*: the Store page opens on all families with the
same text.

## Built in

On the OS image the app ships OpenRig FX (see [OS.md](OS.md), "LV2
plugins"): `src/plugins/bundled.rs`. Their entries show as *Built in*, never
with Remove: the app's copy cannot be removed, and rigs that use them work
without the store. When the index has a newer version, *Update* installs it
into `<data>/lv2` like any plugin, and it loads instead of the app's.

The same plugin may then be twice on the board; it is listed once, from the
newest copy:

1. lilv keeps the copy with the higher `lv2:minorVersion` /
   `lv2:microVersion`;
2. on a tie, the copy loaded first: the app's, unless the copy of
   `<data>/lv2` has a receipt of the same package with a newer version, or
   was copied there by hand (the owner's choice).

A store copy no newer than the app's is ignored, and kept while an update
is on trial: an app update rolled back to an app without built-in plugins
still finds it. At the next start of the app with no update on trial (the
OS launcher sets `PEDALBOARD_UPDATE_SETTLED=1`), it is deleted
(`bundled::remove_superseded`); copies by hand and newer copies stay. The
version a rig export records is the one in use (`store::version_in_use`).
On a desktop the app ships no plugins: nothing changes there.

## Plugins copied by hand

Copy the bundle into `<data>/lv2`, then press the refresh button of the
Store page: the folder is scanned again with the index (or restart the app).
These bundles show as *Installed by hand* when the catalog lists them.

## Tests

- `cargo test --features store --lib store`: index, signature, unpacking
  and install rules.
- `tests/store_test.rs`: end to end without network, with a throwaway key,
  a compiled test plugin, install, rescan, run and removal.
