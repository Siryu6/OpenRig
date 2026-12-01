//! What this pedalboard is built with, as openrig.eu can recognise it: the
//! identifiers of its hardware (USB devices, the device-tree or DMI model,
//! ALSA cards, screens' EDID, display panels the device tree describes),
//! read from sysfs and procfs. The site maps them to the parts of its
//! community hardware list (`POST /api/v1/me/hardware`, see `docs/RIGS.md`).
//!
//! Nothing here sends anything: once the pedalboard is linked, the app
//! sends the identifiers on its own when they change or when the app
//! version does. The identifiers last sent are kept in
//! `<data>/board_hardware.json`. Linux only; elsewhere [`scan`] finds
//! nothing.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

/// Longest label sent, in characters (the site's limit)
pub const LABEL_MAX: usize = 120;
/// Most identifiers sent at once (the site's limit)
pub const IDS_MAX: usize = 64;

/// USB vendor of the Linux root hubs
const ROOT_HUB_VENDOR: &str = "1d6b";
/// USB class of hubs
const HUB_CLASS: &str = "09";

/// One thing the pedalboard can read of a part of itself
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareId {
    /// `usb`, `dt` (device-tree model or display panel), `dmi`, `alsa` or
    /// `edid`
    pub kind: String,
    /// The identifier, as the site matches it
    pub value: String,
    /// What the device calls it, for people (moderators naming it)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

impl HardwareId {
    pub fn new(kind: &str, value: &str, label: &str) -> Self {
        Self {
            kind: kind.to_string(),
            value: value.trim().to_string(),
            label: label.trim().chars().take(LABEL_MAX).collect(),
        }
    }

    /// What tells two identifiers apart (the label does not)
    fn key(&self) -> (&str, &str) {
        (&self.kind, &self.value)
    }
}

/// Whether this system can read its hardware
pub fn supported() -> bool {
    cfg!(target_os = "linux")
}

/// The hardware of this pedalboard, sorted, without duplicates
pub fn scan() -> Vec<HardwareId> {
    if !supported() {
        return Vec::new();
    }
    scan_in(Path::new("/"))
}

/// The hardware under `root` (`/`, or a copy of sysfs/procfs in tests)
pub fn scan_in(root: &Path) -> Vec<HardwareId> {
    let mut ids = Vec::new();
    ids.extend(device_tree(root));
    ids.extend(dmi(root));
    ids.extend(usb(root));
    ids.extend(alsa(root));
    ids.extend(screens(root));
    ids.extend(panels(root));
    normalise(ids)
}

/// Sorted by kind and value, one of each, at most [`IDS_MAX`]
fn normalise(mut ids: Vec<HardwareId>) -> Vec<HardwareId> {
    ids.retain(|id| !id.value.is_empty());
    ids.sort_by(|a, b| a.key().cmp(&b.key()));
    ids.dedup_by(|a, b| a.key() == b.key());
    ids.truncate(IDS_MAX);
    ids
}

/// A file's text, trimmed, "" if it cannot be read
fn read(path: &Path) -> String {
    std::fs::read(path)
        .map(|bytes| {
            String::from_utf8_lossy(&bytes)
                .trim_matches(|c: char| c == '\0' || c.is_whitespace())
                .to_string()
        })
        .unwrap_or_default()
}

/// The board model of a device-tree system (a Raspberry Pi)
fn device_tree(root: &Path) -> Option<HardwareId> {
    let model = read(&root.join("proc/device-tree/model"));
    (!model.is_empty()).then(|| HardwareId::new("dt", &model, &model))
}

/// Deepest device-tree node looked at (panels sit 1 to 3 levels down)
const DT_DEPTH: usize = 6;

/// Display panels the device tree describes, which have no EDID: the
/// official Raspberry Pi Touch Display (`raspberrypi,7inch-dsi`, set by the
/// `vc4-kms-dsi-7inch` overlay) and Touch Display 2
/// (`raspberrypi,dsi-7inch` or `raspberrypi,dsi-5inch`, set by
/// `vc4-kms-dsi-ili9881-7inch` / `-5inch`), and other DSI panels. A panel is
/// an enabled node whose name holds `panel` (`panel_disp@1`,
/// `dsi_panel@0`); its value is its first, most precise, compatible string.
fn panels(root: &Path) -> Vec<HardwareId> {
    let mut out = Vec::new();
    find_panels(&root.join("proc/device-tree"), 0, &mut out);
    out
}

fn find_panels(dir: &Path, depth: usize, out: &mut Vec<HardwareId>) {
    if depth > DT_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        // Nodes are directories, properties files; no symlink is followed
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let node = entry.path();
        if !enabled(&read(&node.join("status"))) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let base = name.split('@').next().unwrap_or_default();
        if base.contains("panel") {
            let compatible = read(&node.join("compatible"));
            if let Some(first) = compatible
                .split('\0')
                .map(str::trim)
                .find(|c| !c.is_empty())
            {
                out.push(HardwareId::new("dt", first, first));
            }
        }
        find_panels(&node, depth + 1, out);
    }
}

