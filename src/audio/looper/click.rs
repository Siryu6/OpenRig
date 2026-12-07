//! The count-in and metronome click

use super::*;

/// Click: a decaying sine, higher on the first beat of the bar
const CLICK_SECONDS: f32 = 0.04;

const CLICK_DECAY_SECONDS: f32 = 0.006;

const CLICK_HZ: f32 = 1000.0;

const ACCENT_HZ: f32 = 1600.0;

/// Level of the other beats, relative to the first one
const CLICK_BEAT_GAIN: f32 = 0.6;

/// Click generator: a short decaying sine. No allocation, no state but the
/// running click.
#[derive(Debug, Clone, Copy)]
pub(super) struct Click {
    /// Samples left in the running click (0 = silent)
    remaining: usize,
    length: usize,
    phase: f32,
    step: f32,
    envelope: f32,
    decay: f32,
    gain: f32,
}

impl Click {
    pub(super) fn new(sample_rate: f32) -> Self {
        Self {
            remaining: 0,
            length: (sample_rate * CLICK_SECONDS) as usize,
            phase: 0.0,
            step: 0.0,
            envelope: 0.0,
            decay: (-1.0 / (CLICK_DECAY_SECONDS * sample_rate)).exp(),
            gain: 0.0,
        }
    }

    pub(super) fn trigger(&mut self, sample_rate: f32, accent: bool, level: f32) {
        let hz = if accent { ACCENT_HZ } else { CLICK_HZ };
        self.remaining = self.length;
        self.phase = 0.0;
        self.step = TAU * hz / sample_rate;
        self.envelope = 1.0;
        self.gain = level * if accent { 1.0 } else { CLICK_BEAT_GAIN };
    }

    pub(super) fn next(&mut self) -> f32 {
        if self.remaining == 0 {
            return 0.0;
        }
        self.remaining -= 1;
        let sample = self.phase.sin() * self.envelope * self.gain;
        self.phase = (self.phase + self.step) % TAU;
        self.envelope *= self.decay;
        sample
    }
}
