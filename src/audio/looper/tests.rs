use super::*;

/// What the tests read of the looper and its loops (the UI reads the
/// status)
impl Looper {
    /// State of the selected track
    fn state(&self) -> LooperState {
        self.track().state
    }

    /// Loop length of the selected track in seconds (while recording: the
    /// length so far)
    fn loop_length_seconds(&self) -> f32 {
        self.track().shown_length() as f32 / self.sample_rate
    }

    /// Where the selected track plays, 0 when stopped
    fn position_seconds(&self) -> f32 {
        self.track().position() as f32 / self.sample_rate
    }

    fn layer_count(&self) -> usize {
        self.track().layers.len()
    }

    /// Overdubs on top of the selected track's recording
    fn overdub_count(&self) -> usize {
        self.layer_count().saturating_sub(1)
    }

    fn half_speed(&self) -> bool {
        self.half_speed
    }

    fn muted(&self, track: usize) -> bool {
        self.tracks.get(track).is_some_and(|t| t.muted)
    }

    /// Overview of the selected loop (see [`Looper::fill_waveform`]),
    /// empty without a loop
    fn waveform(&self) -> Vec<f32> {
        let mut wave = [0.0; WAVE_POINTS];
        let len = self.fill_waveform(self.selected, &mut wave);
        wave[..len].to_vec()
    }

    /// Longest of [`LENGTH_BARS`] a recording at `bpm` in the bars of the
    /// settings can last
    fn longest_length(&self, bpm: f32) -> u8 {
        longest_length(
            self.sample_rate,
            self.max_samples,
            bpm,
            self.settings.beats_per_bar,
        )
    }
}

impl LoopAudio {
    /// One loop on the first track, at full level
    pub(crate) fn single(
        frames: Vec<f32>,
        sample_rate: u32,
        bpm: f32,
        beats_per_bar: u8,
        bars: usize,
    ) -> Self {
        Self {
            tracks: vec![TrackAudio {
                track: 0,
                frames,
                level: 1.0,
                muted: false,
            }],
            sample_rate,
            bpm,
            beats_per_bar,
            bars,
            base: 0,
        }
    }
}

/// Left output for `value` on the left and `value / 2` on the right;
/// checks that the right side follows
fn run(looper: &mut Looper, value: f32, n: usize) -> Vec<f32> {
    let mut left = vec![value; n];
    let mut right = vec![value / 2.0; n];
    looper.process(&mut left, &mut right);
    for (l, r) in left.iter().zip(&right) {
        assert!((l / 2.0 - r).abs() < 1e-6);
    }
    left
}

#[test]
fn records_then_plays_the_loop() {
    let mut looper = Looper::new(1000.0);
    looper.record();
    assert_eq!(looper.state(), LooperState::Recording);
    run(&mut looper, 0.5, 100);

    looper.play();
    assert_eq!(looper.state(), LooperState::Playing);
    assert_eq!(looper.loop_length_seconds(), 0.1);
    // Silence in, loop out
    assert!(run(&mut looper, 0.0, 250).iter().all(|&s| s == 0.5));
}

#[test]
fn overdub_adds_a_layer_and_undo_removes_it() {
    let mut looper = Looper::new(1000.0);
    looper.record();
    run(&mut looper, 0.5, 100);
    looper.play();
    run(&mut looper, 0.0, 30);

    looper.overdub();
    assert_eq!(looper.state(), LooperState::Overdubbing);
    assert_eq!(looper.overdub_count(), 1);
    assert_eq!(looper.position_seconds(), 0.03); // playhead kept
    run(&mut looper, 0.25, 100);

    looper.play();
    let out = run(&mut looper, 0.0, 100);
    assert!(out
        .iter()
        .all(|&s| (s - (0.5 + 0.25 * OVERDUB_GAIN)).abs() < 1e-6));

    looper.undo();
    assert!(run(&mut looper, 0.0, 100).iter().all(|&s| s == 0.5));
}

#[test]
fn recording_stops_when_the_buffer_is_full() {
    let mut looper = Looper::new(10.0); // 1800 samples max
    looper.record();
    let out = run(&mut looper, 1.0, 2000);
    assert_eq!(looper.state(), LooperState::Playing);
    assert_eq!(looper.loop_length_seconds(), MAX_LOOP_SECONDS);
    assert!(out.iter().all(|&s| s >= 1.0)); // every sample written
}

#[test]
fn control_prepares_and_frees_layers_outside_the_lock() {
    let looper = Mutex::new(Looper::new(1000.0));
    Looper::control(&looper, |l| l.record());
    // The next layer is ready, the recording has its own
    assert!(looper.locked().spare.is_none());
    Looper::control(&looper, |l| {
        assert!(l.spare.is_some());
        l.play();
        l.overdub();
    });
    Looper::control(&looper, |l| l.undo());
    let l = looper.locked();
    assert_eq!(l.layer_count(), 1);
    assert!(l.garbage.is_empty());
    assert!(l.spare.is_some());
}

#[test]
fn cycle_walks_through_the_states() {
    let mut looper = Looper::new(1000.0);
    looper.cycle();
    assert_eq!(looper.state(), LooperState::Recording);
    run(&mut looper, 0.1, 10);
    looper.cycle();
    assert_eq!(looper.state(), LooperState::Playing);
    looper.cycle();
    assert_eq!(looper.state(), LooperState::Overdubbing);
    looper.cycle();
    assert_eq!(looper.state(), LooperState::Playing);
}

/// 1000 Hz, 120 BPM in 4/4: beats of 500 samples, bars of 2000, a
/// snap of 62 samples
/// 1000 Hz with a 30 s buffer (the tests of lengths were worked out on it)
fn timed(settings: LooperSettings) -> Looper {
    let mut looper = Looper::new(1000.0);
    looper.max_samples = 30_000;
    looper.set_tempo(120.0);
    looper.set_settings(settings);
    looper
}

/// 48 kHz, 120 BPM in 4/4: beats of 24000 samples, bars of 96000 (the
/// click is a 1–1.6 kHz sine: too high for 1000 Hz)
fn clicking(settings: LooperSettings) -> Looper {
    let mut looper = Looper::new(48000.0);
    looper.set_tempo(120.0);
    looper.set_settings(settings);
    looper
}

fn quantized() -> LooperSettings {
    LooperSettings {
        quantize: true,
        click_level: 0.0,
        ..LooperSettings::default()
    }
}

/// Output (left) for `input` on both sides
fn feed(looper: &mut Looper, input: impl Iterator<Item = f32>) -> Vec<f32> {
    let mut left: Vec<f32> = input.collect();
    let mut right = left.clone();
    looper.process(&mut left, &mut right);
    left
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |m, s| m.max(s.abs()))
}

#[test]
fn beats_and_bars_in_samples() {
    assert_eq!(beat_samples(48000.0, 100.0), 28800);
    assert_eq!(beat_samples(44100.0, 120.0), 22050);
    // Out of range tempos are clamped
    assert_eq!(beat_samples(48000.0, 1000.0), 12000);
    let mut looper = Looper::new(48000.0);
    looper.set_tempo(100.0);
    looper.set_settings(LooperSettings {
        count_in: true,
        ..LooperSettings::default()
    });
    looper.record();
    // The count-in is one bar: 4 beats of 0.6 s
    assert_eq!(looper.bar_length, 4 * 28800);
    assert_eq!(looper.beats_per_bar(), 4);
}

