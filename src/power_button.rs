//! The computer's power button: a short press switches the pedalboard off
//! like Menu ⋮ → Power off, so the session is saved first.
//!
//! The kernel reports it as an input device sending `KEY_POWER`: the ACPI
//! buttons of a PC (`LNXPWRBN`, `PNP0C0C`) and the Raspberry Pi 5's button
//! (`gpio-keys`). Nothing else on the OS image listens to it (no acpid, no
//! logind), and reading an input device does not take its events from
//! anyone else. The devices are found once, at the start, from what they
//! declare in sysfs; only presses are told (not releases nor repeats).

use std::io::Read;
use std::path::{Path, PathBuf};

/// `KEY_POWER` in `linux/input-event-codes.h`
const KEY_POWER: usize = 116;
/// `EV_KEY`
const EV_KEY: u16 = 1;
/// Pressed (0 is released, 2 is a repeat)
const PRESSED: i32 = 1;

/// Size of a `struct input_event`: a `timeval` (two `long`), then type,
/// code (`u16`) and value (`i32`)
const EVENT_SIZE: usize = 2 * std::mem::size_of::<std::ffi::c_long>() + 8;

/// Whether a `capabilities/key` bitmap from sysfs has `KEY_POWER`: words in
/// hex, the highest first, each as wide as a `long`
pub fn has_power_key(caps: &str) -> bool {
    let bits = 8 * std::mem::size_of::<std::ffi::c_long>();
    let word = caps.split_whitespace().rev().nth(KEY_POWER / bits);
    word.and_then(|w| u64::from_str_radix(w, 16).ok())
        .is_some_and(|w| w >> (KEY_POWER % bits) & 1 == 1)
}

/// Whether one `struct input_event` is a press of the power key
pub fn is_power_press(event: &[u8]) -> bool {
    let Some(tail) = event
        .len()
        .checked_sub(8)
        .and_then(|start| event.get(start..))
    else {
        return false;
    };
    let u16_at = |i: usize| {
        tail.get(i..i + 2)
            .and_then(|b| b.try_into().ok())
            .map(u16::from_ne_bytes)
    };
    let value = tail
        .get(4..8)
        .and_then(|b| b.try_into().ok())
        .map(i32::from_ne_bytes);
    event.len() == EVENT_SIZE
        && u16_at(0) == Some(EV_KEY)
        && u16_at(2) == Some(KEY_POWER as u16)
        && value == Some(PRESSED)
}

/// The event devices with a power key, under `sysfs` (`/sys/class/input`)
/// and `dev` (`/dev/input`)
pub fn find(sysfs: &Path, dev: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(sysfs) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
        .filter(|e| {
            std::fs::read_to_string(e.path().join("device/capabilities/key"))
                .is_ok_and(|caps| has_power_key(&caps))
        })
        .map(|e| dev.join(e.file_name()))
        .collect();
    found.sort();
    found
}

/// Calls `on_press` (on a thread of its own per device) for each press of
/// a power button. Returns how many buttons are watched.
pub fn watch(on_press: impl Fn() + Send + Clone + 'static) -> usize {
    let mut watched = 0;
    for path in find(Path::new("/sys/class/input"), Path::new("/dev/input")) {
        let file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(e) => {
                tracing::warn!(device = %path.display(), error = %e, "Power button not readable");
                continue;
            }
        };
        let on_press = on_press.clone();
        let spawned = std::thread::Builder::new()
            .name("power-button".into())
            .spawn(move || read_presses(file, &path, on_press));
        match spawned {
            Ok(_) => watched += 1,
            Err(e) => tracing::warn!(error = %e, "Power button not watched"),
        }
    }
    watched
}

/// Reads events until the device goes away
fn read_presses(mut file: std::fs::File, path: &Path, on_press: impl Fn()) {
    let mut event = [0u8; EVENT_SIZE];
    loop {
        // The kernel hands whole events to a read of their size
        if let Err(e) = file.read_exact(&mut event) {
            tracing::warn!(device = %path.display(), error = %e, "Power button no longer read");
            return;
        }
        if is_power_press(&event) {
            on_press();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: u16, code: u16, value: i32) -> Vec<u8> {
        let mut bytes = vec![0u8; EVENT_SIZE - 8];
        bytes.extend(kind.to_ne_bytes());
        bytes.extend(code.to_ne_bytes());
        bytes.extend(value.to_ne_bytes());
        bytes
    }

    #[test]
    fn a_press_is_told_not_a_release_nor_a_repeat() {
        assert!(is_power_press(&event(EV_KEY, 116, 1)));
        assert!(!is_power_press(&event(EV_KEY, 116, 0)));
        assert!(!is_power_press(&event(EV_KEY, 116, 2)));
        assert!(!is_power_press(&event(EV_KEY, 30, 1)));
        // EV_SYN
        assert!(!is_power_press(&event(0, 116, 1)));
        assert!(!is_power_press(&[1, 0, 116, 0, 1, 0, 0, 0]));
    }

    /// The bitmap of a device with only `KEY_POWER`, as sysfs writes it
    fn power_only() -> String {
        let bits = 8 * std::mem::size_of::<std::ffi::c_long>();
        let mut words = vec!["0".to_string(); KEY_POWER / bits];
        words.push(format!("{:x}", 1u64 << (KEY_POWER % bits)));
        words.reverse();
        words.join(" ")
    }

    #[test]
    fn capabilities_with_the_power_key() {
        assert!(has_power_key(&power_only()));
        assert!(has_power_key(&format!("{}\n", power_only())));
        // A keyboard without it (KEY_ESC to KEY_D)
        assert!(!has_power_key("0 0 fffffffe"));
        assert!(!has_power_key("0"));
        assert!(!has_power_key(""));
    }

    #[test]
    fn finds_the_devices_with_a_power_key() {
        let dir = std::env::temp_dir().join(format!("power-button-{}", uuid::Uuid::new_v4()));
        let power = power_only();
        for (name, caps) in [
            ("event0", "0 0 fffffffe"),
            ("event2", power.as_str()),
            ("mouse0", power.as_str()),
        ] {
            let device = dir.join(name).join("device/capabilities");
            std::fs::create_dir_all(&device).unwrap();
            std::fs::write(device.join("key"), caps).unwrap();
        }
        let found = find(&dir, Path::new("/dev/input"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, vec![PathBuf::from("/dev/input/event2")]);
    }
}
