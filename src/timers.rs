//! The timers of the main loop: UI poll, system monitor, audio watch and alive file

use super::status::{show_chain_error, STATUS_ACTION_SECONDS, STATUS_SECONDS};
use super::*;
use pedalboard::audio::TunerDisplay;

/// UI refresh / polling period
const POLL_MS: u64 = 50;

/// The tuner reports twenty times a second while it runs: nothing for this
/// long (audio stopped) clears the note
const TUNER_STALE: Duration = Duration::from_millis(500);

/// Resource monitor refresh period
const MONITOR_MS: u64 = 1000;

/// How often the JACK server is checked when audio is off
const AUDIO_WATCH_MS: u64 = 3000;

/// Set by the OS image: a file the app writes again every second while its
/// event loop runs, for the supervisor to tell a running app from a hung one
/// (an app update on trial is kept only if it does)
const ALIVE_FILE: &str = "PEDALBOARD_ALIVE_FILE";

/// A client of the web remote has its tuner open
fn remote_tuner() -> bool {
    #[cfg(feature = "remote")]
    return remote_ui::tuner_wanted();
    #[cfg(not(feature = "remote"))]
    false
}

/// Periodic UI updates: looper, tuner, audio errors, status timeout
pub(super) fn start_poll_timer(
    app: &App,
    state: &Arc<AppState>,
    engine: Option<&AudioEngine>,
) -> slint::Timer {
    let weak = app.as_weak();
    let state = state.clone();
    let tuner_rx = engine.map(|e| e.tuner_receiver());
    let levels = engine.map(|e| e.levels());
    let mut meters = views::MeterView::default();
    let mut save_failed = false;
    let status_age = Rc::new(Cell::new(0.0f32));
    let last_status = Cell::new(0u32);
    let last_reading = Cell::new(std::time::Instant::now());
    let tuner_shown = Cell::new(state.tuner.locked().is_active());

    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(POLL_MS),
        move || {
            let Some(app) = weak.upgrade() else { return };

            // Logged once per failure, not at every poll
            match state.autosave() {
                Ok(()) => save_failed = false,
                Err(e) if !save_failed => {
                    save_failed = true;
                    error!(error = format_args!("{e:#}"), "Session not saved");
                }
                Err(_) => {}
            }

            // Unsaved edits: the Save buttons, the dot by the scene name
            let edits = state.edit_status();
            app.set_preset_modified(edits.preset_modified);
            app.set_scene_edited(edits.scene_edited);

            looper_ui::poll(&app, &state);
            metronome_ui::poll(&app, &state);

            // Tuner: only analyse audio while the tuner page is shown
            // (locked only on a change: the audio thread skips the tuner, and
            // its mute, for a cycle when the lock is taken)
            let tuner_visible = app.get_current_view() == View::Tuner || remote_tuner();
            if tuner_shown.replace(tuner_visible) != tuner_visible {
                state.tuner.locked().set_active(tuner_visible);
            }
            if let Some(rx) = &tuner_rx {
                // The tuner holds the note while the string rings out and
                // says when it has died out: shown as it comes
                match rx.try_iter().last() {
                    Some(TunerDisplay::Note(result)) => {
                        last_reading.set(std::time::Instant::now());
                        app.set_tuner_frequency(result.frequency);
                        app.set_tuner_note(result.note_name.into());
                        app.set_tuner_octave(result.octave);
                        app.set_tuner_cents(result.cents);
                        app.set_tuner_is_tuned(result.is_tuned);
                    }
                    Some(TunerDisplay::Silent) => {
                        last_reading.set(std::time::Instant::now());
                        app.set_tuner_frequency(0.0);
                    }
                    None if last_reading.get().elapsed() > TUNER_STALE => {
                        app.set_tuner_frequency(0.0);
                    }
                    None => {}
                }
            }

            // Level meters (rack)
            if let Some(levels) = &levels {
                let shown = meters.lit();
                meters.update(levels.take(), POLL_MS as f32 / 1000.0);
                if meters.lit() != shown {
                    app.set_levels(Levels {
                        input: meters.bars[0],
                        left: meters.bars[1],
                        right: meters.bars[2],
                        clip_in: meters.clip_in,
                        clip_out: meters.clip_out,
                    });
                }
            }

            // Tuner and meters to the web remote, when it runs
            #[cfg(feature = "remote")]
            remote_ui::poll(&app, &meters);

            // Errors from the chain builder
            if let Some(message) = state.poll_audio_error() {
                show_chain_error(&app, message);
            }

            // Plugins the guard switched off (too much CPU, invalid output)
            for (instance_id, trip) in GuardBoard::global().take() {
                show_switched_off(&app, &state, instance_id, trip);
            }

            // Hide the status message after a while
            let shown = STATUS_SHOWN.with(Cell::get);
            if shown != last_status.get() {
                last_status.set(shown);
                status_age.set(0.0);
            } else if !app.get_status_message().is_empty() {
                status_age.set(status_age.get() + POLL_MS as f32 / 1000.0);
                let limit = if app.get_status_action().is_empty() {
                    STATUS_SECONDS
                } else {
                    STATUS_ACTION_SECONDS
                };
                if status_age.get() > limit {
                    app.set_status_message(SharedString::new());
                }
            }
        },
    );
    timer
}

