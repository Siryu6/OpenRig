//! MIDI on the UI thread: the commands of `pedalboard::midi` (presets,
//! setlists, scenes, footswitches, looper, tap tempo, tuner, navigation
//! with the encoder's key presses), the controls
//! learned by the blocks, the clock, and Settings → MIDI.
//!
//! Learning, in the block editor: tap MIDI, then touch a control and move a
//! pedal or knob of the controller (in either order). The learned control
//! stays shown with its range (heel / toe), and its controller then plays
//! as usual so the range can be tried.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Model};
#[cfg(feature = "midi")]
use tracing::error;

use pedalboard::midi::{MidiAssign, MidiTarget, TOE};
use pedalboard::state::AppState;
#[cfg(feature = "midi")]
use pedalboard::{
    midi::{self, MidiAction, MidiMessage},
    state::PresetStep,
};

#[cfg(feature = "midi")]
use crate::{live_ui, show_status, View};
use crate::{report, App};

/// The activity LED stays lit this long after a message
const ACTIVITY: Duration = Duration::from_millis(120);
/// No clock for this long: the tempo is back in the player's hands
const CLOCK_LOST: Duration = Duration::from_secs(1);
/// `midi-learn-target` when no control is touched
const NO_TARGET: i32 = -2;
/// `midi-learn-target` of the block's on/off switch
const BYPASS_TARGET: i32 = -1;
/// Most steps one navigation message moves, so a stray value (an absolute
/// knob at 0) cannot run through a whole list
#[cfg(feature = "midi")]
const NAVIGATE_MAX_STEPS: u8 = 8;
/// Buttons that tell a press from a long press: navigation, then the
/// five knob strip encoders
const BUTTONS: usize = 6;
#[cfg(feature = "midi")]
const NAVIGATE_BUTTON: usize = 0;
/// `strip-encoder` actions (as `strip_ui`)
#[cfg(feature = "midi")]
const STRIP_TURN: i32 = 0;
#[cfg(feature = "midi")]
const STRIP_PRESS: i32 = 1;
#[cfg(feature = "midi")]
const STRIP_LONG_PRESS: i32 = 2;

#[derive(Default)]
#[cfg_attr(not(feature = "midi"), allow(dead_code))]
struct Midi {
    /// Group of 128 presets chosen by CC 0
    group: usize,
    last_message: Option<Instant>,
    last_clock: Option<Instant>,
    /// Tempo of the running clock
    clock_bpm: Option<f32>,
    /// Learning: the controller moved, or the control touched, first
    learn_controller: Option<u8>,
    learn_target: Option<MidiTarget>,
    /// Settings → MIDI: the next controller moved is the expression pedal
    learn_expression: bool,
    /// Button presses so far (CC 58, CC 108–112); the one each button
    /// holds down (0: none), until it is released or a long press
    /// consumes it: the navigation button, then the strip encoders'
    presses: u32,
    held: [u32; BUTTONS],
    /// The button came up once (0–63): a controller that only sends the
    /// down message never gets a long press, each message is a press
    releases: [bool; BUTTONS],
    timer: Option<slint::Timer>,
    #[cfg(feature = "midi")]
    io: Option<crate::midi_io::MidiIo>,
}

thread_local! {
    static MIDI: RefCell<Midi> = RefCell::default();
}

