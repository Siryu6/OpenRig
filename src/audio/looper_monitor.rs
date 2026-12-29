//! What the looper shows, published by the thread that holds the looper so
//! the UI reads it without taking the looper's lock.
//!
//! The audio thread only `try_lock`s the looper: a UI poll holding the lock
//! at the wrong moment made the loop skip a whole block (a gap, and a
//! playhead late by one block). The looper now writes its status here at
//! the end of each block and of each control call; readers never block it.
//!
//! A sequence lock over atomics: the writer (always the holder of the
//! looper's lock, so one at a time) makes the sequence odd, writes, then
//! makes it even again; a reader keeps a copy only when the sequence was
//! the same even number before and after it read. Plain atomics, no
//! `unsafe`, no allocation on the writer's side.

use std::sync::atomic::{fence, AtomicU32, AtomicU64, Ordering};

use super::looper::{LooperState, LooperStatus, TrackStatus, TRACKS, WAVE_POINTS};

/// Words of a [`LooperStatus`], see [`encode`]
const WORDS: usize = 15 + TRACK_WORDS * TRACKS;
/// Words of a [`TrackStatus`]
const TRACK_WORDS: usize = 4;
/// Reads tried before giving up on a writer that keeps writing
const TRIES: usize = 64;

pub struct LooperMonitor {
    sequence: AtomicU64,
    status: [AtomicU64; WORDS],
    /// Overviews of the loops, their lengths (0 without a loop) and the
    /// `wave_version` they are of
    waves: [[AtomicU32; WAVE_POINTS]; TRACKS],
    wave_lens: [AtomicU64; TRACKS],
    wave_version: AtomicU64,
}

impl Default for LooperMonitor {
    fn default() -> Self {
        Self {
            sequence: AtomicU64::new(0),
            status: std::array::from_fn(|_| AtomicU64::new(0)),
            waves: std::array::from_fn(|_| std::array::from_fn(|_| AtomicU32::new(0))),
            wave_lens: std::array::from_fn(|_| AtomicU64::new(0)),
            // No overview published yet: not the version of an empty one
            wave_version: AtomicU64::new(u64::MAX),
        }
    }
}

impl LooperMonitor {
    /// Publish `status`, and the overviews of `status.wave_version` when
    /// given (points of each track, and how many are used). Only from the
    /// holder of the looper's lock.
    pub(super) fn publish(&self, status: &LooperStatus, waves: Option<Waves>) {
        let words = encode(status);
        self.sequence.fetch_add(1, Ordering::Relaxed);
        fence(Ordering::Release);
        for (slot, word) in self.status.iter().zip(words) {
            slot.store(word, Ordering::Relaxed);
        }
        if let Some((waves, lens)) = waves {
            for ((slots, wave), (slot_len, &len)) in self
                .waves
                .iter()
                .zip(waves)
                .zip(self.wave_lens.iter().zip(lens))
            {
                let len = len.min(WAVE_POINTS);
                for (slot, point) in slots.iter().zip(&wave[..len]) {
                    slot.store(point.to_bits(), Ordering::Relaxed);
                }
                slot_len.store(len as u64, Ordering::Relaxed);
            }
            self.wave_version
                .store(status.wave_version, Ordering::Relaxed);
        }
        self.sequence.fetch_add(1, Ordering::Release);
    }

    /// `wave_version` of the overview published last
    pub(super) fn wave_version(&self) -> u64 {
        self.wave_version.load(Ordering::Relaxed)
    }

    /// The status published last (`None` while the writer kept writing)
    pub fn status(&self) -> Option<LooperStatus> {
        self.read(|m| {
            let words: [u64; WORDS] = std::array::from_fn(|i| m.status[i].load(Ordering::Relaxed));
            decode(&words)
        })
    }

    /// The overviews of every track published last, with the
    /// `wave_version` they are of (`None` while the writer kept writing)
    pub fn waveforms(&self) -> Option<(u64, [Vec<f32>; TRACKS])> {
        self.read(|m| {
            let waves = std::array::from_fn(|i| {
                let len = (m.wave_lens[i].load(Ordering::Relaxed) as usize).min(WAVE_POINTS);
                m.waves[i][..len]
                    .iter()
                    .map(|p| f32::from_bits(p.load(Ordering::Relaxed)))
                    .collect()
            });
            (m.wave_version.load(Ordering::Relaxed), waves)
        })
    }

    fn read<T>(&self, copy: impl Fn(&Self) -> T) -> Option<T> {
        for _ in 0..TRIES {
            let before = self.sequence.load(Ordering::Acquire);
            if before % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let value = copy(self);
            fence(Ordering::Acquire);
            if self.sequence.load(Ordering::Relaxed) == before {
                return Some(value);
            }
        }
        None
    }
}

/// Points of each track's overview, and how many of them are used
pub(super) type Waves<'a> = (&'a [[f32; WAVE_POINTS]; TRACKS], &'a [usize; TRACKS]);

fn state_code(state: LooperState) -> u64 {
    match state {
        LooperState::Stopped => 0,
        LooperState::CountIn => 1,
        LooperState::Recording => 2,
        LooperState::Playing => 3,
        LooperState::Overdubbing => 4,
        LooperState::Armed => 5,
        LooperState::Cued => 6,
    }
}

fn state_of(code: u64) -> LooperState {
    match code {
        1 => LooperState::CountIn,
        2 => LooperState::Recording,
        3 => LooperState::Playing,
        4 => LooperState::Overdubbing,
        5 => LooperState::Armed,
        6 => LooperState::Cued,
        _ => LooperState::Stopped,
    }
}