/// A device-tree `status`: absent, `okay` or `ok` is enabled
fn enabled(status: &str) -> bool {
    matches!(status, "" | "okay" | "ok")
}

/// Firmware placeholders that name no machine
fn placeholder(text: &str) -> bool {
    let t = text.trim().to_ascii_lowercase();
    t.is_empty()
        || [
            "to be filled by o.e.m.",
            "system product name",
            "system manufacturer",
            "default string",
            "not applicable",
            "none",
            "o.e.m.",
            "oem",
        ]
        .contains(&t.as_str())
}

/// The maker and model of a PC: `sys_vendor product_name`, labelled with
/// the product version when it says more (Lenovo puts the model name
/// there)
fn dmi(root: &Path) -> Option<HardwareId> {
    let dir = root.join("sys/class/dmi/id");
    let vendor = read(&dir.join("sys_vendor"));
    let product = read(&dir.join("product_name"));
    dmi_id(&vendor, &product, &read(&dir.join("product_version")))
}

fn dmi_id(vendor: &str, product: &str, version: &str) -> Option<HardwareId> {
    if placeholder(vendor) || placeholder(product) {
        return None;
    }
    let value = format!("{vendor} {product}");
    let label = if placeholder(version) || version.chars().all(|c| c.is_ascii_digit() || c == '.') {
        value.clone()
    } else {
        format!("{vendor} {version}")
    };
    Some(HardwareId::new("dmi", &value, &label))
}

/// USB devices but hubs: `vendor:product` in lower-case hex, labelled with
/// their manufacturer and product strings
fn usb(root: &Path) -> Vec<HardwareId> {
    let Ok(entries) = std::fs::read_dir(root.join("sys/bus/usb/devices")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        // Interfaces ("1-1:1.0") repeat their device
        if name.contains(':') {
            continue;
        }
        let dir = entry.path();
        let field = |f: &str| read(&dir.join(f));
        if let Some(id) = usb_id(
            &field("idVendor"),
            &field("idProduct"),
            &field("bDeviceClass"),
            &field("manufacturer"),
            &field("product"),
        ) {
            out.push(id);
        }
    }
    out
}

fn usb_id(
    vendor: &str,
    product: &str,
    class: &str,
    manufacturer: &str,
    name: &str,
) -> Option<HardwareId> {
    let hex = |s: &str| s.len() == 4 && s.chars().all(|c| c.is_ascii_hexdigit());
    let (vendor, product) = (vendor.to_ascii_lowercase(), product.to_ascii_lowercase());
    if !hex(&vendor) || !hex(&product) || vendor == ROOT_HUB_VENDOR || class == HUB_CLASS {
        return None;
    }
    let label = if name.is_empty() {
        manufacturer.to_string()
    } else if manufacturer.is_empty()
        || name
            .to_ascii_lowercase()
            .starts_with(&manufacturer.to_ascii_lowercase())
    {
        name.to_string()
    } else {
        format!("{manufacturer} {name}")
    };
    Some(HardwareId::new(
        "usb",
        &format!("{vendor}:{product}"),
        &label,
    ))
}

/// ALSA drivers left out: USB sound cards (their USB id says more) and
/// the Raspberry Pi's built-in outputs, on every Pi whatever it is built
/// with
const ALSA_SKIPPED: &[&str] = &["USB-Audio", "vc4-hdmi"];

/// The Pi's own audio driver names its cards by output, cut to 15
/// characters: `bcm2835_alsa`, `bcm2835_hdmi`, `bcm2835_headpho`
const ALSA_SKIPPED_PREFIX: &str = "bcm2835";

fn alsa_skipped(driver: &str) -> bool {
    ALSA_SKIPPED.contains(&driver) || driver.starts_with(ALSA_SKIPPED_PREFIX)
}