/// `network`: the gate of network MIDI sessions, on the pedalboard OS
pub fn setup(
    app: &App,
    state: &Arc<AppState>,
    network: Option<Arc<pedalboard::network_midi::Gate>>,
) {
    let settings = state.midi_settings();
    app.set_midi_channel(i32::from(settings.channel));
    app.set_midi_clock(settings.clock);
    app.set_midi_switch_release(settings.switch_release);
    app.set_midi_expression(settings.expression.map_or(-1, i32::from));

    let (weak, st) = (app.as_weak(), state.clone());
    app.on_midi_channel_changed(move |channel| {
        let Some(app) = weak.upgrade() else { return };
        st.set_midi_channel(channel.clamp(0, 16) as u8);
        app.set_midi_channel(i32::from(st.midi_settings().channel));
    });
    let (weak, st) = (app.as_weak(), state.clone());
    app.on_midi_clock_changed(move |on| {
        let Some(app) = weak.upgrade() else { return };
        st.set_midi_clock(on);
        app.set_midi_clock(on);
        if !on {
            app.set_tempo_clock(false);
        }
    });
    let (weak, st) = (app.as_weak(), state.clone());
    app.on_midi_switch_release_changed(move |on| {
        let Some(app) = weak.upgrade() else { return };
        st.set_midi_switch_release(on);
        app.set_midi_switch_release(on);
    });
    let (weak, st) = (app.as_weak(), state.clone());
    app.on_midi_expression_step(move |steps| {
        let Some(app) = weak.upgrade() else { return };
        let current = st.midi_settings().expression;
        learn_expression(&app, false);
        set_expression(&app, &st, pedalboard::midi::expression_step(current, steps));
    });
    let weak = app.as_weak();
    app.on_midi_expression_learn(move |on| {
        if let Some(app) = weak.upgrade() {
            learn_expression(&app, on);
        }
    });
    let weak = app.as_weak();
    app.on_midi_learn_toggled(move |on| {
        if let Some(app) = weak.upgrade() {
            start_learning(&app, on);
        }
    });
    let (weak, st) = (app.as_weak(), state.clone());
    app.on_midi_learn_touch(move |target| {
        if let Some(app) = weak.upgrade() {
            learn_touch(&app, &st, target);
        }
    });
    let (weak, st) = (app.as_weak(), state.clone());
    app.on_midi_learn_range(move |heel, toe| {
        let Some(app) = weak.upgrade() else { return };
        let Some(assign) = shown_assign(&app, &st) else {
            return;
        };
        let clamp = |v: i32| v.clamp(0, i32::from(TOE)) as u8;
        st.set_midi_range(assign.instance_id, assign.target, clamp(heel), clamp(toe));
        show_target(&app, &st, assign.target);
    });
    let (weak, st) = (app.as_weak(), state.clone());
    app.on_midi_learn_clear(move |target| {
        let Some(app) = weak.upgrade() else { return };
        let (Some(id), Some(target)) = (selected(&app), learn_target(target)) else {
            return;
        };
        st.clear_midi(id, target);
        crate::refresh_chain(&app, &st);
        reset_learning(&app, "Cleared. Touch another control, or Done.");
    });

    // Activity LED, clock loss, blocks switched off by their pedal at rest
    let (weak, st) = (app.as_weak(), state.clone());
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(100),
        move || {
            let Some(app) = weak.upgrade() else { return };
            let now = Instant::now();
            let old = |t: Option<Instant>, d| t.is_none_or(|t| now.duration_since(t) > d);
            // Not borrowed while the UI is told
            let (quiet, clock_lost) = MIDI.with(|m| {
                let mut m = m.borrow_mut();
                let lost = m.clock_bpm.is_some() && old(m.last_clock, CLOCK_LOST);
                if lost {
                    m.clock_bpm = None;
                }
                (old(m.last_message, ACTIVITY), lost)
            });
            if quiet && app.get_midi_activity() {
                app.set_midi_activity(false);
            }
            if clock_lost {
                app.set_tempo_clock(false);
            }
            let rested = st.pedals_rested(now);
            if !rested.is_empty() && crate::show_controlled(&app, &st, rested) {
                crate::live_ui::refresh(&app, &st);
            }
        },
    );
    MIDI.with(|m| m.borrow_mut().timer = Some(timer));

    // Without MIDI support there are no sessions to gate
    #[cfg(not(feature = "midi"))]
    drop(network);
    #[cfg(feature = "midi")]
    {
        let (weak, st) = (app.as_weak(), state.clone());
        let send = move |event| {
            let st = st.clone();
            crate::ui(&weak, move |app| on_event(app, &st, event));
        };
        let st = state.clone();
        let forward = move |bytes: &[u8]| st.forward_midi(bytes);
        match crate::midi_io::start(network, send, forward) {
            Ok(io) => {
                app.set_midi_available(true);
                MIDI.with(|m| m.borrow_mut().io = Some(io));
            }
            Err(e) => unavailable(app, &format!("{e:#}")),
        }
    }
    #[cfg(not(feature = "midi"))]
    app.set_midi_available(false);
}