fn encode(s: &LooperStatus) -> [u64; WORDS] {
    let state = state_code(s.state);
    let flags = u64::from(s.beat.is_some())
        | u64::from(s.ending) << 1
        | u64::from(s.half_speed) << 2
        | u64::from(s.can_double) << 3
        | u64::from(s.can_redo) << 4;
    let (bar, beat) = s.beat.unwrap_or((0, 0));
    let head = [
        state,
        flags,
        u64::from(s.length.to_bits()),
        u64::from(s.position.to_bits()),
        s.layers as u64,
        bar as u64,
        beat as u64,
        s.beats_per_bar as u64,
        s.bars as u64,
        s.ending_bars as u64,
        s.wave_version,
        u64::from(s.sample_rate.to_bits()),
        s.max_samples as u64,
        u64::from(s.next_beats_per_bar),
        s.selected as u64,
    ];
    let mut words = [0; WORDS];
    words[..head.len()].copy_from_slice(&head);
    for (t, slot) in s
        .tracks
        .iter()
        .zip(words[head.len()..].as_chunks_mut::<TRACK_WORDS>().0)
    {
        *slot = [
            state_code(t.state) | u64::from(t.muted) << 8 | (t.layers as u64) << 16,
            u64::from(t.level.to_bits()),
            u64::from(t.length.to_bits()),
            u64::from(t.position.to_bits()),
        ];
    }
    words
}

fn decode(w: &[u64; WORDS]) -> LooperStatus {
    let flag = |bit: u32| w[1] >> bit & 1 == 1;
    let f32_at = |i: usize| f32::from_bits(w[i] as u32);
    let track = |i: usize| {
        let at = 15 + TRACK_WORDS * i;
        TrackStatus {
            state: state_of(w[at] & 0xff),
            muted: w[at] >> 8 & 1 == 1,
            layers: (w[at] >> 16) as usize,
            level: f32_at(at + 1),
            length: f32_at(at + 2),
            position: f32_at(at + 3),
        }
    };
    LooperStatus {
        state: state_of(w[0]),
        length: f32_at(2),
        position: f32_at(3),
        layers: w[4] as usize,
        beat: flag(0).then_some((w[5] as usize, w[6] as usize)),
        beats_per_bar: w[7] as usize,
        bars: w[8] as usize,
        ending: flag(1),
        ending_bars: w[9] as usize,
        half_speed: flag(2),
        can_double: flag(3),
        can_redo: flag(4),
        wave_version: w[10],
        sample_rate: f32_at(11),
        max_samples: w[12] as usize,
        next_beats_per_bar: w[13] as u8,
        selected: w[14] as usize,
        tracks: std::array::from_fn(track),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> LooperStatus {
        LooperStatus {
            state: LooperState::Overdubbing,
            length: 3.5,
            position: 1.25,
            layers: 3,
            beat: Some((2, 4)),
            beats_per_bar: 4,
            bars: 2,
            ending: true,
            ending_bars: 4,
            half_speed: true,
            can_double: false,
            can_redo: true,
            wave_version: 42,
            sample_rate: 48000.0,
            max_samples: 1_440_000,
            next_beats_per_bar: 3,
            selected: 2,
            tracks: std::array::from_fn(|i| TrackStatus {
                state: LooperState::Cued,
                muted: i == 1,
                level: 0.5 + i as f32,
                length: 4.0,
                position: 0.25,
                layers: i + 1,
            }),
        }
    }

    #[test]
    fn a_status_reads_back_as_published() {
        let monitor = LooperMonitor::default();
        assert_eq!(monitor.waveforms().map(|(v, _)| v), Some(u64::MAX));
        let published = status();
        let mut waves = [[0.5; WAVE_POINTS]; TRACKS];
        waves[3][7] = 0.25;
        monitor.publish(
            &published,
            Some((&waves, &[WAVE_POINTS, 0, 0, WAVE_POINTS])),
        );
        assert_eq!(monitor.status(), Some(published));
        let (version, read) = monitor.waveforms().unwrap();
        assert_eq!((version, read[0].len(), read[0][7]), (42, WAVE_POINTS, 0.5));
        assert!(read[1].is_empty());
        assert_eq!(read[3][7], 0.25);

        let stopped = LooperStatus {
            state: LooperState::Stopped,
            beat: None,
            wave_version: 43,
            ..published
        };
        monitor.publish(&stopped, Some((&waves, &[0; TRACKS])));
        assert_eq!(monitor.status(), Some(stopped));
        let (version, read) = monitor.waveforms().unwrap();
        assert_eq!(version, 43);
        assert!(read.iter().all(Vec::is_empty));
        // A status alone keeps the overview
        monitor.publish(
            &LooperStatus {
                layers: 1,
                ..stopped
            },
            None,
        );
        assert_eq!(monitor.wave_version(), 43);
    }

    #[test]
    fn readers_never_see_half_a_status() {
        let monitor = std::sync::Arc::new(LooperMonitor::default());
        let writer = {
            let monitor = monitor.clone();
            std::thread::spawn(move || {
                for i in 0..20_000u64 {
                    let n = i as usize;
                    // Every field from one counter: a torn read mixes them
                    let s = LooperStatus {
                        layers: n,
                        bars: n,
                        ending_bars: n,
                        wave_version: i,
                        max_samples: n,
                        ..status()
                    };
                    monitor.publish(&s, None);
                }
            })
        };
        let mut seen = 0;
        while !writer.is_finished() {
            if let Some(s) = monitor.status() {
                assert_eq!(s.layers, s.bars);
                assert_eq!(s.bars, s.ending_bars);
                assert_eq!(s.wave_version as usize, s.max_samples);
                seen += 1;
            }
        }
        writer.join().unwrap();
        assert!(seen > 0 || monitor.status().is_some());
    }
}