/// Sound cards that are not USB: audio HATs, a PC's own sound
fn alsa(root: &Path) -> Vec<HardwareId> {
    parse_asound_cards(&read(&root.join("proc/asound/cards")))
}

/// `/proc/asound/cards`: two lines a card,
/// ` 1 [U192k          ]: USB-Audio - UMC204HD 192k` then its long name.
/// The value is the short name after the driver, the label the long name
/// without its bus address.
pub fn parse_asound_cards(text: &str) -> Vec<HardwareId> {
    let mut out = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((_, rest)) = line.split_once("]:") else {
            continue;
        };
        let long = lines
            .next_if(|l| !l.contains("]:"))
            .map(|l| l.trim().to_string())
            .unwrap_or_default();
        let (driver, name) = rest.split_once(" - ").unwrap_or((rest, ""));
        let (driver, name) = (driver.trim(), name.trim());
        if name.is_empty() || alsa_skipped(driver) {
            continue;
        }
        let label = long
            .split(" at ")
            .next()
            .filter(|l| !l.is_empty())
            .unwrap_or(name);
        out.push(HardwareId::new("alsa", name, label));
    }
    out
}

/// Connected screens: the maker and product code of their EDID
fn screens(root: &Path) -> Vec<HardwareId> {
    let Ok(entries) = std::fs::read_dir(root.join("sys/class/drm")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let dir: PathBuf = entry.path();
        if read(&dir.join("status")) != "connected" {
            continue;
        }
        if let Ok(edid) = std::fs::read(dir.join("edid")) {
            out.extend(parse_edid(&edid));
        }
    }
    out
}

/// `PNP:product` of an EDID (`gsm:5b09`), labelled with the monitor name
/// it holds
pub fn parse_edid(edid: &[u8]) -> Option<HardwareId> {
    const HEADER: [u8; 8] = [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0];
    if edid.get(..8)? != HEADER || edid.len() < 128 {
        return None;
    }
    let maker = u16::from_be_bytes([*edid.get(8)?, *edid.get(9)?]);
    let letter = |shift: u16| -> Option<char> {
        let n = ((maker >> shift) & 0x1f) as u8;
        (1..=26).contains(&n).then(|| char::from(b'a' + n - 1))
    };
    let pnp: String = [letter(10)?, letter(5)?, letter(0)?].iter().collect();
    let product = u16::from_le_bytes([*edid.get(10)?, *edid.get(11)?]);
    // The monitor name: a display descriptor tagged 0xfc
    let name = [54usize, 72, 90, 108]
        .iter()
        .filter_map(|&at| edid.get(at..at + 18))
        .find(|d| d[0] == 0 && d[1] == 0 && d[3] == 0xfc)
        .map(|d| {
            String::from_utf8_lossy(&d[5..])
                .split('\n')
                .next()
                .unwrap_or_default()
                .trim()
                .to_string()
        })
        .unwrap_or_default();
    let label = if name.is_empty() {
        pnp.to_ascii_uppercase()
    } else {
        format!("{} {name}", pnp.to_ascii_uppercase())
    };
    Some(HardwareId::new(
        "edid",
        &format!("{pnp}:{product:04x}"),
        &label,
    ))
}

/// What was sent last, in `<data>/board_hardware.json`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pushed {
    pub ids: Vec<HardwareId>,
    /// Unix seconds
    pub at: u64,
    /// The board on the site ("" when the account had none yet)
    pub board_url: String,
    /// The app that sent it ("" in files from before: an update reports
    /// once more)
    pub app_version: String,
    /// What the site made of it, as shown
    pub result: String,
}

impl Pushed {
    /// The hardware found now must be sent: it differs from what was sent,
    /// or another version of the app sent it (its readers may differ)
    pub fn outdated(sent: Option<&Self>, now: &[HardwareId]) -> bool {
        match sent {
            None => true,
            Some(sent) => {
                sent.app_version != env!("CARGO_PKG_VERSION")
                    || !Changes::between(&sent.ids, now).is_empty()
            }
        }
    }

    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("board_hardware.json")
    }

    /// The last report, or none (never sent, or unreadable: sending again
    /// is harmless)
    pub fn load(data_dir: &Path) -> Option<Self> {
        let path = Self::path(data_dir);
        match crate::persist::load_json(&path) {
            Ok(pushed) => pushed,
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "Board hardware state not read");
                None
            }
        }
    }

    pub fn save(&self, data_dir: &Path) -> Result<()> {
        crate::persist::save_json(&Self::path(data_dir), self)
    }

    /// Forget it (unlinked: another account may have another board)
    pub fn delete(data_dir: &Path) {
        if let Err(e) = std::fs::remove_file(Self::path(data_dir)) {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(error = %e, "Board hardware state not removed");
            }
        }
    }
}