#[cfg(feature = "midi")]
fn on_event(app: &App, state: &AppState, event: crate::midi_io::MidiEvent) {
    use crate::midi_io::MidiEvent;
    match event {
        MidiEvent::Devices(names) => app.set_midi_devices(names.join(", ").into()),
        MidiEvent::Clock(bpm) => clock(app, state, bpm),
        MidiEvent::Message(message) => on_message(app, state, message),
        MidiEvent::Unavailable(e) => unavailable(app, &e),
    }
}

/// MIDI could not be initialized: said once, nothing is tried again
#[cfg(feature = "midi")]
fn unavailable(app: &App, e: &str) {
    error!(error = e, "MIDI disabled");
    app.set_midi_available(false);
    app.set_midi_devices(format!("MIDI unavailable: {e}").into());
}

/// A clock is running (with its tempo when it changed): it sets the tempo,
/// including after a preset change brought its own
#[cfg(feature = "midi")]
fn clock(app: &App, state: &AppState, bpm: Option<f32>) {
    if !state.midi_settings().clock {
        return;
    }
    let bpm = MIDI.with(|m| {
        let mut m = m.borrow_mut();
        m.last_clock = Some(Instant::now());
        if bpm.is_some() {
            m.clock_bpm = bpm;
        }
        m.clock_bpm
    });
    app.set_tempo_clock(bpm.is_some());
    if let Some(bpm) = bpm {
        if state.tempo() != pedalboard::state::tempo::clamp_bpm(bpm) {
            live_ui::show_tempo(app, state, state.set_tempo(bpm));
        }
    }
}

