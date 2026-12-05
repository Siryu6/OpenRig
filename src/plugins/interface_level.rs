//! Level (dBu) at which the audio interface input reaches 0 dBFS, as
//! interface spec sheets give it ("maximum input level"). Neural blocks
//! with Calibrate on compare it with the level the capture was made at, so
//! a guitar hits the model as hard as it hit the captured gear.

/// NeuralAudio's default, and what models were calibrated against before
/// the level could be set
pub const DEFAULT: f32 = 12.0;
/// Range offered (dBu)
pub const MIN: f32 = -20.0;
pub const MAX: f32 = 30.0;
/// Step of the setting (dB)
pub const STEP: f32 = 0.5;

/// A level in the range offered (the default if not a number)
pub fn clamp(dbu: f32) -> f32 {
    if dbu.is_finite() {
        dbu.clamp(MIN, MAX)
    } else {
        DEFAULT
    }
}

/// `dbu` moved by `steps` steps, on the grid of steps and in range
pub fn stepped(dbu: f32, steps: i32) -> f32 {
    clamp(((dbu / STEP).round() + steps as f32) * STEP)
}

/// The level shown to the user ("+12.0 dBu")
pub fn label(dbu: f32) -> String {
    format!("{dbu:+.1} dBu")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_level_in_range() {
        assert_eq!(clamp(4.0), 4.0);
        assert_eq!(clamp(99.0), MAX);
        assert_eq!(clamp(-99.0), MIN);
        assert_eq!(clamp(f32::NAN), DEFAULT);
        assert_eq!(stepped(12.0, 1), 12.5);
        assert_eq!(stepped(12.2, -1), 11.5);
        assert_eq!(stepped(MAX, 1), MAX);
        assert_eq!(label(DEFAULT), "+12.0 dBu");
        assert_eq!(label(-3.5), "-3.5 dBu");
    }
}