/// A plugin the audio thread switched off (`plugins::guard`): bypassed in
/// the chain too, so the user sees it and can switch it back on
fn show_switched_off(app: &App, state: &AppState, instance_id: usize, trip: Trip) {
    let name = {
        let chain = state.chain();
        match chain.find(instance_id) {
            Some(ChainNode::Plugin { uri, .. }) => block_name(state, &chain, instance_id, uri),
            // Gone from the chain since
            _ => return,
        }
    };
    warn!(block = %name, reason = trip.reason(), "Plugin switched off by the guard");
    // Already bypassed by the user (a tail still playing): nothing to tell
    if state.set_block_enabled(instance_id, false).unwrap_or(false) {
        show_bypass(app, instance_id as i32, true);
        show_status(
            app,
            format!("{name} was switched off: {}", trip.reason()).into(),
        );
    }
}

/// After adding an effect: warn when the board was already busy, since the
/// new block only adds to the load
pub(super) fn warn_if_loaded(app: &App) {
    let resources = app.get_resources();
    if resources.dsp_load >= monitor::DSP_WARNING || resources.level >= Level::Critical as i32 {
        show_status(
            app,
            format!(
                "Load was already high ({:.0}% DSP): watch the monitor for dropouts",
                resources.dsp_load.max(0.0) * 100.0
            )
            .into(),
        );
    }
}

fn throttling_text(throttling: monitor::Throttling) -> &'static str {
    if throttling.under_voltage {
        "Under-voltage"
    } else if throttling.throttled {
        "Throttled"
    } else if throttling.frequency_capped {
        "Freq. capped"
    } else if throttling.soft_temperature_limit {
        "Temp. limit"
    } else {
        "OK"
    }
}