#[cfg(feature = "midi")]
fn on_message(app: &App, state: &AppState, message: MidiMessage) {
    MIDI.with(|m| m.borrow_mut().last_message = Some(Instant::now()));
    app.set_midi_activity(true);
    let settings = state.midi_settings();

    // Settings → MIDI: the controller moved is the expression pedal (global
    // commands keep their meaning)
    if let MidiMessage::Control {
        channel,
        controller,
        ..
    } = message
    {
        if MIDI.with(|m| m.borrow().learn_expression)
            && settings.listens(channel)
            && !midi::is_global(controller)
        {
            learn_expression(app, false);
            set_expression(app, state, Some(controller));
            return;
        }
    }

    // Learning in the editor: controllers go to the control being learned
    if app.get_midi_learning() && app.get_current_view() == View::Editor {
        if let MidiMessage::Control {
            channel,
            controller,
            ..
        } = message
        {
            if settings.listens(channel) && learn_controller(app, state, controller) {
                return;
            }
        }
    }

    let Some(action) = midi::action(message, &settings) else {
        return;
    };
    match action {
        MidiAction::Program(n) => program(app, state, usize::from(n)),
        MidiAction::BankMsb(group) => MIDI.with(|m| m.borrow_mut().group = usize::from(group)),
        MidiAction::Bank(0) => {
            if state.current_setlist_id().is_some() {
                state.close_setlist();
                crate::refresh_setlists(app, state);
            }
        }
        MidiAction::Bank(n) => match usize::from(n)
            .checked_sub(1)
            .and_then(|i| state.list_setlists().into_iter().nth(i))
        {
            Some(setlist) => {
                if state.current_setlist_id().as_ref() != Some(&setlist.id) {
                    report(app, state.load_setlist(&setlist.id));
                    crate::refresh_setlists(app, state);
                }
            }
            None => show_status(app, format!("No setlist {}", n).into()),
        },
        MidiAction::Footswitch(slot, high) => live_ui::midi_switch(app, state, slot, high),
        MidiAction::Start => state.transport_start(),
        MidiAction::Looper(pedalboard::midi::LooperAction::FirstNote(on)) => {
            crate::looper_ui::set_first_note(app, state, on)
        }
        MidiAction::Looper(action) => {
            use pedalboard::midi::LooperAction;
            state.looper_control(|looper| match action {
                LooperAction::Record => looper.record(),
                LooperAction::Overdub => looper.overdub(),
                LooperAction::Play => looper.play(),
                LooperAction::Stop => looper.stop(),
                LooperAction::Undo => looper.undo(),
                LooperAction::Redo => looper.redo(),
                LooperAction::HalfSpeed(on) => looper.set_half_speed(on),
                LooperAction::Track(track) => looper.select(track),
                LooperAction::TrackStep(step) => {
                    looper.select_next(step == pedalboard::midi::Step::Next)
                }
                LooperAction::Mute(on) => looper.set_muted(looper.selected(), on),
                // A setting, not a key: matched above
                LooperAction::FirstNote(_) => {}
            })
        }
        MidiAction::Tap => live_ui::tap(app, state),
        MidiAction::Tuner => live_ui::toggle_tuner(app),
        MidiAction::Metronome(on) => crate::metronome_ui::set_on(app, state, on),
        MidiAction::Scene(slot) => live_ui::select_scene(app, state, slot),
        MidiAction::SceneStep(step) => live_ui::step_scene(app, state, step),
        MidiAction::Mode(mode) => live_ui::set_mode(app, state, mode),
        MidiAction::ModeStep(step) => live_ui::step_mode(app, state, step),
        MidiAction::PresetStep(step) => match state.preset_step(step) {
            Some(PresetStep::Slot(slot)) => crate::setlist_slot(app, state, slot),
            Some(PresetStep::Preset(id)) => crate::load_preset(app, state, &id),
            None => {}
        },
        MidiAction::Navigate(steps) => navigate(app, steps),
        MidiAction::NavigateButton(down) => button(
            app,
            NAVIGATE_BUTTON,
            down,
            |app| crate::press_key(app, slint::platform::Key::Return),
            |app| crate::press_key(app, slint::platform::Key::Escape),
        ),
        // As the I2C encoders: `strip_ui` acts on the rack page only
        MidiAction::StripTurn(encoder, steps) => app.invoke_strip_encoder(
            encoder as i32,
            STRIP_TURN,
            i32::from(steps.clamp(-(NAVIGATE_MAX_STEPS as i8), NAVIGATE_MAX_STEPS as i8)),
        ),
        MidiAction::StripButton(encoder, down) => button(
            app,
            NAVIGATE_BUTTON + 1 + encoder,
            down,
            move |app| app.invoke_strip_encoder(encoder as i32, STRIP_PRESS, 0),
            move |app| app.invoke_strip_encoder(encoder as i32, STRIP_LONG_PRESS, 0),
        ),
        MidiAction::Controller { controller, value } => controlled(app, state, controller, value),
    }
}

/// CC 57: the arrow keys the encoder sends when turned
#[cfg(feature = "midi")]
fn navigate(app: &App, steps: i8) {
    use slint::platform::Key;
    let key = if steps > 0 {
        Key::RightArrow
    } else {
        Key::LeftArrow
    };
    for _ in 0..steps.unsigned_abs().min(NAVIGATE_MAX_STEPS) {
        crate::press_key(app, key);
    }
}