#[test]
fn recordings_round_to_whole_bars() {
    // Up to the end of the bar
    assert_eq!(quantized_length(2500, 2000, 62), 4000);
    assert_eq!(quantized_length(4063, 2000, 62), 6000);
    assert_eq!(quantized_length(4000, 2000, 62), 4000);
    // Just after a bar line: back to it
    assert_eq!(quantized_length(4030, 2000, 62), 4000);
    assert_eq!(quantized_length(4062, 2000, 62), 4000);
    // One bar at least
    assert_eq!(quantized_length(30, 2000, 62), 2000);
    assert_eq!(quantized_length(0, 2000, 62), 2000);
    let looper = timed(quantized());
    assert_eq!(looper.snap_samples(), 62);
    // Slow tempos: the snap stays short
    let mut slow = Looper::new(48000.0);
    slow.set_tempo(40.0);
    slow.record();
    assert_eq!(slow.snap_samples(), 4800);
}

#[test]
fn count_in_clicks_one_bar_then_records_on_the_downbeat() {
    let mut looper = clicking(LooperSettings {
        count_in: true,
        click_level: 1.0,
        ..LooperSettings::default()
    });
    looper.record();
    assert_eq!(looper.state(), LooperState::CountIn);
    assert_eq!(looper.beat(), Some((0, 1)));
    assert_eq!(looper.loop_length_seconds(), 0.0);
    let out = feed(&mut looper, std::iter::repeat_n(0.0, 96000));
    assert_eq!(looper.state(), LooperState::CountIn);
    assert_eq!(looper.beat(), Some((0, 4)));
    // A click on each beat, the first one louder
    let beats: Vec<f32> = out.chunks(24000).map(|beat| peak(&beat[..2000])).collect();
    assert_eq!(beats.len(), 4);
    assert!(beats.iter().all(|&p| p > 0.1));
    assert!(beats[0] > beats[1] * 1.2);
    assert_eq!(peak(&out[2000..24000]), 0.0);

    // The next frame is the first one recorded
    feed(&mut looper, (0..100).map(|i| 1.0 + i as f32));
    assert_eq!(looper.state(), LooperState::Recording);
    assert_eq!(looper.beat(), Some((1, 1)));
    looper.play();
    let out = feed(&mut looper, std::iter::repeat_n(0.0, 100));
    assert_eq!(out[0], 1.0);
    assert_eq!(out[99], 100.0);
}

#[test]
fn record_again_during_the_count_in_cancels_it() {
    let mut looper = timed(LooperSettings {
        count_in: true,
        ..LooperSettings::default()
    });
    looper.record();
    feed(&mut looper, std::iter::repeat_n(0.5, 700));
    assert_eq!(looper.beat(), Some((0, 2)));
    looper.record();
    assert_eq!(looper.state(), LooperState::Stopped);
    assert_eq!(looper.layer_count(), 0);
    // Nothing gets recorded afterwards
    feed(&mut looper, std::iter::repeat_n(0.5, 3000));
    assert_eq!(looper.loop_length_seconds(), 0.0);

    // The footswitch too
    looper.cycle();
    assert_eq!(looper.state(), LooperState::CountIn);
    looper.cycle();
    assert_eq!(looper.state(), LooperState::Stopped);
}

#[test]
fn quantized_stop_records_to_the_end_of_the_bar() {
    let mut looper = timed(quantized());
    looper.record();
    feed(&mut looper, std::iter::repeat_n(0.5, 2500));
    looper.play();
    assert_eq!(looper.state(), LooperState::Recording);
    assert!(looper.ending());
    feed(&mut looper, std::iter::repeat_n(0.25, 1500));
    assert_eq!(looper.state(), LooperState::Recording);
    // The frame after the bar is the loop's first one
    let out = feed(&mut looper, std::iter::repeat_n(0.0, 10));
    assert_eq!(looper.state(), LooperState::Playing);
    assert_eq!(out[0], 0.5);
    assert_eq!(looper.loop_length_seconds(), 4.0);
    assert_eq!(looper.loop_bars(), 2);
    assert_eq!(looper.beat(), Some((1, 1)));
    assert!(!looper.ending());

    // Overdubs keep the length
    looper.overdub();
    feed(&mut looper, std::iter::repeat_n(0.1, 5000));
    looper.play();
    assert_eq!(looper.loop_length_seconds(), 4.0);
}

#[test]
fn quantized_stop_just_after_a_bar_line_snaps_back_to_it() {
    let mut looper = timed(quantized());
    looper.record();
    let input = (0..4030).map(|i| i as f32);
    feed(&mut looper, input);
    looper.play();
    assert_eq!(looper.state(), LooperState::Playing);
    assert_eq!(looper.loop_length_seconds(), 4.0);
    // Already 30 frames into the next pass: playing goes on from there
    assert_eq!(looper.position_seconds(), 0.03);
    let out = feed(&mut looper, std::iter::repeat_n(0.0, 1));
    assert_eq!(out[0], 30.0);
}

#[test]
fn quantized_stop_and_overdub_wait_for_the_bar() {
    let mut looper = timed(quantized());
    looper.record();
    feed(&mut looper, std::iter::repeat_n(0.5, 300));
    looper.stop();
    assert_eq!(looper.state(), LooperState::Recording);
    feed(&mut looper, std::iter::repeat_n(0.5, 1701));
    assert_eq!(looper.state(), LooperState::Stopped);
    assert_eq!(looper.loop_length_seconds(), 2.0);

    looper.record();
    feed(&mut looper, std::iter::repeat_n(0.5, 300));
    looper.overdub();
    feed(&mut looper, std::iter::repeat_n(0.5, 1701));
    assert_eq!(looper.state(), LooperState::Overdubbing);
    assert_eq!(looper.overdub_count(), 1);
}

fn fixed(bars: u8) -> LooperSettings {
    LooperSettings {
        length_bars: bars,
        click_level: 0.0,
        ..LooperSettings::default()
    }
}

#[test]
fn fixed_lengths_fit_the_buffer_or_get_shorter() {
    // 30 000 samples at 1000 Hz: bars of 4000 (60 BPM) fit 7 times
    assert_eq!(fitting_bars(8, 4000, 30000), 4);
    assert_eq!(fitting_bars(4, 4000, 30000), 4);
    assert_eq!(fitting_bars(2, 4000, 30000), 2);
    assert_eq!(fitting_bars(8, 3750, 30000), 8);
    // Free stays free, and a bar longer than the buffer leaves Free
    assert_eq!(fitting_bars(0, 4000, 30000), 0);
    assert_eq!(fitting_bars(1, 30001, 30000), 0);
    let mut looper = timed(fixed(8));
    assert_eq!(looper.longest_length(120.0), 8);
    assert_eq!(looper.longest_length(60.0), 4);
    // 12/8 at 40 BPM: bars of 18 s
    looper.set_settings(LooperSettings {
        beats_per_bar: 12,
        ..fixed(8)
    });
    assert_eq!(looper.longest_length(40.0), 1);
    // The setting is kept as asked (within the lengths offered)
    assert_eq!(looper.settings().length_bars, 8);
    looper.set_settings(fixed(3));
    assert_eq!(looper.settings().length_bars, 2);
    looper.set_settings(fixed(200));
    assert_eq!(looper.settings().length_bars, 8);
}