/// What differs between the hardware sent last and the hardware now
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Changes {
    pub added: Vec<HardwareId>,
    pub removed: Vec<HardwareId>,
}

impl Changes {
    pub fn between(sent: &[HardwareId], now: &[HardwareId]) -> Self {
        let keys = |ids: &[HardwareId]| -> BTreeSet<(String, String)> {
            ids.iter()
                .map(|i| (i.kind.clone(), i.value.clone()))
                .collect()
        };
        let (was, is) = (keys(sent), keys(now));
        Self {
            added: now
                .iter()
                .filter(|i| !was.contains(&(i.kind.clone(), i.value.clone())))
                .cloned()
                .collect(),
            removed: sent
                .iter()
                .filter(|i| !is.contains(&(i.kind.clone(), i.value.clone())))
                .cloned()
                .collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }

    /// "UMC204HD 192k and 1 more new, 1 gone"
    pub fn summary(&self) -> String {
        let name = |id: &HardwareId| {
            if id.label.is_empty() {
                id.value.clone()
            } else {
                id.label.clone()
            }
        };
        let mut parts = Vec::new();
        match self.added.as_slice() {
            [] => {}
            [one] => parts.push(format!("{} new", name(one))),
            [first, rest @ ..] => {
                parts.push(format!("{} and {} more new", name(first), rest.len()))
            }
        }
        match self.removed.as_slice() {
            [] => {}
            [one] => parts.push(format!("{} gone", name(one))),
            many => parts.push(format!("{} gone", many.len())),
        }
        parts.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, text: &[u8]) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pb-detect-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A 128-byte EDID: GSM (LG), product 0x5b09, named "LG ULTRAWIDE"
    fn lg_edid() -> Vec<u8> {
        let mut e = vec![0u8; 128];
        e[..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
        // G=7 S=19 M=13: 0 00111 10011 01101
        let maker: u16 = (7 << 10) | (19 << 5) | 13;
        e[8..10].copy_from_slice(&maker.to_be_bytes());
        e[10..12].copy_from_slice(&0x5b09u16.to_le_bytes());
        let mut name = [
            0u8, 0, 0, 0xfc, 0, b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ',
            b' ', b' ',
        ];
        let text = b"LG ULTRAWIDE\n";
        name[5..5 + text.len()].copy_from_slice(text);
        e[72..90].copy_from_slice(&name);
        e
    }

    #[test]
    fn reads_a_pi_with_a_usb_interface_and_a_screen() {
        let root = temp("pi");
        write(
            &root,
            "proc/device-tree/model",
            b"Raspberry Pi 5 Model B Rev 1.0\0",
        );
        // A root hub, a hub, the interface, one of its interfaces
        for (dir, vendor, product, class) in [
            ("usb1", "1d6b", "0002", "09"),
            ("1-1", "2109", "3431", "09"),
            ("1-1.2", "1397", "0508", "EF"),
        ] {
            write(
                &root,
                &format!("sys/bus/usb/devices/{dir}/idVendor"),
                vendor.as_bytes(),
            );
            write(
                &root,
                &format!("sys/bus/usb/devices/{dir}/idProduct"),
                product.as_bytes(),
            );
            write(
                &root,
                &format!("sys/bus/usb/devices/{dir}/bDeviceClass"),
                class.as_bytes(),
            );
        }
        write(
            &root,
            "sys/bus/usb/devices/1-1.2/manufacturer",
            b"BEHRINGER\n",
        );
        write(
            &root,
            "sys/bus/usb/devices/1-1.2/product",
            b"UMC204HD 192k\n",
        );
        write(&root, "sys/bus/usb/devices/1-1.2:1.0/idVendor", b"1397");
        write(
            &root,
            "proc/asound/cards",
            b" 0 [vc4hdmi0      ]: vc4-hdmi - vc4-hdmi-0\n                      vc4-hdmi-0\n 1 [U192k          ]: USB-Audio - UMC204HD 192k\n                      BEHRINGER UMC204HD 192k at usb-xhci-hcd.1-2, high speed\n",
        );
        write(&root, "sys/class/drm/card1-HDMI-A-1/status", b"connected\n");
        write(&root, "sys/class/drm/card1-HDMI-A-1/edid", &lg_edid());
        write(
            &root,
            "sys/class/drm/card1-HDMI-A-2/status",
            b"disconnected\n",
        );
        write(&root, "sys/class/drm/card1-HDMI-A-2/edid", b"");

        let ids = scan_in(&root);
        let short: Vec<(&str, &str, &str)> = ids
            .iter()
            .map(|i| (i.kind.as_str(), i.value.as_str(), i.label.as_str()))
            .collect();
        assert_eq!(
            short,
            vec![
                (
                    "dt",
                    "Raspberry Pi 5 Model B Rev 1.0",
                    "Raspberry Pi 5 Model B Rev 1.0"
                ),
                ("edid", "gsm:5b09", "GSM LG ULTRAWIDE"),
                ("usb", "1397:0508", "BEHRINGER UMC204HD 192k"),
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_a_pc_and_its_sound_hats() {
        let root = temp("pc");
        write(&root, "sys/class/dmi/id/sys_vendor", b"LENOVO\n");
        write(&root, "sys/class/dmi/id/product_name", b"10MQS0X900\n");
        write(
            &root,
            "sys/class/dmi/id/product_version",
            b"ThinkCentre M720q\n",
        );
        write(
            &root,
            "proc/asound/cards",
            b" 0 [PCH            ]: HDA-Intel - HDA Intel PCH\n                      HDA Intel PCH at 0xa1238000 irq 135\n",
        );
        let ids = scan_in(&root);
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[0].kind, "alsa");
        assert_eq!(ids[0].value, "HDA Intel PCH");
        assert_eq!(ids[1].value, "LENOVO 10MQS0X900");
        assert_eq!(ids[1].label, "LENOVO ThinkCentre M720q");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_the_official_touch_displays() {
        // Touch Display: a panel at the root, behind a bridge
        let root = temp("td1");
        write(
            &root,
            "proc/device-tree/model",
            b"Raspberry Pi 4 Model B Rev 1.5\0",
        );
        write(
            &root,
            "proc/device-tree/panel_disp@1/compatible",
            b"raspberrypi,7inch-dsi\0simple-panel\0",
        );
        write(&root, "proc/device-tree/panel_disp@1/reg", &[0, 0, 0, 1]);
        write(
            &root,
            "proc/device-tree/reg_bridge@1/compatible",
            b"regulator-fixed\0",
        );
        let values: Vec<String> = scan_in(&root).into_iter().map(|i| i.value).collect();
        assert_eq!(
            values,
            vec!["Raspberry Pi 4 Model B Rev 1.5", "raspberrypi,7inch-dsi"]
        );
        let _ = std::fs::remove_dir_all(&root);

        // Touch Display 2: a panel under the enabled DSI host; the other
        // host is disabled, and so is what it holds
        let root = temp("td2");
        write(
            &root,
            "proc/device-tree/soc@107c000000/dsi@7c500000/status",
            b"okay\0",
        );
        write(
            &root,
            "proc/device-tree/soc@107c000000/dsi@7c500000/dsi_panel@0/compatible",
            b"raspberrypi,dsi-7inch\0",
        );
        write(
            &root,
            "proc/device-tree/soc@107c000000/dsi@7c400000/status",
            b"disabled\0",
        );
        write(
            &root,
            "proc/device-tree/soc@107c000000/dsi@7c400000/dsi_panel@0/compatible",
            b"raspberrypi,dsi-5inch\0",
        );
        write(
            &root,
            "proc/device-tree/soc@107c000000/dsi@7c500000/dsi_panel@0/port/endpoint/remote-endpoint",
            &[0, 0, 0, 9],
        );
        let ids = scan_in(&root);
        assert_eq!(ids.len(), 1);
        assert_eq!(
            (ids[0].kind.as_str(), ids[0].value.as_str()),
            ("dt", "raspberrypi,dsi-7inch")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_device_tree_no_panel() {
        let root = temp("nodt");
        assert!(panels(&root).is_empty());
        write(&root, "proc/device-tree/panel@0/status", b"disabled\0");
        write(
            &root,
            "proc/device-tree/panel@0/compatible",
            b"some,panel\0",
        );
        write(&root, "proc/device-tree/panel@1/compatible", b"");
        assert!(panels(&root).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn firmware_placeholders_name_nothing() {
        assert!(dmi_id("To Be Filled By O.E.M.", "To Be Filled By O.E.M.", "").is_none());
        assert!(dmi_id("Intel", "", "").is_none());
        let id = dmi_id("Intel(R) Client Systems", "NUC8i5BEH", "J72693-306").unwrap();
        assert_eq!(id.label, "Intel(R) Client Systems J72693-306");
        assert_eq!(dmi_id("ASUS", "PN41", "1.0").unwrap().label, "ASUS PN41");
    }

    #[test]
    fn audio_hats_are_kept_usb_cards_and_pi_outputs_left_to_usb() {
        let cards = parse_asound_cards(
            " 0 [sndrpihifiberry]: RPi-simple - snd_rpi_hifiberry_dacplusadcpro\n                      snd_rpi_hifiberry_dacplusadcpro\n 1 [Headphones     ]: bcm2835_alsa - bcm2835 Headphones\n                      bcm2835 Headphones\n 2 [Headphones_1   ]: bcm2835_headpho - bcm2835 Headphones\n                      bcm2835 Headphones\n 3 [b1             ]: bcm2835_hdmi - bcm2835 HDMI 1\n                      bcm2835 HDMI 1\n",
        );
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].value, "snd_rpi_hifiberry_dacplusadcpro");
    }

    #[test]
    fn usb_labels_do_not_repeat_the_maker() {
        let id = usb_id("1235", "8219", "00", "Focusrite", "Scarlett 2i2 4th Gen").unwrap();
        assert_eq!(id.label, "Focusrite Scarlett 2i2 4th Gen");
        let id = usb_id("0499", "1509", "00", "Yamaha", "Yamaha UX16").unwrap();
        assert_eq!(id.label, "Yamaha UX16");
        assert_eq!(
            usb_id("ABCD", "00EF", "00", "", "").unwrap().value,
            "abcd:00ef"
        );
        assert!(usb_id("1d6b", "0003", "09", "Linux", "xHCI Host Controller").is_none());
        assert!(usb_id("zz", "0003", "00", "", "").is_none());
    }

    #[test]
    fn bad_edids_are_ignored() {
        assert!(parse_edid(&[]).is_none());
        assert!(parse_edid(&[0; 128]).is_none());
        let mut short = lg_edid();
        short.truncate(64);
        assert!(parse_edid(&short).is_none());
    }

    #[test]
    fn changes_ignore_labels_and_order() {
        let a = HardwareId::new("usb", "1397:0508", "UMC");
        let b = HardwareId::new("dt", "Raspberry Pi 5", "");
        let c = HardwareId::new("usb", "0499:1509", "Yamaha UX16");
        let relabelled = HardwareId::new("usb", "1397:0508", "BEHRINGER UMC");
        assert!(Changes::between(&[a.clone(), b.clone()], &[b.clone(), relabelled]).is_empty());
        let changes = Changes::between(&[a.clone(), b.clone()], &[b.clone(), c.clone()]);
        assert_eq!(changes.added, vec![c]);
        assert_eq!(changes.removed, vec![a]);
        assert_eq!(changes.summary(), "Yamaha UX16 new, UMC gone");
        assert_eq!(Changes::between(&[], &[b]).summary(), "Raspberry Pi 5 new");
    }

    #[test]
    fn the_last_report_is_saved_and_forgotten() {
        let dir = temp("pushed");
        assert!(Pushed::load(&dir).is_none());
        let pushed = Pushed {
            ids: vec![HardwareId::new("usb", "1397:0508", "UMC")],
            at: 1,
            board_url: "https://openrig.eu/u/marta".into(),
            app_version: "0.20.0".into(),
            result: "Board updated: 1 part recognised.".into(),
        };
        pushed.save(&dir).unwrap();
        assert_eq!(Pushed::load(&dir), Some(pushed));
        Pushed::delete(&dir);
        assert!(Pushed::load(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_update_or_new_hardware_sends_again() {
        let ids = vec![HardwareId::new("usb", "1397:0508", "UMC204HD")];
        let sent = Pushed {
            ids: ids.clone(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            ..Pushed::default()
        };
        assert!(Pushed::outdated(None, &ids));
        assert!(!Pushed::outdated(Some(&sent), &ids));
        let relabelled = vec![HardwareId::new("usb", "1397:0508", "other label")];
        assert!(!Pushed::outdated(Some(&sent), &relabelled));
        assert!(Pushed::outdated(Some(&sent), &[]));
        let older: Pushed =
            serde_json::from_str(r#"{"ids": [{"kind": "usb", "value": "1397:0508"}], "at": 1}"#)
                .unwrap();
        assert!(Pushed::outdated(Some(&older), &ids));
    }
}