/// Resource monitor: DSP load, xruns and board health, once per second
pub(super) fn start_monitor_timer(app: &App, engine: Option<Rc<AudioEngine>>) -> slint::Timer {
    let weak = app.as_weak();
    let mut system = SystemMonitor::new();
    let meter = engine.as_ref().map(|e| e.meter());
    let mut last_xruns = 0u32;
    let mut last_level = Level::Ok;
    // Selected block, its time spent and when it was read
    let mut last_block: Option<(i32, u64, std::time::Instant)> = None;

    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(MONITOR_MS),
        move || {
            let Some(app) = weak.upgrade() else { return };
            let stats = system.sample();
            let dsp = meter.as_ref().map(|m| m.take());
            let xruns = dsp.map_or(0, |d| d.xruns);
            let new_xruns = xruns.saturating_sub(last_xruns);
            last_xruns = xruns;
            let (level, message) = monitor::assess(dsp.as_ref(), new_xruns, &stats);

            // Share of a core the selected block uses
            let selected = app.get_selected_instance_id();
            let now = std::time::Instant::now();
            let spent = id(selected).and_then(|i| monitor::BlockMeter::global().spent(i));
            let load = match (last_block, spent) {
                (Some((last, before, then)), Some(after)) if last == selected => {
                    monitor::block_load(before, after, now - then)
                }
                _ => -1.0,
            };
            app.set_selected_cpu(load);
            let rate = engine.as_ref().map_or(48_000.0, |e| e.sample_rate());
            let block_latency = id(selected)
                .and_then(|i| pedalboard::audio::latency::BlockLatency::global().get(i))
                .map_or(0.0, |frames| frames_to_ms(frames as usize, rate));
            app.set_selected_latency_ms(block_latency);
            last_block = spent.map(|s| (selected, s, now));

            if level > last_level {
                warn!(%message, "Resources running low");
                if level == Level::Critical {
                    show_status(&app, message.clone().into());
                }
            }
            last_level = level;

            let known = |value: Option<f32>| value.unwrap_or(-1.0);
            let running = dsp.filter(|d| d.cycles > 0);
            app.set_resources(ResourceStatus {
                dsp_load: running.map_or(-1.0, |d| d.average),
                dsp_peak: running.map_or(-1.0, |d| d.peak),
                dsp_cores: pedalboard::plugins::chain::take_peak_cores() as i32,
                jack_load: engine.as_ref().map_or(-1.0, |e| e.jack_load()),
                cpu: known(stats.cpu),
                cpu_max_core: known(stats.cpu_max_core),
                temperature: known(stats.temperature),
                memory_used_mb: stats.memory_used_mb.unwrap_or(0) as i32,
                memory_total_mb: stats.memory_total_mb.unwrap_or(0) as i32,
                xruns: xruns as i32,
                latency_ms: engine.as_ref().map_or(-1.0, |e| {
                    // Before JACK has a path to report: one period
                    let frames = e.round_trip_latency().unwrap_or(e.buffer_size() as u32);
                    frames_to_ms(frames as usize, e.sample_rate())
                }),
                effects_latency_ms: engine.as_ref().map_or(0.0, |e| {
                    frames_to_ms(e.effects_latency() as usize, e.sample_rate())
                }),
                buffer_info: engine
                    .as_ref()
                    .map(|e| format!("{} @ {:.1} kHz", e.buffer_size(), e.sample_rate() / 1000.0))
                    .unwrap_or_default()
                    .into(),
                throttling: stats
                    .throttling
                    .map(throttling_text)
                    .unwrap_or_default()
                    .into(),
                level: level as i32,
                message: message.into(),
            });
        },
    );
    timer
}

/// Watch the JACK server: report when it stops and, under a supervisor
/// (`PEDALBOARD_EXIT_ON_AUDIO_CHANGE`), quit so the app restarts on a new one
pub(super) fn start_audio_watch(app: &App, engine: Option<Rc<AudioEngine>>) -> slint::Timer {
    let weak = app.as_weak();
    let restart = std::env::var_os(EXIT_ON_AUDIO_CHANGE).is_some();
    let reported = Cell::new(false);

    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(AUDIO_WATCH_MS),
        move || {
            let Some(app) = weak.upgrade() else { return };
            match &engine {
                Some(engine) if engine.stopped() && !reported.get() => {
                    reported.set(true);
                    app.set_audio_running(false);
                    if restart {
                        info!("JACK server stopped: quitting to start again with it");
                        let _ = slint::quit_event_loop();
                    } else {
                        warn!("JACK server stopped");
                        show_status(&app, "Audio stopped: the JACK server shut down".into());
                    }
                }
                None if restart && jack_client::server_running() => {
                    info!("JACK server started: quitting to start again with audio");
                    let _ = slint::quit_event_loop();
                }
                _ => {}
            }
        },
    );
    timer
}

/// Writes the supervisor's alive file again whenever it was removed
pub(super) fn start_alive_timer() -> Option<slint::Timer> {
    let path = std::path::PathBuf::from(std::env::var_os(ALIVE_FILE)?);
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(1),
        move || {
            if !path.exists() {
                if let Err(e) = std::fs::write(&path, b"") {
                    warn!(path = %path.display(), error = %e, "Alive file not written");
                }
            }
        },
    );
    Some(timer)
}