#[test]
fn a_fixed_length_ends_the_recording_on_its_last_bar_line() {
    let mut looper = timed(fixed(2));
    looper.record();
    assert!(looper.ending());
    assert_eq!(looper.ending_bars(), 2);
    feed(&mut looper, (0..3999).map(|i| 1.0 + i as f32));
    assert_eq!(looper.state(), LooperState::Recording);
    assert_eq!(looper.beat(), Some((2, 4)));
    // The last frame of bar 2 is recorded, the next one plays the loop
    let out = feed(&mut looper, [4000.0, 0.0, 0.0].into_iter());
    assert_eq!(out[0], 4000.0);
    assert_eq!(looper.state(), LooperState::Playing);
    assert_eq!(out[1], 1.0);
    assert_eq!(out[2], 2.0);
    assert_eq!(looper.loop_length_seconds(), 4.0);
    assert_eq!(looper.loop_bars(), 2);
    assert!(!looper.ending());

    // Overdubs keep the length
    looper.overdub();
    feed(&mut looper, std::iter::repeat_n(0.1, 9000));
    looper.play();
    assert_eq!(looper.loop_length_seconds(), 4.0);
    assert_eq!(looper.overdub_count(), 1);
}

#[test]
fn a_fixed_length_counts_from_the_downbeat_after_the_count_in() {
    let mut looper = timed(LooperSettings {
        count_in: true,
        click: true,
        ..fixed(1)
    });
    looper.record();
    assert_eq!(looper.state(), LooperState::CountIn);
    feed(&mut looper, std::iter::repeat_n(9.0, 2000));
    assert_eq!(looper.state(), LooperState::CountIn);
    feed(&mut looper, (0..2000).map(|i| 1.0 + i as f32));
    assert_eq!(looper.state(), LooperState::Recording);
    let out = feed(&mut looper, std::iter::repeat_n(0.0, 2));
    assert_eq!(looper.state(), LooperState::Playing);
    assert_eq!(out, vec![1.0, 2.0]);
    assert_eq!(looper.loop_length_seconds(), 2.0);
}

#[test]
fn a_fixed_length_too_long_for_the_buffer_is_shortened() {
    // 60 BPM: 8 bars would last 32 s, 4 bars (16 s) fit
    let mut looper = timed(fixed(8));
    looper.set_tempo(60.0);
    looper.record();
    assert_eq!(looper.ending_bars(), 4);
    feed(&mut looper, std::iter::repeat_n(0.5, 16001));
    assert_eq!(looper.state(), LooperState::Playing);
    assert_eq!(looper.loop_length_seconds(), 16.0);
    assert_eq!(looper.loop_bars(), 4);
    // The lane draws them too
    assert_eq!(looper.status().tracks[0].bars, 4);

    // Not even one bar fits: a free recording, up to the full buffer
    let mut looper = Looper::new(1000.0);
    looper.set_tempo(40.0);
    looper.set_settings(LooperSettings {
        beats_per_bar: 12,
        ..fixed(1)
    });
    looper.max_samples = 10000;
    looper.record();
    assert!(!looper.ending());
    feed(&mut looper, std::iter::repeat_n(0.5, 500));
    looper.play();
    assert_eq!(looper.loop_length_seconds(), 0.5);
}

#[test]
fn keys_during_a_fixed_length_choose_what_follows_it() {
    // Play: nothing changes, the loop plays at the end
    let mut looper = timed(fixed(1));
    looper.record();
    feed(&mut looper, std::iter::repeat_n(0.5, 500));
    looper.cycle();
    assert_eq!(looper.state(), LooperState::Recording);
    feed(&mut looper, std::iter::repeat_n(0.5, 1501));
    assert_eq!(looper.state(), LooperState::Playing);
    assert_eq!(looper.loop_length_seconds(), 2.0);

    // Stop: stopped at the end
    looper.record();
    feed(&mut looper, std::iter::repeat_n(0.5, 500));
    looper.stop();
    assert_eq!(looper.state(), LooperState::Recording);
    feed(&mut looper, std::iter::repeat_n(0.5, 1501));
    assert_eq!(looper.state(), LooperState::Stopped);
    assert_eq!(looper.loop_length_seconds(), 2.0);

    // Overdub: overdubbing from the end
    looper.record();
    feed(&mut looper, std::iter::repeat_n(0.5, 500));
    looper.overdub();
    feed(&mut looper, std::iter::repeat_n(0.5, 1501));
    assert_eq!(looper.state(), LooperState::Overdubbing);
    assert_eq!(looper.overdub_count(), 1);

    // Record again: starts over with the full length
    looper.record();
    feed(&mut looper, std::iter::repeat_n(0.5, 1500));
    looper.record();
    feed(&mut looper, std::iter::repeat_n(0.5, 1999));
    assert_eq!(looper.state(), LooperState::Recording);
}