/// A button sent as a CC, down at 64–127 and up at 0–63, as a hardware
/// encoder's: `press` when it comes up before a long press, `hold` once
/// held that long (nothing more when it comes up). Until the button has
/// come up once, each down message is a press: a controller that sends no
/// release would else hold every press (the strip resetting its knob).
/// CC 58 sends Return and Escape; CC 108–112 the strip encoders' press and
/// long press.
#[cfg(feature = "midi")]
fn button(
    app: &App,
    button: usize,
    down: bool,
    press: impl Fn(&App) + 'static,
    hold: impl Fn(&App) + 'static,
) {
    let slot = button;
    if slot >= BUTTONS {
        return;
    }
    if !down {
        let held = MIDI.with(|m| {
            let mut m = m.borrow_mut();
            m.releases[slot] = true;
            std::mem::take(&mut m.held[slot])
        });
        if held != 0 {
            press(app);
        }
        return;
    }
    let id = MIDI.with(|m| {
        let mut m = m.borrow_mut();
        m.releases[slot].then(|| {
            m.presses = m.presses.wrapping_add(1).max(1);
            m.held[slot] = m.presses;
            m.presses
        })
    });
    let Some(id) = id else {
        press(app);
        return;
    };
    let weak = app.as_weak();
    slint::Timer::single_shot(pedalboard::hardware::LONG_PRESS, move || {
        let held = MIDI.with(|m| {
            let mut m = m.borrow_mut();
            let held = m.held[slot] == id;
            if held {
                m.held[slot] = 0;
            }
            held
        });
        if let (true, Some(app)) = (held, weak.upgrade()) {
            hold(&app);
        }
    });
}

/// Program Change: a slot of the setlist, or a preset of the list. The
/// preset already playing is not reloaded (a controller resending its PC
/// would restart the tails).
#[cfg(feature = "midi")]
fn program(app: &App, state: &AppState, n: usize) {
    if state.current_setlist_id().is_some() {
        if state.active_setlist_slot() != Some(n) {
            crate::setlist_slot(app, state, n);
        }
        return;
    }
    let index = MIDI.with(|m| m.borrow().group) * 128 + n;
    match state.preset_refs().get(index) {
        Some((id, _)) if state.current_preset_id().as_ref() == Some(id) => {}
        Some((id, _)) => crate::load_preset(app, state, id),
        None => show_status(app, format!("No preset {}", index + 1).into()),
    }
}

/// A learned controller moved: show what it changed
#[cfg(feature = "midi")]
fn controlled(app: &App, state: &AppState, controller: u8, value: u8) {
    let changed = state.midi_controller(controller, value);
    if changed.is_empty() {
        return;
    }
    if crate::show_controlled(app, state, changed) {
        live_ui::refresh(app, state);
    }
}

/// Wait, or stop waiting, for the expression pedal to move
fn learn_expression(app: &App, on: bool) {
    MIDI.with(|m| m.borrow_mut().learn_expression = on);
    app.set_midi_expression_learning(on);
}

/// Set the expression pedal: the pedals of the chain follow it at once
fn set_expression(app: &App, state: &AppState, controller: Option<u8>) {
    report(app, state.set_midi_expression(controller));
    app.set_midi_expression(state.midi_settings().expression.map_or(-1, i32::from));
    crate::refresh_chain(app, state);
}

fn selected(app: &App) -> Option<usize> {
    usize::try_from(app.get_selected_instance_id()).ok()
}

fn learn_target(target: i32) -> Option<MidiTarget> {
    match target {
        BYPASS_TARGET => Some(MidiTarget::Bypass),
        i => usize::try_from(i).ok().map(MidiTarget::Parameter),
    }
}

fn start_learning(app: &App, on: bool) {
    app.set_midi_learning(on);
    reset_learning(
        app,
        if on {
            "Touch a control, then move a pedal or knob of your controller."
        } else {
            ""
        },
    );
}

