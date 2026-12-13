//! Screen or remote: whether the app draws on the pedal's display, or
//! headless: the UI runs offscreen, in memory, and is streamed to the
//! Editor of the web remote.
//!
//! `display=` in pedalboard.txt (PEDALBOARD_DISPLAY for the app):
//!
//! - `screen`: the display, as without the remote;
//! - `remote`: headless, whatever is plugged in;
//! - `auto` (default): any connected display, with or without touch input
//!   (a plain HDMI monitor too: a keyboard, a mouse, footswitches or the
//!   remote's Live view control it), else headless.
//!
//! A display that cannot be opened (no connector, no driver) never stops
//! the app: it runs headless instead, and starts again on the display once
//! one is plugged in (see `Hotplug`).

use std::path::Path;
use std::time::{Duration, Instant};

/// How long to wait for the display driver when only the firmware's
/// framebuffer is there (the Pi's vc4 or Intel's i915 load as modules, a
/// moment after the boot scripts)
pub const DRIVER_WAIT: Duration = Duration::from_secs(10);

/// Set by the app for the copy of itself it starts when the display could
/// not be opened: the connectors connected then, comma separated (empty
/// when there were none)
pub const FAILED_ENV: &str = "PEDALBOARD_DISPLAY_FAILED";

/// How often the connectors are read while the UI runs headless
pub const HOTPLUG_POLL: Duration = Duration::from_secs(2);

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

/// The connectors of `FAILED_ENV`
pub fn parse_failed(value: &str) -> Vec<String> {
    let mut list: Vec<String> = value
        .split(',')
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(String::from)
        .collect();
    list.sort();
    list
}

/// Run headless (UI streamed to the remote) or on the display
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub headless: bool,
    pub reason: String,
    /// Read the connectors while headless, to start again on a display
    /// plugged in later (the user wants the screen: `screen` or `auto`)
    pub watch: bool,
}

/// The decision for `mode`. `kms`: the app draws straight on the display
/// (the OS image), else it is a desktop window. `failed`: the connectors
/// connected when the display last could not be opened (`FAILED_ENV`): as
/// long as they have not changed, the display is not tried again.
/// `displays` (connected display connectors) is only called when it
/// matters.
pub fn decide(
    mode: Mode,
    kms: bool,
    failed: Option<&[String]>,
    displays: impl FnOnce() -> Vec<String>,
) -> Decision {
    let decision = |headless: bool, reason: String| Decision {
        headless,
        reason,
        watch: headless && kms && mode != Mode::Remote,
    };
    match mode {
        Mode::Remote => return decision(true, "display=remote".into()),
        Mode::Screen if !kms || failed.is_none() => {
            return decision(false, "display=screen".into())
        }
        Mode::Auto if !kms => return decision(false, "desktop window".into()),
        _ => {}
    }
    let found = displays();
    if failed.is_some_and(|failed| failed == found.as_slice()) {
        let reason = if found.is_empty() {
            "the display could not be opened: none connected".into()
        } else {
            format!("the display could not be opened: {}", found.join(", "))
        };
        return decision(true, reason);
    }
    match mode {
        Mode::Auto if found.is_empty() => decision(true, "no display connected".into()),
        Mode::Auto => decision(false, format!("display connected: {}", found.join(", "))),
        _ => decision(false, "display=screen".into()),
    }
}

/// Watches the connectors while the UI runs headless: says when a display
/// shows up, to start again on it. A change counts once read the same on
/// two polls in a row (a cable going in), and only when it brings a new
/// connector that is not the set that could not be opened already: a
/// display that does not work is not tried again until something changes,
/// so the app never restarts in a loop.
#[derive(Debug)]
pub struct Hotplug {
    seen: Vec<String>,
    changed: Option<Vec<String>>,
    failed: Option<Vec<String>>,
}

impl Hotplug {
    /// `now`: the connectors connected at the start
    pub fn new(now: Vec<String>, failed: Option<Vec<String>>) -> Hotplug {
        Hotplug {
            seen: now,
            changed: None,
            failed,
        }
    }

