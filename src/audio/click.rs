//! The click of the metronome and of the looper's count-in: a short
//! decaying sine, higher and louder on the first beat of the bar. Both
//! sounds are computed once, off the audio thread; a click only plays them
//! back (no allocation, no maths but a gain).

use std::f32::consts::TAU;

/// Length of a click
const CLICK_SECONDS: f32 = 0.04;

const CLICK_DECAY_SECONDS: f32 = 0.006;

const CLICK_HZ: f32 = 1000.0;

const ACCENT_HZ: f32 = 1600.0;

/// Level of the other beats, relative to the first one
const CLICK_BEAT_GAIN: f32 = 0.6;

/// One click sound at `hz`, `length` samples long
fn render(sample_rate: f32, hz: f32, gain: f32, length: usize) -> Box<[f32]> {
    let decay = (-1.0 / (CLICK_DECAY_SECONDS * sample_rate)).exp();
    let step = TAU * hz / sample_rate;
    let mut envelope = gain;
    (0..length)
        .map(|i| {
            let sample = (step * i as f32 % TAU).sin() * envelope;
            envelope *= decay;
            sample
        })
        .collect()
}

/// Click player. Made where allocating is fine (`new`); `trigger` and
/// `next` run on the audio thread.
pub struct Click {
    /// The first beat of the bar, and the other beats
    accent: Box<[f32]>,
    beat: Box<[f32]>,
    /// Playing the accent, sample of the running click (past the end:
    /// silent), and its level
    accented: bool,
    at: usize,
    level: f32,
}

impl Click {
    pub fn new(sample_rate: f32) -> Self {
        let length = (sample_rate.max(1.0) * CLICK_SECONDS) as usize;
        Self {
            accent: render(sample_rate, ACCENT_HZ, 1.0, length),
            beat: render(sample_rate, CLICK_HZ, CLICK_BEAT_GAIN, length),
            accented: false,
            at: usize::MAX,
            level: 0.0,
        }
    }

    /// Start a click now, at `level` (0.0 to 1.0)
    pub fn trigger(&mut self, accent: bool, level: f32) {
        self.accented = accent;
        self.at = 0;
        self.level = level;
    }

    /// The next sample of the running click (0.0 once it is over)
    pub fn next(&mut self) -> f32 {
        let sound = if self.accented {
            &self.accent
        } else {
            &self.beat
        };
        match sound.get(self.at) {
            Some(&sample) => {
                self.at += 1;
                sample * self.level
            }
            None => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_is_short_and_the_accent_louder() {
        let mut click = Click::new(48_000.0);
        assert_eq!(click.next(), 0.0);
        let peak =
            |click: &mut Click| (0..4000).fold(0.0f32, |peak, _| peak.max(click.next().abs()));
        click.trigger(true, 1.0);
        let accent = peak(&mut click);
        click.trigger(false, 1.0);
        let beat = peak(&mut click);
        assert!(accent > 0.5 && beat > 0.3 && accent > beat);
        // Over after 40 ms
        assert_eq!(click.next(), 0.0);
        click.trigger(true, 0.0);
        assert_eq!(peak(&mut click), 0.0);
    }
}