fn reset_learning(app: &App, message: &str) {
    MIDI.with(|m| {
        let mut m = m.borrow_mut();
        m.learn_controller = None;
        m.learn_target = None;
    });
    app.set_midi_learn_target(NO_TARGET);
    app.set_midi_learn_assigned(false);
    app.set_midi_learn_message(message.into());
}

/// A control of the editor was touched while learning
fn learn_touch(app: &App, state: &AppState, target: i32) {
    let Some(learned) = learn_target(target) else {
        return;
    };
    match MIDI.with(|m| m.borrow().learn_controller) {
        Some(controller) => assign(app, state, controller, learned),
        None => {
            MIDI.with(|m| m.borrow_mut().learn_target = Some(learned));
            show_target(app, state, learned);
            app.set_midi_learn_message(
                format!(
                    "{}: now move a pedal or knob of your controller.",
                    target_name(app, learned)
                )
                .into(),
            );
        }
    }
}

/// A controller moved while learning; false when it is the one of the
/// control just learned, which then plays as usual (to try its range)
#[cfg(feature = "midi")]
fn learn_controller(app: &App, state: &AppState, controller: u8) -> bool {
    let waiting = MIDI.with(|m| m.borrow().learn_target);
    if waiting.is_none() && shown_assign(app, state).is_some_and(|a| a.controller == controller) {
        return false;
    }
    // Navigation keeps working while learning, so a board with no touch
    // screen can still move to Done
    if matches!(controller, midi::CC_NAVIGATE | midi::CC_NAVIGATE_BUTTON) {
        return false;
    }
    if midi::is_global(controller) {
        app.set_midi_learn_message(
            format!(
                "CC {} is used for {}: pick another control on your controller.",
                controller,
                midi::global_name(controller)
            )
            .into(),
        );
        return true;
    }
    match waiting {
        Some(target) => assign(app, state, controller, target),
        None => {
            MIDI.with(|m| m.borrow_mut().learn_controller = Some(controller));
            app.set_midi_learn_target(NO_TARGET);
            app.set_midi_learn_assigned(false);
            app.set_midi_learn_message(
                format!("CC {}: now touch the control it drives.", controller).into(),
            );
        }
    }
    true
}

fn assign(app: &App, state: &AppState, controller: u8, target: MidiTarget) {
    let Some(id) = selected(app) else { return };
    let name = target_name(app, target);
    if report(app, state.learn_midi(controller, id, target)).is_some() {
        crate::refresh_chain(app, state);
        // The learned control stays shown, with its range to set
        reset_learning(
            app,
            &format!(
                "CC {} → {}. Set its range, touch another control, or Done.",
                controller, name
            ),
        );
        show_target(app, state, target);
    }
}

/// Show a touched control in the banner, with its range when it has a
/// controller
fn show_target(app: &App, state: &AppState, target: MidiTarget) {
    app.set_midi_learn_target(match target {
        MidiTarget::Bypass => BYPASS_TARGET,
        MidiTarget::Parameter(index) => index as i32,
    });
    let assign = selected(app).and_then(|id| state.midi_assign(id, target));
    app.set_midi_learn_assigned(assign.is_some());
    if let Some(assign) = assign {
        app.set_midi_learn_heel(i32::from(assign.heel));
        app.set_midi_learn_toe(i32::from(assign.toe));
    }
}

/// Assignment of the control shown in the banner
#[cfg_attr(not(feature = "midi"), allow(dead_code))]
fn shown_assign(app: &App, state: &AppState) -> Option<MidiAssign> {
    let target = learn_target(app.get_midi_learn_target())?;
    state.midi_assign(selected(app)?, target)
}

fn target_name(app: &App, target: MidiTarget) -> String {
    match target {
        MidiTarget::Bypass => "On / Off".to_string(),
        MidiTarget::Parameter(index) => app
            .get_selected_parameters()
            .iter()
            .find(|p| p.index == index as i32)
            .map(|p| p.name.to_string())
            .unwrap_or_else(|| format!("Parameter {}", index + 1)),
    }
}
