//! Metronome: its key in the top bar, its panel, the M key and MIDI CC 70.
//! The click itself runs on the audio thread (`audio::metronome`); this
//! sets it through `AppState` and shows the beat it is on.

use std::sync::Arc;

use pedalboard::audio::MetronomeSettings;
use pedalboard::state::AppState;

use slint::ComponentHandle;

use crate::App;

pub fn setup(app: &App, state: &Arc<AppState>) {
    show(app, state);
    let (weak, st) = (app.as_weak(), state.clone());
    app.on_metronome_toggled(move |on| {
        if let Some(app) = weak.upgrade() {
            set_on(&app, &st, on);
        }
    });
    let (weak, st) = (app.as_weak(), state.clone());
    app.on_metronome_settings_changed(move |beats_per_bar, level| {
        let Some(app) = weak.upgrade() else { return };
        st.set_metronome_settings(MetronomeSettings {
            beats_per_bar: u8::try_from(beats_per_bar).unwrap_or(1),
            level,
        });
        show(&app, &st);
    });
}

/// Start or stop the metronome (touch, keyboard, MIDI)
pub fn set_on(app: &App, state: &AppState, on: bool) {
    state.set_metronome_on(on);
    show(app, state);
}

/// Show its settings (also after a session restore)
pub fn show(app: &App, state: &AppState) {
    let settings = state.metronome_settings();
    app.set_metronome_on(state.metronome_on());
    app.set_metronome_beats_per_bar(i32::from(settings.beats_per_bar));
    app.set_metronome_level(settings.level);
}

/// The beat it is on, for the beat lights (UI poll)
pub fn poll(app: &App, state: &AppState) {
    let beat = i32::from(state.metronome.beat());
    if app.get_metronome_beat() != beat {
        app.set_metronome_beat(beat);
    }
    // Wraps; only its changes matter
    let clicks = state.metronome.clicks() as i32;
    if app.get_metronome_clicks() != clicks {
        app.set_metronome_clicks(clicks);
    }
}
