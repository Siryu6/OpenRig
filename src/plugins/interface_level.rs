//! Level (dBu) at which the audio interface input reaches 0 dBFS, as
//! interface spec sheets give it ("maximum input level": the RMS level of
//! a sine wave that just reaches full scale). Blocks that model real gear
//! read it so a guitar hits them as hard as it hits that gear:
//!
//! - neural blocks with Calibrate on compare it with the level the capture
//!   was made at;
//! - plugins with an `openrig:inputCalibration` control (the circuit
//!   pedals of OpenRig FX) get it on that control, which the host drives
//!   and hides.
//!
//! The level is optional: until the user sets it, neural blocks assume
//! [`DEFAULT`] and circuit pedals keep their factory voicing (the
//! control's own default).

use std::sync::atomic::{AtomicU32, Ordering};

use super::scanner::{PortInfo, PortType};

/// What neural blocks assume when the level is not set: NeuralAudio's
/// default, and what models were calibrated against before the level could
/// be set
pub const DEFAULT: f32 = 12.0;
/// Range offered (dBu)
pub const MIN: f32 = -20.0;
pub const MAX: f32 = 30.0;
/// Step of the setting (dB)
pub const STEP: f32 = 0.5;

/// `openrig:role` (local name) of a plugin control taking the level
pub const ROLE: &str = "inputCalibration";

/// The level set, as f32 bits, NaN when not set: read by the blocks on the
/// audio thread, so a change applies to the blocks playing
static LEVEL: AtomicU32 = AtomicU32::new(NOT_SET);
/// f32::NAN
const NOT_SET: u32 = 0x7fc0_0000;

/// The level set, if any
pub fn current() -> Option<f32> {
    let level = f32::from_bits(LEVEL.load(Ordering::Relaxed));
    level.is_finite().then_some(level)
}

/// The level neural blocks calibrate against: the one set, else [`DEFAULT`]
pub fn for_neural_blocks() -> f32 {
    current().unwrap_or(DEFAULT)
}

/// Set the level (dBu, kept in range), or clear it. The blocks playing
/// follow it from their next run. Real-time safe.
pub fn set(level: Option<f32>) {
    let bits = level.map_or(NOT_SET, |dbu| clamp(dbu).to_bits());
    LEVEL.store(bits, Ordering::Relaxed);
}

/// True for a plugin control the host sets from the level
pub fn is_calibration_port(port: &PortInfo) -> bool {
    port.port_type == PortType::ControlInput && port.role.as_deref() == Some(ROLE)
}

/// A plugin control taking the level, as the audio thread sets it
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CalibrationPort {
    /// Port index
    pub index: usize,
    min: f32,
    max: f32,
    default: f32,
}

impl CalibrationPort {
    /// The calibration control `port`, if it is one
    pub fn of(port: &PortInfo) -> Option<Self> {
        is_calibration_port(port).then(|| Self {
            index: port.index,
            min: port.min.min(port.max),
            max: port.max.max(port.min),
            default: port.default,
        })
    }

    /// Its value for `level`: the level, in the control's range (the
    /// plugin uses the same convention), or the control's default when no
    /// level is set
    pub fn value(&self, level: Option<f32>) -> f32 {
        level.map_or(self.default, |dbu| dbu.clamp(self.min, self.max))
    }
}

/// A level in the range offered (the default if not a number)
pub fn clamp(dbu: f32) -> f32 {
    if dbu.is_finite() {
        dbu.clamp(MIN, MAX)
    } else {
        DEFAULT
    }
}

/// The level after a step of the setting: on the grid of steps and in
/// range. From "not set", the first step lands on [`DEFAULT`], the level
/// assumed until then.
pub fn stepped(level: Option<f32>, steps: i32) -> f32 {
    match level {
        None => DEFAULT,
        Some(dbu) => clamp(((dbu / STEP).round() + steps as f32) * STEP),
    }
}

/// The level shown to the user ("+12.0 dBu", "Not set")
pub fn label(level: Option<f32>) -> String {
    match level {
        Some(dbu) => format!("{dbu:+.1} dBu"),
        None => "Not set".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(role: Option<&str>) -> PortInfo {
        PortInfo {
            index: 3,
            name: "Input level".into(),
            symbol: "input_level".into(),
            port_type: PortType::ControlInput,
            min: -10.0,
            max: 24.0,
            default: -0.791_812_4,
            role: role.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn keeps_the_level_in_range() {
        assert_eq!(clamp(4.0), 4.0);
        assert_eq!(clamp(99.0), MAX);
        assert_eq!(clamp(-99.0), MIN);
        assert_eq!(clamp(f32::NAN), DEFAULT);
        assert_eq!(stepped(Some(12.0), 1), 12.5);
        assert_eq!(stepped(Some(12.2), -1), 11.5);
        assert_eq!(stepped(Some(MAX), 1), MAX);
        assert_eq!(stepped(None, 1), DEFAULT);
        assert_eq!(stepped(None, -1), DEFAULT);
        assert_eq!(label(Some(DEFAULT)), "+12.0 dBu");
        assert_eq!(label(Some(-3.5)), "-3.5 dBu");
        assert_eq!(label(None), "Not set");
    }

    #[test]
    fn calibration_controls_are_found_by_role() {
        assert!(CalibrationPort::of(&port(Some(ROLE))).is_some());
        assert!(CalibrationPort::of(&port(None)).is_none());
        assert!(CalibrationPort::of(&port(Some("inputGain"))).is_none());
        let output = PortInfo {
            port_type: PortType::ControlOutput,
            ..port(Some(ROLE))
        };
        assert!(CalibrationPort::of(&output).is_none());
    }

    #[test]
    fn the_control_gets_the_level_in_its_range_or_its_default() {
        let control = CalibrationPort::of(&port(Some(ROLE))).unwrap();
        assert_eq!(control.index, 3);
        // Same convention on both sides: a +12 dBu interface is 12 on the
        // control
        assert_eq!(control.value(Some(12.0)), 12.0);
        assert_eq!(control.value(Some(-20.0)), -10.0);
        assert_eq!(control.value(Some(30.0)), 24.0);
        // Not set: the factory voicing
        assert_eq!(control.value(None), -0.791_812_4);
    }
}