    /// The connectors read now: `Some` when the app should start again on
    /// them
    pub fn poll(&mut self, now: Vec<String>) -> Option<Vec<String>> {
        if now == self.seen {
            self.changed = None;
            return None;
        }
        if self.changed.as_ref() != Some(&now) {
            self.changed = Some(now);
            return None;
        }
        self.changed = None;
        let new = now.iter().any(|c| !self.seen.contains(c));
        self.seen = now;
        (new && self.failed.as_ref() != Some(&self.seen)).then(|| self.seen.clone())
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
    fn fixed_modes() {
        let never = || -> Vec<String> { panic!("displays must not be looked at") };
        let d = decide(Mode::Screen, true, None, never);
        assert!(!d.headless && !d.watch);
        let d = decide(Mode::Remote, true, None, never);
        assert!(d.headless && !d.watch, "remote: nothing to watch");
        // Desktop window
        assert!(!decide(Mode::Auto, false, None, never).headless);
        assert!(!decide(Mode::Screen, false, Some(&[]), never).headless);
    }

    #[test]
    fn auto_follows_the_displays() {
        let d = decide(Mode::Auto, true, None, Vec::new);
        assert!(d.headless && d.watch);
        assert!(d.reason.contains("no display"));
        // A plain HDMI monitor, no touch input: the UI is on it (#402)
        let d = decide(Mode::Auto, true, None, || names(&["HDMI-A-1"]));
        assert!(!d.headless);
        assert!(d.reason.contains("HDMI-A-1"));
        let d = decide(Mode::Auto, true, None, || names(&["DSI-1"]));
        assert!(!d.headless);
    }

    #[test]
    fn a_display_that_failed_is_not_tried_again() {
        // display=screen, nothing plugged in: the screen failed (#398)
        let d = decide(Mode::Screen, true, Some(&[]), Vec::new);
        assert!(d.headless && d.watch);
        assert!(d.reason.contains("could not be opened"));
        // Plugged in since: tried again
        let d = decide(Mode::Screen, true, Some(&[]), || names(&["HDMI-A-1"]));
        assert!(!d.headless);
        // A connector that is there but cannot be opened stays headless
        let failed = names(&["HDMI-A-1"]);
        let d = decide(Mode::Auto, true, Some(&failed), || names(&["HDMI-A-1"]));
        assert!(d.headless && d.watch);
        assert!(d.reason.contains("HDMI-A-1"));
        let d = decide(Mode::Auto, true, Some(&failed), || {
            names(&["DP-1", "HDMI-A-1"])
        });
        assert!(!d.headless);
        assert_eq!(
            parse_failed("HDMI-A-1, DP-1,"),
            names(&["DP-1", "HDMI-A-1"])
        );
        assert!(parse_failed("").is_empty());
    }

    #[test]
    fn hotplug_waits_for_a_steady_new_display() {
        let mut hotplug = Hotplug::new(Vec::new(), None);
        assert_eq!(hotplug.poll(Vec::new()), None);
        assert_eq!(hotplug.poll(names(&["HDMI-A-1"])), None, "read once");
        assert_eq!(hotplug.poll(Vec::new()), None, "a glitch");
        assert_eq!(hotplug.poll(names(&["HDMI-A-1"])), None);
        assert_eq!(
            hotplug.poll(names(&["HDMI-A-1"])),
            Some(names(&["HDMI-A-1"]))
        );
    }

    #[test]
    fn hotplug_ignores_removals_and_what_failed() {
        // Started headless because HDMI-A-1 could not be opened
        let failed = names(&["HDMI-A-1"]);
        let mut hotplug = Hotplug::new(failed.clone(), Some(failed));
        for _ in 0..3 {
            assert_eq!(hotplug.poll(Vec::new()), None, "unplugged");
        }
        for _ in 0..3 {
            assert_eq!(
                hotplug.poll(names(&["HDMI-A-1"])),
                None,
                "the same one again"
            );
        }
        hotplug.poll(names(&["DP-1", "HDMI-A-1"]));
        assert_eq!(
            hotplug.poll(names(&["DP-1", "HDMI-A-1"])),
            Some(names(&["DP-1", "HDMI-A-1"])),
            "another display"
        );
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
