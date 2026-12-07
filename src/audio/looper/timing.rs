//! Bars and beats: loop lengths in samples

use super::*;

pub(super) fn longest_length(
    sample_rate: f32,
    max_samples: usize,
    bpm: f32,
    beats_per_bar: u8,
) -> u8 {
    let bar = beat_samples(sample_rate, bpm) * beats_per_bar as usize;
    fitting_bars(u8::MAX, bar, max_samples)
}

/// Samples in a beat at `bpm` (at least one)
pub fn beat_samples(sample_rate: f32, bpm: f32) -> usize {
    let bpm = crate::state::tempo::clamp_bpm(bpm);
    ((sample_rate * 60.0 / bpm).round() as usize).max(1)
}

/// The fixed length a recording gets: the longest of [`LENGTH_BARS`] up to
/// `bars` whose `bars × bar` samples fit `max_samples`; 0 (Free) for 0 or
/// when not even one bar fits
pub fn fitting_bars(bars: u8, bar: usize, max_samples: usize) -> u8 {
    LENGTH_BARS
        .into_iter()
        .filter(|&b| b <= bars)
        .rfind(|&b| (b as usize).saturating_mul(bar) <= max_samples)
        .unwrap_or(0)
}

/// Samples a recording lasts once rounded to whole bars of `bar` samples:
/// up to the end of the bar it stopped in, or back to the bar line it just
/// crossed when it stopped at most `snap` samples after it. One bar at least.
pub fn quantized_length(recorded: usize, bar: usize, snap: usize) -> usize {
    if bar == 0 {
        return recorded;
    }
    let bars = recorded.div_ceil(bar).max(1);
    let into_last = recorded.saturating_sub((bars - 1) * bar);
    if bars > 1 && into_last <= snap {
        (bars - 1) * bar
    } else {
        bars * bar
    }
}
