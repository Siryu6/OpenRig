//! Screen or remote: whether the app draws on the pedal's display, or in
//! memory for the phone or tablet used as the pedal's screen.
//!
//! `display=` in pedalboard.txt (PEDALBOARD_DISPLAY for the app):
//!
//! - `screen`: the display, as without the remote;
//! - `remote`: the phone or tablet, whatever is plugged in;
//! - `auto` (default): any connected display, with or without touch input
//!   (a plain HDMI monitor too: a keyboard, a mouse, footswitches or the
//!   remote's Live view control it), else the remote. Only when the remote
//!   is set up: without a password, the app runs on the display as before.

use std::path::Path;
use std::time::{Duration, Instant};

/// How long to wait for the display driver when only the firmware's
/// framebuffer is there (the Pi's vc4 or Intel's i915 load as modules, a
/// moment after the boot scripts)
pub const DRIVER_WAIT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Auto,
    Screen,
    Remote,
}

impl Mode {
    pub fn parse(value: &str) -> Mode {
        match value.trim().to_ascii_lowercase().as_str() {
            "screen" => Mode::Screen,
            "remote" => Mode::Remote,
            _ => Mode::Auto,
        }
    }

    pub fn from_env() -> Mode {
        Mode::parse(&std::env::var("PEDALBOARD_DISPLAY").unwrap_or_default())
    }
}

/// Run headless (UI streamed to the remote) or on the display
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub headless: bool,
    pub reason: String,
}

/// The decision for `mode`. `kms`: the app draws straight on the display
/// (the OS image), else it is a desktop window. `displays` (connected
/// display connectors) is only called when it matters (auto, on the OS
/// image, with the remote set up).
pub fn decide(
    mode: Mode,
    kms: bool,
    remote_on: bool,
    displays: impl FnOnce() -> Vec<String>,
) -> Decision {
    let decision = |headless: bool, reason: String| Decision { headless, reason };
    match mode {
        Mode::Screen => decision(false, "display=screen".into()),
        Mode::Remote => decision(true, "display=remote".into()),
        Mode::Auto if !kms => decision(false, "desktop window".into()),
        Mode::Auto if !remote_on => decision(false, "remote control off".into()),
        Mode::Auto => {
            let found = displays();
            if found.is_empty() {
                decision(true, "no display connected".into())
            } else {
                decision(false, format!("display connected: {}", found.join(", ")))
            }
        }
    }
}

/// Connected display connectors, from DRM (`/sys/class/drm/card0-HDMI-A-1/
/// status`). "unknown" counts as connected (some DSI panels report it);
/// writeback connectors (a copy of the picture in memory, vc4 and amdgpu
/// have one) are not displays.
pub fn connected_displays(drm: &Path) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(drm)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            // card0-HDMI-A-1: a connector of card0
            let connector = name.strip_prefix("card")?.split_once('-')?.1.to_string();
            if connector.starts_with("Writeback") {
                return None;
            }
            let status = std::fs::read_to_string(entry.path().join("status")).ok()?;
            matches!(status.trim(), "connected" | "unknown").then_some(connector)
        })
        .collect();
    found.sort();
    found
}

/// Whether a display driver is up: a DRM card with connectors (not a
/// render-only GPU such as the Pi's v3d) that is not the firmware's
/// framebuffer (simpledrm, whose one connector always reads connected,
/// monitor or not, until the real driver replaces it)
pub fn driver_ready(drm: &Path) -> bool {
    let names: Vec<String> = std::fs::read_dir(drm)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    names.iter().any(|name| {
        let card = name
            .strip_prefix("card")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        let driver = std::fs::read_link(drm.join(name).join("device/driver")).ok();
        let driver = driver
            .as_deref()
            .and_then(Path::file_name)
            .map(|d| d.to_string_lossy().to_string());
        let connectors = names.iter().any(|c| c.starts_with(&format!("{name}-")));
        card && connectors && driver.is_some_and(|d| d != "simple-framebuffer")
    })
}

/// Connected displays, waiting up to `wait` for the display driver when
/// only the firmware's framebuffer (or nothing) is there yet. Without a
/// driver by then, what is seen counts: a PC whose GPU has no driver in
/// the image keeps simpledrm.
pub fn displays_waiting(wait: Duration) -> Vec<String> {
    let drm = Path::new("/sys/class/drm");
    let start = Instant::now();
    while !driver_ready(drm) && start.elapsed() < wait {
        std::thread::sleep(Duration::from_millis(250));
    }
    connected_displays(drm)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn modes() {
        assert_eq!(Mode::parse("screen"), Mode::Screen);
        assert_eq!(Mode::parse(" Remote "), Mode::Remote);
        assert_eq!(Mode::parse(""), Mode::Auto);
        assert_eq!(Mode::parse("bogus"), Mode::Auto);
    }

    #[test]
    fn remote_off_keeps_the_display() {
        let never = || -> Vec<String> { panic!("displays must not be looked at") };
        assert!(!decide(Mode::Auto, true, false, never).headless);
        assert!(!decide(Mode::Auto, false, true, never).headless);
        assert!(!decide(Mode::Screen, true, true, never).headless);
        assert!(decide(Mode::Remote, true, false, never).headless);
    }

    #[test]
    fn auto_with_the_remote() {
        let d = decide(Mode::Auto, true, true, Vec::new);
        assert!(d.headless);
        assert!(d.reason.contains("no display"));
        // A plain HDMI monitor, no touch input: the UI is on it (#402)
        let d = decide(Mode::Auto, true, true, || names(&["HDMI-A-1"]));
        assert!(!d.headless);
        assert!(d.reason.contains("HDMI-A-1"));
        let d = decide(Mode::Auto, true, true, || names(&["DSI-1"]));
        assert!(!d.headless);
    }

    fn drm(test: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("openrig-drm-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn displays_from_drm() {
        let dir = drm("connectors");
        for (name, status) in [
            ("card0-HDMI-A-1", "disconnected"),
            ("card0-HDMI-A-2", "connected"),
            ("card0-Writeback-1", "unknown"),
            ("card1-DSI-1", "unknown"),
        ] {
            let _ = std::fs::create_dir_all(dir.join(name));
            let _ = std::fs::write(dir.join(name).join("status"), format!("{status}\n"));
        }
        let _ = std::fs::create_dir_all(dir.join("card0"));
        assert_eq!(connected_displays(&dir), vec!["DSI-1", "HDMI-A-2"]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(connected_displays(&dir).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn waits_for_a_real_driver() {
        let dir = drm("driver");
        assert!(!driver_ready(&dir), "no card yet");
        // As in sysfs: card0/device -> the GPU, whose driver -> drivers/<name>
        let link = |card: &str, driver: &str| {
            let device = dir.join("devices").join(card);
            let _ = std::fs::create_dir_all(dir.join("drivers").join(driver));
            let _ = std::fs::create_dir_all(&device);
            let _ = std::fs::create_dir_all(dir.join(card));
            let _ =
                std::os::unix::fs::symlink(dir.join("drivers").join(driver), device.join("driver"));
            let _ = std::os::unix::fs::symlink(&device, dir.join(card).join("device"));
        };
        link("card0", "simple-framebuffer");
        let _ = std::fs::create_dir_all(dir.join("card0-Unknown-1"));
        assert!(!driver_ready(&dir), "only the firmware's framebuffer");
        link("card1", "v3d");
        assert!(!driver_ready(&dir), "a render-only GPU, no connectors");
        link("card2", "vc4-drm");
        let _ = std::fs::create_dir_all(dir.join("card2-HDMI-A-1"));
        assert!(driver_ready(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