#[test]
fn sessions_without_a_length_load_as_free() {
    let settings: LooperSettings =
        serde_json::from_str(r#"{"beats_per_bar":3,"count_in":true}"#).unwrap();
    assert_eq!(settings.length_bars, 0);
    assert_eq!(settings.beats_per_bar, 3);
}

#[test]
fn the_click_is_heard_but_not_recorded() {
    let mut looper = clicking(LooperSettings {
        click_level: 1.0,
        ..LooperSettings::default()
    });
    looper.record();
    looper.click(true);
    let out = feed(&mut looper, std::iter::repeat_n(0.0, 4000));
    assert!(peak(&out[..2000]) > 0.1);
    looper.play();
    assert!(feed(&mut looper, std::iter::repeat_n(0.0, 4000))
        .iter()
        .all(|&s| s == 0.0));
}

#[test]
fn settings_stay_in_range_and_survive_a_sample_rate_change() {
    let mut looper = Looper::new(1000.0);
    looper.set_settings(LooperSettings {
        beats_per_bar: 40,
        click_level: f32::NAN,
        quantize: true,
        ..LooperSettings::default()
    });
    assert_eq!(looper.settings().beats_per_bar, MAX_BEATS_PER_BAR);
    assert_eq!(looper.settings().click_level, 0.5);
    looper.set_tempo(90.0);
    let looper = looper.with_sample_rate(48000.0);
    assert!(looper.settings().quantize);
    assert_eq!(looper.bpm, 90.0);
    // Older sessions have no looper settings
    let old: LooperSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(old, LooperSettings::default());
}

#[test]
fn the_metronome_clicks_every_beat_and_accents_the_bar() {
    let mut looper = clicking(LooperSettings {
        click: true,
        click_level: 1.0,
        ..LooperSettings::default()
    });
    looper.record();
    // Recording: one click per beat, the first of the bar louder
    let out = feed(&mut looper, std::iter::repeat_n(0.0, 2 * 96000));
    let beats: Vec<f32> = out.chunks(24000).map(|b| peak(&b[..2000])).collect();
    assert_eq!(beats.len(), 8);
    assert!(beats.iter().all(|&p| p > 0.1));
    assert!(beats[0] > beats[1] * 1.2 && beats[4] > beats[3] * 1.2);
    assert_eq!(peak(&out[2000..24000]), 0.0);
    // The click implies whole bars: a stop in bar 3 ends it
    feed(&mut looper, std::iter::repeat_n(0.0, 5000));
    looper.play();
    assert!(looper.ending());
    feed(&mut looper, std::iter::repeat_n(0.0, 91001));
    assert_eq!(looper.state(), LooperState::Playing);
    assert_eq!(looper.loop_bars(), 3);
    // Playing: the accent comes back with the loop
    let out = feed(&mut looper, std::iter::repeat_n(0.0, 3 * 96000));
    let bars: Vec<f32> = out.chunks(96000).map(|b| peak(&b[..2000])).collect();
    assert!(bars.iter().all(|&p| p > 0.9));
    assert!(peak(&out[24000..26000]) < 0.7);

    // Switched off: silence
    looper.set_settings(LooperSettings {
        click: false,
        ..looper.settings()
    });
    // (after the click already running)
    assert_eq!(
        peak(&feed(&mut looper, std::iter::repeat_n(0.0, 96000))[2000..]),
        0.0
    );
}

#[test]
fn overdub_from_a_stop_counts_in_play_does_not() {
    let mut looper = timed(LooperSettings {
        count_in: true,
        click_level: 0.0,
        ..LooperSettings::default()
    });
    looper.record();
    feed(&mut looper, std::iter::repeat_n(0.0, 2000));
    feed(&mut looper, std::iter::repeat_n(0.5, 2000));
    looper.stop();
    assert_eq!(looper.state(), LooperState::Stopped);

    // Play: at once
    looper.play();
    assert_eq!(looper.state(), LooperState::Playing);
    looper.stop();

    // Overdub: a bar of clicks first, the loop silent meanwhile
    looper.overdub();
    assert_eq!(looper.state(), LooperState::CountIn);
    assert_eq!(looper.layer_count(), 1);
    let out = feed(&mut looper, std::iter::repeat_n(0.25, 2000));
    assert!(out.iter().all(|&s| s == 0.25));
    feed(&mut looper, std::iter::repeat_n(0.25, 1));
    assert_eq!(looper.state(), LooperState::Overdubbing);
    assert_eq!(looper.overdub_count(), 1);
    assert_eq!(looper.position_seconds(), 0.001);

    // Cancelled, the loop stays
    looper.stop();
    looper.overdub();
    looper.play();
    assert_eq!(looper.state(), LooperState::Stopped);
    assert_eq!(looper.loop_length_seconds(), 2.0);
    // From playing, the overdub starts at once
    looper.play();
    looper.overdub();
    assert_eq!(looper.state(), LooperState::Overdubbing);
}

#[test]
fn undo_does_nothing_during_a_count_in() {
    let mut looper = timed(LooperSettings {
        count_in: true,
        click_level: 0.0,
        ..LooperSettings::default()
    });
    // Before a first recording: nothing to undo, the count-in goes on
    looper.record();
    looper.undo();
    assert_eq!(looper.state(), LooperState::CountIn);
    feed(&mut looper, std::iter::repeat_n(0.0, 2001));
    assert_eq!(looper.state(), LooperState::Recording);
    feed(&mut looper, std::iter::repeat_n(0.5, 1999));
    looper.play();
    looper.overdub();
    feed(&mut looper, std::iter::repeat_n(0.25, 2000));
    looper.stop();
    assert_eq!(looper.overdub_count(), 1);

    // Before an overdub from a stop: the overdub already made stays
    looper.overdub();
    assert_eq!(looper.state(), LooperState::CountIn);
    looper.undo();
    assert_eq!(looper.state(), LooperState::CountIn);
    assert_eq!(looper.overdub_count(), 1);
    feed(&mut looper, std::iter::repeat_n(0.0, 2001));
    assert_eq!(looper.state(), LooperState::Overdubbing);
    assert_eq!(looper.overdub_count(), 2);
}

#[test]
fn multiply_repeats_the_loop_and_overdubs_span_it() {
    let mut looper = Looper::new(1000.0);
    looper.record();
    feed(&mut looper, (0..100).map(|i| i as f32));
    looper.play();
    assert!(looper.multiply(2));
    assert_eq!(looper.loop_length_seconds(), 0.2);
    let out = feed(&mut looper, std::iter::repeat_n(0.0, 200));
    assert_eq!(out[150], 50.0);
    // An overdub on the second half only
    feed(&mut looper, std::iter::repeat_n(0.0, 100));
    looper.overdub();
    feed(&mut looper, std::iter::repeat_n(1.0, 100));
    looper.play();
    let out = feed(&mut looper, std::iter::repeat_n(0.0, 200));
    assert_eq!(out[50], 50.0);
    assert_eq!(out[150], 50.0 + OVERDUB_GAIN);
    // Too long for the buffer (3 minutes)
    assert!(!looper.multiply(1000));
    assert!(looper.multiply(3));
    assert_eq!(looper.loop_length_seconds(), 0.6);
    // Nothing to multiply
    looper.clear();
    assert!(!looper.multiply(2));
}

#[test]
fn with_all_layers_used_the_last_one_unfolds_before_an_overdub() {
    let mut looper = Looper::new(1000.0);
    looper.max_layers = 1;
    looper.record();
    feed(&mut looper, (0..100).map(|i| i as f32));
    looper.play();
    looper.multiply(2);
    feed(&mut looper, std::iter::repeat_n(0.0, 100));
    looper.overdub();
    assert_eq!(looper.layer_count(), 1);
    feed(&mut looper, std::iter::repeat_n(1.0, 100));
    looper.play();
    let out = feed(&mut looper, std::iter::repeat_n(0.0, 200));
    // The overdub went into the second repeat only
    assert_eq!(out[10], 10.0);
    assert_eq!(out[110], 10.0 + OVERDUB_GAIN);
}

#[test]
fn half_speed_plays_an_octave_down_and_overdubs_at_full_speed() {
    let mut looper = Looper::new(1000.0);
    looper.record();
    feed(&mut looper, (0..100).map(|i| i as f32));
    looper.play();
    looper.set_half_speed(true);
    let out = feed(&mut looper, std::iter::repeat_n(0.0, 200));
    // Twice as long, halfway frames in between
    assert_eq!(&out[..4], &[0.0, 0.5, 1.0, 1.5]);
    assert_eq!(out[199], 99.0 / 2.0); // back between the last and the first
    assert_eq!(looper.position_seconds(), 0.0);
    assert!(looper.status().half_speed);
    // An overdub goes back to full speed
    looper.overdub();
    assert_eq!(looper.state(), LooperState::Overdubbing);
    assert!(!looper.half_speed());
    // Half speed while overdubbing keeps the overdub and plays on
    looper.set_half_speed(true);
    assert_eq!(looper.state(), LooperState::Playing);
    // A new recording is at full speed
    looper.record();
    assert!(!looper.half_speed());
}

#[test]
fn half_speed_asked_before_an_overdub_starts_is_dropped() {
    let mut looper = timed(LooperSettings {
        count_in: true,
        click_level: 0.0,
        ..LooperSettings::default()
    });
    looper.record();
    feed(&mut looper, std::iter::repeat_n(0.0, 2001));
    feed(&mut looper, std::iter::repeat_n(0.5, 1999));
    looper.stop();

    // During the count-in of an overdub
    looper.overdub();
    looper.set_half_speed(true);
    feed(&mut looper, std::iter::repeat_n(0.0, 2001));
    assert_eq!(looper.state(), LooperState::Overdubbing);
    assert!(!looper.half_speed());
    feed(&mut looper, std::iter::repeat_n(0.0, 999));
    assert_eq!(looper.position_seconds(), 1.0);

    // During a recording that goes on into an overdub
    looper.set_settings(LooperSettings {
        click_level: 0.0,
        ..LooperSettings::default()
    });
    looper.record();
    feed(&mut looper, std::iter::repeat_n(0.5, 100));
    looper.set_half_speed(true);
    looper.overdub();
    assert_eq!(looper.state(), LooperState::Overdubbing);
    assert!(!looper.half_speed());
    feed(&mut looper, std::iter::repeat_n(0.0, 50));
    assert_eq!(looper.position_seconds(), 0.05);
}

#[test]
fn the_monitor_follows_the_looper() {
    let looper = Mutex::new(Looper::new(1000.0)); // 30000 frames max
    let monitor = looper.locked().monitor();
    Looper::control(&looper, |l| l.record());
    assert_eq!(
        monitor.status().unwrap().tracks[0].state,
        LooperState::Recording
    );
    // A recording's overview: at most every 40 ms (40 frames here)
    let mut l = looper.locked();
    run(&mut l, 0.5, 10);
    let early = monitor.waveforms().unwrap().0;
    run(&mut l, 0.5, 10);
    assert_eq!(monitor.waveforms().unwrap().0, early);
    run(&mut l, 0.5, 40);
    assert_eq!(monitor.waveforms().unwrap().0, l.status().wave_version);
    run(&mut l, 0.25, 940);
    l.play();
    run(&mut l, 0.0, 10);
    // Every block: the same status as the looper's, and its overview
    assert_eq!(monitor.status(), Some(l.status()));
    let (version, waves) = monitor.waveforms().unwrap();
    assert_eq!(
        (version, &waves[0]),
        (l.status().wave_version, &l.waveform())
    );
    // Settings and a new sample rate show at once
    let settings = LooperSettings {
        beats_per_bar: 3,
        ..l.settings()
    };
    l.set_settings(settings);
    assert_eq!(monitor.status().unwrap().next_beats_per_bar, 3);
    let at_2000 = l.with_sample_rate(2000.0);
    assert_eq!(monitor.status(), Some(at_2000.status()));
    assert!(monitor.waveforms().unwrap().1.iter().all(Vec::is_empty));
    assert!(Arc::ptr_eq(&monitor, &at_2000.monitor()));
}

#[test]
fn the_waveform_follows_the_loop() {
    let mut looper = Looper::new(1000.0); // 30000 frames max
    assert!(looper.waveform().is_empty());
    looper.record();
    let version = looper.status().wave_version;
    feed(
        &mut looper,
        (0..3000).map(|i| if i < 1500 { 0.5 } else { 0.25 }),
    );
    assert!(looper.status().wave_version > version);
    // While recording: what was recorded so far, across
    let wave = looper.waveform();
    assert_eq!(wave.len(), WAVE_POINTS);
    assert_eq!(wave[0], 0.5);
    assert_eq!(wave[WAVE_POINTS - 1], 0.25);
    looper.play();
    let wave = looper.waveform();
    assert_eq!(wave[10], 0.5);
    assert_eq!(wave[200], 0.25);
    // Played over, unchanged: no new version
    feed(&mut looper, std::iter::repeat_n(0.0, 3000));
    let version = looper.status().wave_version;
    feed(&mut looper, std::iter::repeat_n(0.0, 3000));
    assert_eq!(looper.status().wave_version, version);
    assert_eq!(looper.waveform()[10], 0.5);
    // An overdub shows as it is played
    looper.overdub();
    feed(&mut looper, std::iter::repeat_n(0.5, 3000));
    assert!((looper.waveform()[10] - (0.5 + 0.5 * OVERDUB_GAIN)).abs() < 1e-6);
    looper.play();
    feed(&mut looper, std::iter::repeat_n(0.0, 3000));
    assert!((looper.waveform()[10] - (0.5 + 0.5 * OVERDUB_GAIN)).abs() < 1e-6);
    // Undone: shows on the next pass. Multiplied: twice across
    looper.undo();
    feed(&mut looper, std::iter::repeat_n(0.0, 3000));
    assert_eq!(looper.waveform()[10], 0.5);
    looper.multiply(2);
    let wave = looper.waveform();
    assert_eq!(wave[5], 0.5);
    assert_eq!(wave[100], 0.25);
    assert_eq!(wave[133], 0.5);
    looper.clear();
    assert!(looper.waveform().is_empty());
}

#[test]
fn a_save_copies_one_state_of_the_loop() {
    // 10000 frames: three chunks
    let looper = Mutex::new(Looper::new(1000.0));
    Looper::control(&looper, |l| l.record());
    feed(&mut looper.locked(), std::iter::repeat_n(0.5, 10000));
    Looper::control(&looper, |l| {
        l.play();
        l.overdub();
    });
    feed(&mut looper.locked(), std::iter::repeat_n(0.25, 10000));

    // Not during an overdub, nor when it starts during the copy
    assert_eq!(Looper::snapshot(&looper), Err(SnapshotError::Overdubbing));
    Looper::control(&looper, |l| l.play());
    let overdub = |n| {
        if n == 0 {
            Looper::control(&looper, |l| l.overdub());
        }
    };
    assert_eq!(
        Looper::snapshot_once(&looper, overdub),
        Err(SnapshotError::Overdubbing)
    );
    // (that overdub, empty, undone)
    Looper::control(&looper, |l| l.undo());
    let both = 0.5 + 0.25 * OVERDUB_GAIN;
    assert!(Looper::snapshot(&looper).unwrap().tracks[0]
        .frames
        .iter()
        .all(|&s| (s - both).abs() < 1e-6));

    // An undo during the copy: the copy is made again, without the
    // overdub
    let undo = |n| {
        if n == 0 {
            Looper::control(&looper, |l| l.undo());
        }
    };
    assert_eq!(
        Looper::snapshot_once(&looper, undo),
        Err(SnapshotError::Changed)
    );
    let audio = Looper::snapshot(&looper).unwrap();
    assert_eq!(audio.tracks[0].frames.len(), 2 * 10000);
    assert!(audio.tracks[0].frames.iter().all(|&s| s == 0.5));
}

#[test]
fn a_saved_loop_loads_back_on_its_bars() {
    let looper = Mutex::new(timed(quantized()));
    assert_eq!(Looper::snapshot(&looper), Err(SnapshotError::NoLoop));
    Looper::control(&looper, |l| {
        l.set_level(0.5);
        l.record();
    });
    feed(&mut looper.locked(), (0..3990).map(|i| i as f32 / 4000.0));
    // Still recording
    assert_eq!(Looper::snapshot(&looper), Err(SnapshotError::NoLoop));
    Looper::control(&looper, |l| l.play());
    feed(&mut looper.locked(), std::iter::repeat_n(0.0, 11));
    let audio = Looper::snapshot(&looper).unwrap();
    assert_eq!(audio.tracks[0].frames.len(), 2 * 4000);
    assert_eq!(audio.sample_rate, 1000);
    assert_eq!((audio.bpm, audio.beats_per_bar, audio.bars), (120.0, 4, 2));
    // Before the level
    assert_eq!(audio.tracks[0].frames[2 * 100], 0.025);

    let other = Mutex::new(Looper::new(1000.0));
    Looper::load(&other, &audio).unwrap();
    let mut l = other.locked();
    assert_eq!(l.state(), LooperState::Stopped);
    // Room kept for every layer: overdubs never reallocate in the callback
    assert!(l.tracks[0].layers.capacity() >= l.max_layers);
    assert_eq!(l.loop_bars(), 2);
    assert_eq!(l.beats_per_bar(), 4);
    assert_eq!(l.waveform().len(), WAVE_POINTS);
    l.play();
    let out = feed(&mut l, std::iter::repeat_n(0.0, 4000));
    // At the level it was saved with
    assert_eq!(out[100], 0.0125);
    assert_eq!(l.beat(), Some((1, 1)));
    drop(l);

    // At another rate, the loop keeps its bars and its duration
    let other = Mutex::new(Looper::new(1500.0));
    Looper::load(&other, &audio).unwrap();
    let l = other.locked();
    assert_eq!(l.loop_bars(), 2);
    assert_eq!(l.loop_length_seconds(), 4.0);
    assert!((l.tracks[0].mix(150).0 - 0.025).abs() < 1e-4);
    drop(l);

    // Free length (no bars)
    let free = LoopAudio::single(vec![0.1; 2 * 1234], 1000, 90.0, 3, 0);
    Looper::load(&other, &free).unwrap();
    assert_eq!(other.locked().tracks[0].length, 1234 * 3 / 2);
    assert_eq!(other.locked().loop_bars(), 0);
    let empty = LoopAudio::single(vec![], 1000, 90.0, 3, 0);
    assert!(Looper::load(&other, &empty).is_err());
}

#[test]
fn a_loop_longer_than_the_buffer_is_refused() {
    // 1000 Hz, 30 s at most: 16 bars of 2 s are too long
    let looper = Mutex::new(Looper::new(1000.0));
    looper.locked().max_samples = 30_000;
    let long = LoopAudio::single(vec![0.1; 2 * 32000], 1000, 120.0, 4, 16);
    let error = Looper::load(&looper, &long).unwrap_err();
    assert!(error.contains("32.0 s"), "{error}");
    assert_eq!(looper.locked().tracks[0].length, 0);

    // A frame over (rounding): loaded on its bars
    let exact = LoopAudio::single(vec![0.1; 2 * 30001], 1000, 120.0, 4, 15);
    Looper::load(&looper, &exact).unwrap();
    let l = looper.locked();
    assert_eq!(l.tracks[0].length, 30000);
    assert_eq!(l.loop_bars(), 15);
    assert_eq!(l.beats_per_bar(), 4);
}

#[test]
fn the_global_metronome_steps_aside_only_while_the_looper_clicks() {
    let mut looper = clicking(LooperSettings {
        count_in: true,
        ..LooperSettings::default()
    });
    assert!(!looper.clicking());
    // The count-in always clicks
    looper.record();
    assert_eq!(looper.state(), LooperState::CountIn);
    assert!(looper.clicking());
    // Recording without its metronome: the global one plays
    feed(&mut looper, std::iter::repeat_n(0.0, 96001));
    assert_eq!(looper.state(), LooperState::Recording);
    assert!(!looper.clicking());
    // With it, the looper clicks
    looper.set_settings(LooperSettings {
        click: true,
        ..looper.settings()
    });
    assert!(looper.clicking());
    looper.stop();
    feed(&mut looper, std::iter::repeat_n(0.0, 96000));
    assert_eq!(looper.state(), LooperState::Stopped);
    assert!(!looper.clicking());
}

/// Loop of 0.5 with two overdubs of 0.25 and 0.125, playing
fn two_overdubs() -> Looper {
    let mut looper = Looper::new(1000.0);
    looper.record();
    run(&mut looper, 0.5, 100);
    looper.overdub();
    run(&mut looper, 0.25, 100);
    looper.play();
    looper.overdub();
    run(&mut looper, 0.125, 100);
    looper.play();
    assert_eq!(looper.overdub_count(), 2);
    looper
}

fn plays(looper: &mut Looper, expected: f32) -> bool {
    run(looper, 0.0, 100)
        .iter()
        .all(|&s| (s - expected).abs() < 1e-6)
}

#[test]
fn redo_puts_undone_overdubs_back_in_order() {
    let mut looper = two_overdubs();
    let all = 0.5 + 0.375 * OVERDUB_GAIN;
    assert!(plays(&mut looper, all));
    assert!(!looper.can_redo());

    looper.undo();
    looper.undo();
    assert!(plays(&mut looper, 0.5));
    assert!(looper.status().can_redo);

    looper.redo();
    assert_eq!(looper.overdub_count(), 1);
    assert!(plays(&mut looper, 0.5 + 0.25 * OVERDUB_GAIN));
    looper.redo();
    assert!(plays(&mut looper, all));
    assert!(!looper.can_redo());
    // Nothing more to put back
    looper.redo();
    assert_eq!(looper.overdub_count(), 2);
}

#[test]
fn a_new_overdub_recording_or_clear_drops_what_was_undone() {
    let mut looper = two_overdubs();
    looper.undo();
    looper.overdub();
    assert!(!looper.can_redo());
    looper.play();

    looper.undo();
    looper.record();
    assert!(!looper.can_redo());
    run(&mut looper, 0.5, 100);
    looper.play();

    looper.overdub();
    run(&mut looper, 0.25, 100);
    looper.undo();
    assert!(looper.can_redo());
    looper.clear();
    assert!(!looper.can_redo());
}

#[test]
fn redo_while_overdubbing_keeps_the_overdub_and_plays_on() {
    let mut looper = two_overdubs();
    looper.undo();
    looper.overdub();
    run(&mut looper, 0.25, 10);
    looper.undo();
    looper.redo();
    assert_eq!(looper.state(), LooperState::Playing);
    assert_eq!(looper.overdub_count(), 2);
}

#[test]
fn redo_survives_a_stop_and_a_multiply() {
    let mut looper = two_overdubs();
    looper.undo();
    looper.stop();
    assert!(looper.can_redo());
    assert!(looper.multiply(2));
    looper.redo();
    looper.play();
    // The overdub repeats over the doubled loop (once faded in again: it
    // was still fading out)
    assert!(run(&mut looper, 0.0, 200)[20..]
        .iter()
        .all(|&s| (s - (0.5 + 0.375 * OVERDUB_GAIN)).abs() < 1e-6));
}

fn first_note() -> LooperSettings {
    LooperSettings {
        first_note: true,
        ..LooperSettings::default()
    }
}

#[test]
fn first_note_waits_for_the_input_and_keeps_the_pre_roll() {
    let mut looper = timed(first_note());
    looper.record();
    assert_eq!(looper.state(), LooperState::Armed);
    // Noise below the level: still armed, nothing recorded
    feed(
        &mut looper,
        std::iter::repeat_n(FIRST_NOTE_LEVEL / 2.0, 500),
    );
    assert_eq!(looper.state(), LooperState::Armed);
    assert_eq!(looper.loop_length_seconds(), 0.0);

    // The note: recording from the 10 frames (10 ms) before it
    let note: Vec<f32> = (0..90).map(|i| if i < 40 { 0.5 } else { 0.0 }).collect();
    feed(&mut looper, note.into_iter());
    assert_eq!(looper.state(), LooperState::Recording);
    assert_eq!(looper.position_seconds(), 0.1);
    looper.play();
    assert_eq!(looper.loop_length_seconds(), 0.1);

    let out = feed(&mut looper, std::iter::repeat_n(0.0, 100));
    assert!(out[..10]
        .iter()
        .all(|&s| (s - FIRST_NOTE_LEVEL / 2.0).abs() < 1e-6));
    assert!(out[10..50].iter().all(|&s| s == 0.5));
    assert!(out[50..].iter().all(|&s| s == 0.0));
}

#[test]
fn a_note_right_after_arming_has_a_short_pre_roll() {
    let mut looper = timed(first_note());
    looper.record();
    feed(&mut looper, [0.0, 0.0, 0.5].into_iter());
    assert_eq!(looper.state(), LooperState::Recording);
    assert_eq!(looper.position_seconds(), 0.003);
}

#[test]
fn any_key_while_armed_cancels_and_undo_does_nothing() {
    for key in [
        Looper::record,
        Looper::play,
        Looper::stop,
        Looper::overdub,
        Looper::cycle,
    ] {
        let mut looper = timed(first_note());
        looper.record();
        looper.undo();
        assert_eq!(looper.state(), LooperState::Armed);
        key(&mut looper);
        assert_eq!(looper.state(), LooperState::Stopped);
        assert_eq!(looper.layer_count(), 0);
    }
}

#[test]
fn first_note_goes_before_the_count_in_and_keeps_fixed_lengths() {
    // 120 BPM at 1000 Hz: bars of 2000 samples
    let mut looper = timed(LooperSettings {
        count_in: true,
        length_bars: 1,
        click_level: 0.0,
        ..first_note()
    });
    looper.record();
    assert_eq!(looper.state(), LooperState::Armed);
    assert!(!looper.clicking());
    feed(&mut looper, std::iter::repeat_n(0.0, 50));
    feed(&mut looper, std::iter::repeat_n(0.5, 2500));
    assert_eq!(looper.state(), LooperState::Playing);
    assert_eq!(looper.loop_bars(), 1);
}

#[test]
fn loops_last_three_minutes_up_to_48_khz() {
    let status = |rate| Looper::new(rate).status().max_seconds();
    assert_eq!(status(44100.0), MAX_LOOP_SECONDS);
    assert_eq!(status(48000.0), MAX_LOOP_SECONDS);
    // The buffer keeps its size above
    assert_eq!(status(96000.0), MAX_LOOP_SECONDS / 2.0);
}

/// Frames in each layer's buffer
fn buffers(looper: &Looper) -> Vec<usize> {
    looper.tracks[0]
        .layers
        .iter()
        .map(|l| l.frames.len() / 2)
        .collect()
}

#[test]
fn overdubs_get_the_length_of_the_loop_only() {
    let looper = Mutex::new(Looper::new(1000.0));
    let control = |f: fn(&mut Looper)| Looper::control(&looper, f);
    control(|l| l.record());
    run(&mut looper.locked(), 0.5, 100);
    control(|l| l.play());
    control(|l| l.overdub());
    run(&mut looper.locked(), 0.25, 100);
    control(|l| l.play());
    // The recording has the whole buffer, the overdub the loop
    assert_eq!(buffers(&looper.locked()), [180_000, 100]);
    // A recording ended by Overdub takes the overdub spare when it is long
    // enough, else the recording spare
    control(|l| l.record());
    run(&mut looper.locked(), 0.5, 100);
    control(|l| l.overdub());
    assert_eq!(buffers(&looper.locked()), [180_000, 100]);
    control(|l| l.record());
    run(&mut looper.locked(), 0.5, 150);
    control(|l| l.overdub());
    assert_eq!(buffers(&looper.locked()), [180_000, 180_000]);
    // Doubled, the next overdub spans both passes
    control(|l| l.play());
    control(|l| {
        l.multiply(2);
    });
    control(|l| l.overdub());
    run(&mut looper.locked(), 0.125, 300);
    control(|l| l.play());
    let l = looper.locked();
    assert_eq!(buffers(&l)[2], 300);
    assert!(l.spare.as_ref().is_some_and(|s| s.len() == 2 * 180_000));
}

#[test]
fn a_short_last_layer_grows_before_an_overdub_over_a_doubled_loop() {
    let looper = Mutex::new(Looper::new(1000.0));
    looper.locked().max_layers = 2;
    let control = |f: fn(&mut Looper)| Looper::control(&looper, f);
    control(|l| l.record());
    feed(&mut looper.locked(), (0..100).map(|i| i as f32));
    control(|l| l.play());
    control(|l| l.overdub());
    feed(&mut looper.locked(), std::iter::repeat_n(1.0, 100));
    control(|l| l.play());
    control(|l| {
        l.multiply(2);
    });
    // All layers used: the 100-frame overdub must hold 200 now
    control(|l| l.overdub());
    assert_eq!(buffers(&looper.locked()), [180_000, 200]);
    feed(&mut looper.locked(), std::iter::repeat_n(2.0, 200));
    control(|l| l.play());
    let out = feed(&mut looper.locked(), std::iter::repeat_n(0.0, 200));
    let first = OVERDUB_GAIN + 2.0 * OVERDUB_GAIN;
    assert!((out[10] - (10.0 + first)).abs() < 1e-5);
    assert!((out[110] - (10.0 + first)).abs() < 1e-5);
}

#[test]
fn a_loaded_loop_takes_its_own_length() {
    let looper = Mutex::new(Looper::new(1000.0));
    let audio = LoopAudio::single(vec![0.1; 2 * 500], 1000, 120.0, 4, 0);
    Looper::load(&looper, &audio).unwrap();
    assert_eq!(buffers(&looper.locked()), [500]);
}

/// Track 1: a loop of 100 frames at 0.5, playing; track 2 selected
fn one_track_playing() -> Looper {
    let mut looper = Looper::new(1000.0);
    looper.record();
    run(&mut looper, 0.5, 100);
    looper.play();
    looper.select(1);
    looper
}

#[test]
fn a_second_track_lasts_whole_loops_of_the_first() {
    let mut looper = one_track_playing();
    run(&mut looper, 0.0, 30);
    looper.record();
    assert_eq!(looper.state(), LooperState::Recording);
    run(&mut looper, 0.25, 150);
    looper.play();
    // Started 30 frames into the first loop, 150 frames long: two loops
    assert_eq!(looper.tracks[1].length, 200);
    assert_eq!(looper.status().tracks[1].state, LooperState::Playing);
    assert_eq!(looper.status().tracks[0].state, LooperState::Playing);
    // Both heard, the second where it was played over the first
    let out = run(&mut looper, 0.0, 200);
    assert!(out.iter().all(|&s| s >= 0.5 - 1e-6));
    assert!(out.iter().any(|&s| (s - 0.75).abs() < 1e-6));
    // Recorded from frame 30 of the base: what was played there plays there
    let mix = |at: usize| looper.tracks[1].mix(at).0;
    assert_eq!((mix(29), mix(30), mix(179)), (0.0, 0.25, 0.25));
    assert_eq!(mix(180), 0.0);
}

#[test]
fn a_stopped_track_starts_with_the_next_loop() {
    let mut looper = one_track_playing();
    looper.record();
    run(&mut looper, 0.25, 100);
    looper.stop();
    run(&mut looper, 0.0, 20); // faded out
    assert_eq!(looper.status().tracks[1].state, LooperState::Stopped);
    run(&mut looper, 0.0, 30);
    looper.play();
    assert_eq!(looper.state(), LooperState::Cued);
    // Waits for the start of the first loop, then joins it in time
    let out = run(&mut looper, 0.0, 50);
    assert!(out.iter().all(|&s| (s - 0.5).abs() < 1e-6));
    assert_eq!(looper.state(), LooperState::Cued);
    let out = run(&mut looper, 0.0, 50);
    assert_eq!(looper.state(), LooperState::Playing);
    assert!(out[20..].iter().all(|&s| (s - 0.75).abs() < 1e-6));
}

#[test]
fn a_muted_track_plays_on_silent() {
    let mut looper = one_track_playing();
    looper.set_muted(0, true);
    assert!(looper.muted(0));
    let out = run(&mut looper, 0.0, 100);
    // Faded out, not cut
    assert!(out[0] > 0.4);
    assert!(out[20..].iter().all(|&s| s == 0.0));
    assert_eq!(looper.status().tracks[0].state, LooperState::Playing);
    assert!(looper.status().tracks[0].muted);
    looper.set_muted(0, false);
    let out = run(&mut looper, 0.0, 100);
    assert!(out[20..].iter().all(|&s| (s - 0.5).abs() < 1e-6));
}

#[test]
fn play_and_stop_pressed_again_act_on_every_track() {
    let mut looper = one_track_playing();
    looper.record();
    run(&mut looper, 0.25, 100);
    looper.play();
    looper.select(0);
    looper.stop();
    looper.select(1);
    looper.stop();
    run(&mut looper, 0.0, 20);
    // Stop on a stopped track: all stop (nothing else runs here)
    looper.stop();
    assert!(looper
        .status()
        .tracks
        .iter()
        .all(|t| t.state == LooperState::Stopped));
    looper.play();
    assert_eq!(looper.state(), LooperState::Playing);
    // Play on a playing track: the others start with it
    looper.play();
    assert_eq!(looper.status().tracks[0].state, LooperState::Cued);
    run(&mut looper, 0.0, 100);
    assert_eq!(looper.status().tracks[0].state, LooperState::Playing);
}

#[test]
fn clear_on_an_empty_track_clears_them_all() {
    let mut looper = one_track_playing();
    looper.record();
    run(&mut looper, 0.25, 100);
    looper.play();
    looper.clear();
    assert_eq!(looper.tracks[1].length, 0);
    assert_eq!(looper.tracks[0].length, 100);
    looper.clear();
    assert!(looper.tracks.iter().all(|t| t.length == 0));
    // The next loop sets the length again
    looper.record();
    run(&mut looper, 0.5, 70);
    looper.play();
    assert_eq!(looper.tracks[1].length, 70);
}

#[test]
fn one_track_writes_at_a_time() {
    let mut looper = one_track_playing();
    looper.select(0);
    looper.overdub();
    assert_eq!(looper.state(), LooperState::Overdubbing);
    run(&mut looper, 0.25, 10);
    // Recording another track ends the overdub, which plays on
    looper.select(1);
    looper.record();
    assert_eq!(looper.status().tracks[0].state, LooperState::Playing);
    assert_eq!(looper.state(), LooperState::Recording);
}

#[test]
fn half_speed_waits_for_the_tracks_to_be_recorded() {
    let mut looper = one_track_playing();
    looper.record();
    looper.set_half_speed(true);
    assert!(!looper.half_speed());
    run(&mut looper, 0.25, 100);
    looper.play();
    looper.set_half_speed(true);
    assert!(looper.half_speed());
}

#[test]
fn tracks_are_saved_and_loaded_on_their_slots() {
    let looper = Mutex::new(one_track_playing());
    Looper::control(&looper, |l| {
        l.select(2);
        l.set_level(0.5);
        l.record();
    });
    run(&mut looper.locked(), 0.25, 200);
    Looper::control(&looper, |l| {
        l.play();
        l.set_muted(0, true);
    });
    let audio = Looper::snapshot(&looper).unwrap();
    assert_eq!(audio.tracks.len(), 2);
    assert_eq!((audio.tracks[0].track, audio.tracks[1].track), (0, 2));
    assert_eq!(audio.base, 100);
    assert_eq!(audio.tracks[1].frames.len(), 2 * 200);
    assert!((audio.tracks[0].muted, audio.tracks[1].level) == (true, 0.5));
    // The mix as heard: the muted track left out, the level applied
    let mix = audio.mixdown();
    assert_eq!(mix.len(), 2 * 200);
    assert_eq!(mix[0], 0.125);

    let other = Mutex::new(Looper::new(1000.0));
    Looper::load(&other, &audio).unwrap();
    let l = other.locked();
    assert_eq!(
        l.tracks.iter().map(|t| t.length).collect::<Vec<_>>(),
        [100, 0, 200, 0]
    );
    assert!(l.muted(0));
    assert_eq!(l.status().tracks[2].level, 0.5);
    assert_eq!(l.base, 100);
}

#[test]
fn a_loop_started_during_a_count_in_starts_with_it() {
    let mut looper = Looper::new(1000.0);
    looper.set_tempo(120.0);
    looper.record();
    run(&mut looper, 0.5, 100);
    looper.stop();
    run(&mut looper, 0.0, 20);
    looper.set_settings(LooperSettings {
        count_in: true,
        click_level: 0.0,
        ..looper.settings()
    });
    looper.select(1);
    looper.record();
    assert_eq!(looper.state(), LooperState::CountIn);
    looper.select(0);
    looper.play();
    // Waits for the count-in: the bar starts for both
    let mut frames = 0;
    while looper.status().tracks[1].state == LooperState::CountIn && frames < 3000 {
        assert_eq!(looper.state(), LooperState::Cued);
        run(&mut looper, 0.0, 1);
        frames += 1;
    }
    assert!(frames >= 1000, "{frames}");
    assert_eq!(looper.state(), LooperState::Playing);
    assert_eq!(looper.status().tracks[1].state, LooperState::Recording);
    assert_eq!(looper.tracks[0].playhead, looper.grid);
    assert_eq!(looper.tracks[1].playhead % 100, looper.grid);
}

#[test]
fn clearing_the_first_loop_under_a_recording_keeps_its_length() {
    let mut looper = one_track_playing();
    looper.record();
    run(&mut looper, 0.25, 50);
    looper.select(0);
    looper.clear();
    assert_eq!(looper.base, 100);
    looper.select(1);
    run(&mut looper, 0.25, 250);
    looper.play();
    // Three loops of the length track 1 set
    assert_eq!(looper.tracks[1].length, 300);
}

#[test]
fn the_mixdown_stays_within_the_buffer() {
    let track = |frames: usize| TrackAudio {
        track: 0,
        frames: vec![0.5; 2 * frames],
        level: 1.0,
        muted: false,
    };
    let mix = |lengths: &[usize]| LoopAudio {
        tracks: lengths.iter().map(|&n| track(n)).collect(),
        ..LoopAudio::single(Vec::new(), 1000, 120.0, 4, 0)
    };
    // 3 and 4 loops of 100: together after 1200 frames
    assert_eq!(mix(&[300, 400]).mixdown().len(), 2 * 1200);
    // Together only after more than 3 minutes: the longest
    assert_eq!(mix(&[90_000, 120_000]).mixdown().len(), 2 * 120_000);
}

#[test]
fn undo_on_a_cued_overdub_cancels_only_it() {
    let mut looper = one_track_playing();
    looper.record();
    run(&mut looper, 0.25, 100);
    looper.play();
    looper.overdub();
    run(&mut looper, 0.25, 100);
    looper.play();
    assert_eq!(looper.layer_count(), 2);
    looper.stop();
    run(&mut looper, 0.0, 20);
    looper.overdub();
    assert_eq!(looper.state(), LooperState::Cued);
    looper.undo();
    // The overdub already recorded stays
    assert_eq!(looper.layer_count(), 2);
    let mut frames = 0;
    while looper.state() == LooperState::Cued && frames < 300 {
        run(&mut looper, 0.0, 1);
        frames += 1;
    }
    assert_eq!(looper.state(), LooperState::Playing);
    assert_eq!(looper.layer_count(), 2);
}
