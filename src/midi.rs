//! MIDI control. What every modeler agrees on is followed as is: Program
//! Change recalls presets, Bank Select (CC 0 / CC 32) received before it to
//! reach another group of presets, MIDI clock sets the tempo, and any other
//! control is learned by the parameter it drives (Fractal and Boss have
//! nothing else). Scenes, tap tempo, tuner and footswitches have no common
//! numbers (Quad Cortex CC 43–45, Kemper CC 30/31/50…): they follow the
//! Line 6 Helix / HX map, also used by HeadRush and the one most MIDI foot
//! controllers ship presets for. Nothing has to be set up:
//!
//! | Message | Action |
//! |---------|--------|
//! | Program Change n | Preset n of the setlist (slot n), or of the preset list when no setlist is loaded |
//! | CC 0 (Bank Select MSB) | Group of 128 presets in the preset list: PC n then loads preset 128 × group + n |
//! | CC 32 (Bank Select LSB) | 0: leave the setlist (PC addresses the preset list); n: load setlist n |
//! | CC 49–53, 54–56 | Footswitches 1–5, 6–8 (what they do depends on the Live mode; a momentary stomp switch is down at 64–127, up at 0–63) |
//! | CC 57 | Navigate, like the encoder: relative, 65–127 = 1–63 steps right, 0–63 = 64–1 steps left |
//! | CC 58 | Navigate, like the encoder's button: down at 64–127, up at 0–63; released quickly = select, held = back |
//! | CC 60 | Looper: 0–63 overdub, 64–127 record |
//! | CC 61 | Looper: 0–63 stop, 64–127 play |
//! | CC 63 | Looper: undo (64–127) |
//! | CC 64 | Tap tempo (64–127) |
//! | CC 66 | Looper: 0–63 full speed, 64–127 half speed |
//! | CC 68 | Tuner on / off |
//! | CC 69 | Scene: 0–7 scene 1–8, 8 next, 9 previous |
//! | CC 70 | Metronome: 0–63 off, 64–127 on (a CC Helix leaves free) |
//! | CC 71 | Footswitch mode: 0 Stomp, 2 Setlist, 3 Scenes, 4 next, 5 previous |
//! | CC 72 | Preset: 0–63 previous, 64–127 next |
//! | CC 73 | Looper: redo (64–127), after an undo (a CC Helix leaves free) |
//! | CC 75 | Looper: first note, 0–63 off, 64–127 on: Record then waits for a note (CC 74 is left to MPE synths) |
//! | CC 76 | Looper track: 0–3 track 1–4, 4 next, 5 previous (the keys above act on it) |
//! | CC 77 | Looper: mute the selected track, 0–63 off, 64–127 on |
//! | CC 102–106 | Knob strip encoders 1–5, as the I2C encoders turning: relative, as CC 57 |
//! | CC 107 | Knob strip encoder 6: turns the strip's pages |
//! | CC 108–112 | Knob strip encoders 1–5 pushed: down at 64–127, up at 0–63; released quickly = press, held = long press |
//! | MIDI clock | Tempo (when enabled) |
//! | MIDI Start | The bar starts again on its first beat (when the clock is followed) |
//!
//! Any other CC (CC 1–3 being the expression pedals by convention) can be
//! learned by a block parameter or bypass, and is saved with the preset.
//!
//! LV2 plugins with a MIDI input also get the notes, pitch bend, pressure
//! and the CCs that have no global meaning (`for_plugins`).

use std::collections::VecDeque;

use crate::state::FootswitchMode;

/// MIDI channel 1–16, or 0 for all of them (omni)
pub const OMNI: u8 = 0;

/// MIDI settings, kept with the session
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MidiSettings {
    /// Channel listened to, 1–16, or OMNI
    #[serde(default)]
    pub channel: u8,
    /// Follow the tempo of an incoming MIDI clock
    #[serde(default = "yes")]
    pub clock: bool,
    /// CC of the expression pedal, assigned to the pedal of the blocks
    /// that have one (see `state::expression`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<u8>,
    /// The controller sends CC49–56 at 0–63 when a switch comes up: a
    /// latching switch then acts on the press only. Off (Helix-style),
    /// every message of a latching switch is a press
    #[serde(default)]
    pub switch_release: bool,
}

impl Default for MidiSettings {
    fn default() -> Self {
        Self {
            channel: OMNI,
            clock: true,
            expression: None,
            switch_release: false,
        }
    }
}

impl MidiSettings {
    /// Back to what the app accepts, for settings saved by an older
    /// version or by hand: an unknown channel listens to all of them, and
    /// an expression pedal on a CC the fixed map took since then is
    /// dropped (returned, to say so), else the map would eat its messages
    pub fn sanitize(&mut self) -> Option<u8> {
        if self.channel > 16 {
            self.channel = OMNI;
        }
        self.expression.take_if(|cc| *cc > 127 || is_global(*cc))
    }

    /// Whether messages of `channel` (0–15) are listened to
    pub fn listens(&self, channel: u8) -> bool {
        self.channel == OMNI || self.channel == channel + 1
    }
}

fn yes() -> bool {
    true
}

/// A MIDI message the pedalboard reacts to
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidiMessage {
    /// Channel 0–15
    Program {
        channel: u8,
        program: u8,
    },
    Control {
        channel: u8,
        controller: u8,
        value: u8,
    },
    Clock,
    Start,
    Continue,
    Stop,
}

/// What a footswitch CC (49–56) does to its switch
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchMove {
    Press,
    Release,
    Nothing,
}

/// A footswitch CC at a `high` (64–127) or low value. A momentary switch
/// (or one `held` down) is down while the value is high and up when it
/// goes low. For the other switches, every message is a press (Helix-style
/// controllers send one message per press, alternating values), unless the
/// controller sends a release (`release_sent`): the low value is then the
/// switch coming up, and is ignored.
pub fn switch_move(high: bool, held: bool, release_sent: bool) -> SwitchMove {
    if !high && held {
        SwitchMove::Release
    } else if high || !release_sent {
        SwitchMove::Press
    } else {
        SwitchMove::Nothing
    }
}

/// Decode one complete message (status byte first); None for the others
pub fn parse(bytes: &[u8]) -> Option<MidiMessage> {
    let (&status, data) = bytes.split_first()?;
    let channel = status & 0x0f;
    let data7 = |i: usize| data.get(i).copied().filter(|b| *b < 0x80);
    match status {
        0xf8 => Some(MidiMessage::Clock),
        0xfa => Some(MidiMessage::Start),
        0xfb => Some(MidiMessage::Continue),
        0xfc => Some(MidiMessage::Stop),
        s if s & 0xf0 == 0xc0 => Some(MidiMessage::Program {
            channel,
            program: data7(0)?,
        }),
        s if s & 0xf0 == 0xb0 => Some(MidiMessage::Control {
            channel,
            controller: data7(0)?,
            value: data7(1)?,
        }),
        _ => None,
    }
}

/// A short MIDI message as it travels to the audio thread (no allocation)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RawMidi {
    pub bytes: [u8; 3],
    pub len: u8,
}

impl RawMidi {
    pub fn as_slice(&self) -> &[u8] {
        // `len` is public: never past the bytes
        self.bytes
            .get(..usize::from(self.len))
            .unwrap_or(&self.bytes)
    }
}

/// The message for LV2 plugins with a MIDI input: channel voice messages
/// of the channel listened to, except Program Change (presets) and the
/// CCs of the global map; None for the others
pub fn for_plugins(bytes: &[u8], settings: &MidiSettings) -> Option<RawMidi> {
    let (&status, data) = bytes.split_first()?;
    if !(0x80..0xf0).contains(&status) || !settings.listens(status & 0x0f) {
        return None;
    }
    let len = match status & 0xf0 {
        0xc0 => return None,
        0xd0 => 2,
        _ => 3,
    };
    if bytes.len() < len || data[..len - 1].iter().any(|b| *b >= 0x80) {
        return None;
    }
    if status & 0xf0 == 0xb0 && is_global(data[0]) {
        return None;
    }
    let mut raw = RawMidi {
        bytes: [0; 3],
        len: len as u8,
    };
    raw.bytes[..len].copy_from_slice(&bytes[..len]);
    Some(raw)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Previous,
    Next,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LooperAction {
    Record,
    Overdub,
    Play,
    Stop,
    Undo,
    Redo,
    /// Half speed (true) or full speed
    HalfSpeed(bool),
    /// First note on (true: Record arms the looper) or off
    FirstNote(bool),
    /// Select track n (from 0)
    Track(usize),
    TrackStep(Step),
    /// Mute the selected track (true) or not
    Mute(bool),
}

/// What a message asks for
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidiAction {
    /// Preset n of the current bank (setlist or preset list)
    Program(u8),
    /// CC 0: group of 128 presets of the preset list
    BankMsb(u8),
    /// CC 32: 0 = the preset list, n = setlist n
    Bank(u8),
    /// Footswitch n, and whether the value is high (64–127): a momentary
    /// stomp switch is held down while high, any value presses the others
    Footswitch(usize, bool),
    Looper(LooperAction),
    Tap,
    /// MIDI Start: the transport goes back to the first beat of a bar
    Start,
    Tuner,
    /// The metronome on (true) or off
    Metronome(bool),
    Scene(usize),
    SceneStep(Step),
    Mode(FootswitchMode),
    ModeStep(Step),
    PresetStep(Step),
    /// CC 57: turn the navigation by n steps (negative: left)
    Navigate(i8),
    /// CC 58: the navigation button, and whether it is down (64–127)
    NavigateButton(bool),
    /// CC 102–107: turn knob strip encoder n (from 0; the last one turns
    /// the pages) by n steps (negative: left)
    StripTurn(usize, i8),
    /// CC 108–112: the button of knob strip encoder n (from 0), and
    /// whether it is down (64–127)
    StripButton(usize, bool),
    /// A CC with no global meaning, for the learned assignments
    Controller {
        controller: u8,
        value: u8,
    },
}

/// Bank Select MSB: group of 128 presets
pub const CC_BANK_MSB: u8 = 0;
/// Bank Select LSB, used by Helix and Quad Cortex to pick a setlist
pub const CC_BANK: u8 = 32;
pub const CC_FOOTSWITCH: std::ops::RangeInclusive<u8> = 49..=56;
/// UI navigation, for boards with no touch screen or encoder: a relative
/// knob (64 = no move) and a button, sent as the encoder's key presses
pub const CC_NAVIGATE: u8 = 57;
pub const CC_NAVIGATE_BUTTON: u8 = 58;
pub const CC_LOOPER_RECORD: u8 = 60;
pub const CC_LOOPER_PLAY: u8 = 61;
pub const CC_LOOPER_PLAY_ONCE: u8 = 62;
pub const CC_LOOPER_UNDO: u8 = 63;
pub const CC_TAP: u8 = 64;
pub const CC_LOOPER_REVERSE: u8 = 65;
pub const CC_LOOPER_SPEED: u8 = 66;
pub const CC_LOOPER_BLOCK: u8 = 67;
pub const CC_TUNER: u8 = 68;
pub const CC_SCENE: u8 = 69;
/// Not used by Helix (reserved there for global commands)
pub const CC_METRONOME: u8 = 70;
pub const CC_MODE: u8 = 71;
pub const CC_PRESET_STEP: u8 = 72;
/// Not used by Helix, as CC 70
pub const CC_LOOPER_REDO: u8 = 73;
/// CC 74 is the timbre of MPE synths: left to the plugins
pub const CC_LOOPER_FIRST_NOTE: u8 = 75;
pub const CC_LOOPER_TRACK: u8 = 76;
pub const CC_LOOPER_MUTE: u8 = 77;
/// The knob strip encoders (as the I2C ones): five knobs and the page
/// encoder turning, as CC 57, then the five knobs' buttons, as CC 58. In
/// the range the MIDI specification leaves undefined, so no defined synth
/// control is taken from the plugins
pub const CC_STRIP_FIRST: u8 = 102;
pub const CC_STRIP_LAST: u8 = CC_STRIP_FIRST + 10;
pub const CC_STRIP_TURN: std::ops::RangeInclusive<u8> = CC_STRIP_FIRST..=CC_STRIP_FIRST + 5;
pub const CC_STRIP_BUTTON: std::ops::RangeInclusive<u8> = CC_STRIP_FIRST + 6..=CC_STRIP_LAST;

/// CCs with a global meaning (or reserved for one, as on Helix): they
/// cannot be learned by a block
pub fn is_global(controller: u8) -> bool {
    matches!(
        controller,
        CC_BANK_MSB
            | CC_BANK
            | 49..=73
            | CC_LOOPER_FIRST_NOTE..=CC_LOOPER_MUTE
            | CC_STRIP_FIRST..=CC_STRIP_LAST
            | 120..=127
    )
}

/// What a global CC does, to explain why it cannot be learned
pub fn global_name(controller: u8) -> &'static str {
    match controller {
        CC_BANK_MSB | CC_BANK => "bank select",
        49..=56 => "footswitches",
        CC_NAVIGATE | CC_NAVIGATE_BUTTON => "navigation",
        CC_LOOPER_RECORD..=CC_LOOPER_UNDO
        | CC_LOOPER_REVERSE..=CC_LOOPER_BLOCK
        | CC_LOOPER_REDO
        | CC_LOOPER_FIRST_NOTE..=CC_LOOPER_MUTE => "the looper",
        CC_TAP => "tap tempo",
        CC_TUNER => "the tuner",
        CC_SCENE => "scenes",
        CC_METRONOME => "the metronome",
        CC_MODE => "the footswitch mode",
        CC_PRESET_STEP => "presets",
        CC_STRIP_FIRST..=CC_STRIP_LAST => "the knob strip encoders",
        120..=127 => "channel mode messages",
        _ => "future global commands",
    }
}

/// The expression pedal setting `steps` away from `current`, through no
/// pedal then the CCs a block can learn
pub fn expression_step(current: Option<u8>, steps: i32) -> Option<u8> {
    let choices: Vec<Option<u8>> = std::iter::once(None)
        .chain((0..=127u8).filter(|&cc| !is_global(cc)).map(Some))
        .collect();
    let at = choices.iter().position(|&c| c == current).unwrap_or(0) as i32;
    let to = (at + steps).clamp(0, choices.len() as i32 - 1);
    choices[to as usize]
}

/// The action for `message`, if it is on the channel listened to
pub fn action(message: MidiMessage, settings: &MidiSettings) -> Option<MidiAction> {
    let on_channel = |channel: u8| settings.listens(channel);
    let high = |value: u8| value >= 64;
    match message {
        MidiMessage::Program { channel, program } if on_channel(channel) => {
            Some(MidiAction::Program(program))
        }
        MidiMessage::Start if settings.clock => Some(MidiAction::Start),
        MidiMessage::Control {
            channel,
            controller,
            value,
        } if on_channel(channel) => match controller {
            CC_BANK_MSB => Some(MidiAction::BankMsb(value)),
            CC_BANK => Some(MidiAction::Bank(value)),
            c if CC_FOOTSWITCH.contains(&c) => {
                let slot = (c - CC_FOOTSWITCH.start()) as usize;
                Some(MidiAction::Footswitch(slot, high(value)))
            }
            CC_LOOPER_RECORD => Some(MidiAction::Looper(if high(value) {
                LooperAction::Record
            } else {
                LooperAction::Overdub
            })),
            CC_LOOPER_PLAY => Some(MidiAction::Looper(if high(value) {
                LooperAction::Play
            } else {
                LooperAction::Stop
            })),
            CC_LOOPER_UNDO if high(value) => Some(MidiAction::Looper(LooperAction::Undo)),
            CC_LOOPER_SPEED => Some(MidiAction::Looper(LooperAction::HalfSpeed(high(value)))),
            CC_LOOPER_REDO if high(value) => Some(MidiAction::Looper(LooperAction::Redo)),
            CC_LOOPER_FIRST_NOTE => Some(MidiAction::Looper(LooperAction::FirstNote(high(value)))),
            CC_LOOPER_TRACK => match value {
                0..=3 => Some(MidiAction::Looper(LooperAction::Track(value as usize))),
                4 => Some(MidiAction::Looper(LooperAction::TrackStep(Step::Next))),
                5 => Some(MidiAction::Looper(LooperAction::TrackStep(Step::Previous))),
                _ => None,
            },
            CC_LOOPER_MUTE => Some(MidiAction::Looper(LooperAction::Mute(high(value)))),
            CC_TAP if high(value) => Some(MidiAction::Tap),
            CC_TUNER => Some(MidiAction::Tuner),
            CC_METRONOME => Some(MidiAction::Metronome(high(value))),
            CC_SCENE => match value {
                0..=7 => Some(MidiAction::Scene(value as usize)),
                8 => Some(MidiAction::SceneStep(Step::Next)),
                9 => Some(MidiAction::SceneStep(Step::Previous)),
                _ => None,
            },
            CC_MODE => match value {
                0 => Some(MidiAction::Mode(FootswitchMode::Stomp)),
                2 => Some(MidiAction::Mode(FootswitchMode::Setlist)),
                3 => Some(MidiAction::Mode(FootswitchMode::Scenes)),
                4 => Some(MidiAction::ModeStep(Step::Next)),
                5 => Some(MidiAction::ModeStep(Step::Previous)),
                _ => None,
            },
            CC_PRESET_STEP => Some(MidiAction::PresetStep(if high(value) {
                Step::Next
            } else {
                Step::Previous
            })),
            CC_NAVIGATE => match navigation_steps(value) {
                0 => None,
                steps => Some(MidiAction::Navigate(steps)),
            },
            CC_NAVIGATE_BUTTON => Some(MidiAction::NavigateButton(high(value))),
            c if CC_STRIP_TURN.contains(&c) => match navigation_steps(value) {
                0 => None,
                steps => Some(MidiAction::StripTurn(
                    usize::from(c - CC_STRIP_TURN.start()),
                    steps,
                )),
            },
            c if CC_STRIP_BUTTON.contains(&c) => Some(MidiAction::StripButton(
                usize::from(c - CC_STRIP_BUTTON.start()),
                high(value),
            )),
            c if is_global(c) => None,
            controller => Some(MidiAction::Controller { controller, value }),
        },
        _ => None,
    }
}

/// Steps of a relative knob (binary offset, as most controllers send in
/// their relative mode): 64 is no move, 65–127 turn right by 1–63, 0–63
/// turn left by 64–1
pub fn navigation_steps(value: u8) -> i8 {
    (i16::from(value.min(127)) - 64) as i8
}

/// What a learned CC drives on a block
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MidiTarget {
    /// 0–63 off, 64–127 on
    Bypass,
    /// Control input n of the block, over its whole range
    Parameter(usize),
}

/// A CC learned by a block, saved with the preset. As Helix's Min / Max,
/// `heel` and `toe` (percent of the target's range) are where the
/// controller at 0 and at 127 puts it; a toe below the heel reverses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MidiAssign {
    pub controller: u8,
    pub instance_id: usize,
    pub target: MidiTarget,
    #[serde(default, skip_serializing_if = "is_heel")]
    pub heel: u8,
    #[serde(default = "full_toe", skip_serializing_if = "is_toe")]
    pub toe: u8,
}

pub const HEEL: u8 = 0;
pub const TOE: u8 = 100;

fn full_toe() -> u8 {
    TOE
}

fn is_heel(heel: &u8) -> bool {
    *heel == HEEL
}

fn is_toe(toe: &u8) -> bool {
    *toe == TOE
}

impl MidiAssign {
    /// Over the whole range
    pub fn new(controller: u8, instance_id: usize, target: MidiTarget) -> Self {
        Self {
            controller,
            instance_id,
            target,
            heel: HEEL,
            toe: TOE,
        }
    }

    /// Position (0–1) in the target's range for CC value `value`
    pub fn position(&self, value: u8) -> f32 {
        let (heel, toe) = (f32::from(self.heel.min(TOE)), f32::from(self.toe.min(TOE)));
        (heel + (toe - heel) * f32::from(value.min(127)) / 127.0) / 100.0
    }
}

/// Value of a parameter at `position` (0–1) over `min`..`max`; stepped
/// parameters land on whole steps
pub fn scale(position: f32, min: f32, max: f32, stepped: bool) -> f32 {
    let v = min + (max - min) * position.clamp(0.0, 1.0);
    if stepped {
        v.round().clamp(min.min(max), min.max(max))
    } else {
        v
    }
}

/// Clock ticks per quarter note
const PPQN: usize = 24;
/// No tick for this long: the clock stopped
const CLOCK_TIMEOUT_US: u64 = 500_000;
/// Smallest change reported, in BPM
const CLOCK_RESOLUTION: f32 = 0.5;

/// Tempo of an incoming MIDI clock (24 ticks per beat), averaged over one
/// beat so that USB jitter does not move it
#[derive(Debug, Default)]
pub struct ClockTracker {
    ticks: VecDeque<u64>,
    reported: Option<f32>,
}

impl ClockTracker {
    /// A tick at `now_us` (microseconds, any origin): the new tempo when it
    /// changed by at least half a BPM
    pub fn tick(&mut self, now_us: u64) -> Option<f32> {
        if let Some(&last) = self.ticks.back() {
            if now_us <= last || now_us - last > CLOCK_TIMEOUT_US {
                // The clock stopped: report it again when it comes back,
                // whatever the tempo was set to meanwhile
                self.reset();
            }
        }
        self.ticks.push_back(now_us);
        if self.ticks.len() > PPQN + 1 {
            self.ticks.pop_front();
        }
        if self.ticks.len() <= PPQN {
            return None;
        }
        let beat_us = (self.ticks.back()? - self.ticks.front()?) as f32;
        if beat_us <= 0.0 {
            return None;
        }
        let bpm = 60_000_000.0 / beat_us;
        let bpm = (bpm / CLOCK_RESOLUTION).round() * CLOCK_RESOLUTION;
        match self.reported {
            Some(r) if (r - bpm).abs() < CLOCK_RESOLUTION => None,
            _ => {
                self.reported = Some(bpm);
                Some(bpm)
            }
        }
    }

    /// Forget the clock (it stopped): the next one is reported again
    pub fn reset(&mut self) {
        self.ticks.clear();
        self.reported = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cc(controller: u8, value: u8) -> MidiMessage {
        MidiMessage::Control {
            channel: 0,
            controller,
            value,
        }
    }

    #[test]
    fn parses_channel_messages_and_clock() {
        assert_eq!(
            parse(&[0xc3, 5]),
            Some(MidiMessage::Program {
                channel: 3,
                program: 5
            })
        );
        assert_eq!(
            parse(&[0xb0, 69, 2]),
            Some(MidiMessage::Control {
                channel: 0,
                controller: 69,
                value: 2
            })
        );
        assert_eq!(parse(&[0xf8]), Some(MidiMessage::Clock));
        // Notes, truncated and malformed messages are ignored
        assert_eq!(parse(&[0x90, 60, 100]), None);
        assert_eq!(parse(&[0xb0, 7]), None);
        assert_eq!(parse(&[0xc0, 0x80]), None);
        assert_eq!(parse(&[]), None);
    }

    #[test]
    fn midi_start_restarts_the_bar_when_the_clock_is_followed() {
        let mut s = MidiSettings::default();
        assert_eq!(action(MidiMessage::Start, &s), Some(MidiAction::Start));
        assert_eq!(action(MidiMessage::Continue, &s), None);
        assert_eq!(action(MidiMessage::Stop, &s), None);
        s.clock = false;
        assert_eq!(action(MidiMessage::Start, &s), None);
    }

    #[test]
    fn follows_the_helix_map() {
        let s = MidiSettings::default();
        let act = |m| action(m, &s);
        assert_eq!(act(cc(69, 3)), Some(MidiAction::Scene(3)));
        assert_eq!(act(cc(69, 8)), Some(MidiAction::SceneStep(Step::Next)));
        assert_eq!(act(cc(64, 127)), Some(MidiAction::Tap));
        assert_eq!(act(cc(64, 0)), None);
        assert_eq!(act(cc(49, 127)), Some(MidiAction::Footswitch(0, true)));
        assert_eq!(act(cc(56, 0)), Some(MidiAction::Footswitch(7, false)));
        assert_eq!(
            act(cc(60, 0)),
            Some(MidiAction::Looper(LooperAction::Overdub))
        );
        assert_eq!(
            act(cc(71, 3)),
            Some(MidiAction::Mode(FootswitchMode::Scenes))
        );
        assert_eq!(act(cc(32, 2)), Some(MidiAction::Bank(2)));
        assert_eq!(act(cc(0, 1)), Some(MidiAction::BankMsb(1)));
        assert_eq!(act(cc(72, 100)), Some(MidiAction::PresetStep(Step::Next)));
        assert_eq!(
            act(cc(66, 127)),
            Some(MidiAction::Looper(LooperAction::HalfSpeed(true)))
        );
        assert_eq!(
            act(cc(66, 0)),
            Some(MidiAction::Looper(LooperAction::HalfSpeed(false)))
        );
        // Navigation: a relative knob and a button
        assert_eq!(act(cc(57, 65)), Some(MidiAction::Navigate(1)));
        assert_eq!(act(cc(57, 61)), Some(MidiAction::Navigate(-3)));
        assert_eq!(act(cc(57, 0)), Some(MidiAction::Navigate(-64)));
        assert_eq!(act(cc(57, 127)), Some(MidiAction::Navigate(63)));
        assert_eq!(act(cc(57, 64)), None);
        assert_eq!(act(cc(58, 127)), Some(MidiAction::NavigateButton(true)));
        assert_eq!(act(cc(58, 0)), Some(MidiAction::NavigateButton(false)));
        assert_eq!(global_name(57), "navigation");
        // Knob strip encoders: relative knobs (the 6th turns the pages)
        // and the five knobs' buttons
        assert_eq!(act(cc(102, 65)), Some(MidiAction::StripTurn(0, 1)));
        assert_eq!(act(cc(106, 62)), Some(MidiAction::StripTurn(4, -2)));
        assert_eq!(act(cc(107, 66)), Some(MidiAction::StripTurn(5, 2)));
        assert_eq!(act(cc(104, 64)), None);
        assert_eq!(act(cc(108, 127)), Some(MidiAction::StripButton(0, true)));
        assert_eq!(act(cc(112, 0)), Some(MidiAction::StripButton(4, false)));
        assert_eq!(global_name(102), "the knob strip encoders");
        assert_eq!(global_name(112), "the knob strip encoders");
        assert!(is_global(107) && is_global(110));
        assert!(!is_global(101) && !is_global(113));
        assert_eq!((*CC_STRIP_TURN.start(), *CC_STRIP_BUTTON.end()), (102, 112));
        assert_eq!(act(cc(70, 127)), Some(MidiAction::Metronome(true)));
        assert_eq!(act(cc(70, 0)), Some(MidiAction::Metronome(false)));
        assert_eq!(global_name(70), "the metronome");
        assert_eq!(
            act(cc(73, 127)),
            Some(MidiAction::Looper(LooperAction::Redo))
        );
        assert_eq!(act(cc(73, 0)), None);
        assert_eq!(
            act(cc(75, 127)),
            Some(MidiAction::Looper(LooperAction::FirstNote(true)))
        );
        assert_eq!(
            act(cc(75, 0)),
            Some(MidiAction::Looper(LooperAction::FirstNote(false)))
        );
        assert_eq!(global_name(75), "the looper");
        assert_eq!(
            act(cc(76, 2)),
            Some(MidiAction::Looper(LooperAction::Track(2)))
        );
        assert_eq!(
            act(cc(76, 5)),
            Some(MidiAction::Looper(LooperAction::TrackStep(Step::Previous)))
        );
        assert_eq!(act(cc(76, 6)), None);
        assert_eq!(
            act(cc(77, 127)),
            Some(MidiAction::Looper(LooperAction::Mute(true)))
        );
        assert_eq!(global_name(77), "the looper");
        // CC 74 (MPE timbre) stays with the plugins
        assert!(!is_global(74));
        // Reserved global CCs do nothing; the others are for the blocks
        assert_eq!(act(cc(59, 127)), None);
        assert_eq!(
            act(cc(1, 90)),
            Some(MidiAction::Controller {
                controller: 1,
                value: 90
            })
        );
    }

    #[test]
    fn footswitch_release_is_ignored_when_the_controller_sends_one() {
        use SwitchMove::*;
        // Helix-style: each message presses a latching switch
        assert_eq!(switch_move(true, false, false), Press);
        assert_eq!(switch_move(false, false, false), Press);
        // Press and release: the release is ignored
        assert_eq!(switch_move(true, false, true), Press);
        assert_eq!(switch_move(false, false, true), Nothing);
        // A momentary switch held down comes up on the low value either way
        assert_eq!(switch_move(false, true, false), Release);
        assert_eq!(switch_move(false, true, true), Release);
        assert_eq!(switch_move(true, true, true), Press);
    }

    #[test]
    fn sanitize_drops_an_expression_pedal_the_map_took() {
        let mut settings = MidiSettings {
            channel: 20,
            expression: Some(104),
            ..MidiSettings::default()
        };
        assert_eq!(settings.sanitize(), Some(104));
        assert_eq!((settings.channel, settings.expression), (OMNI, None));
        let mut settings = MidiSettings {
            channel: 3,
            expression: Some(2),
            ..MidiSettings::default()
        };
        assert_eq!(settings.sanitize(), None);
        assert_eq!((settings.channel, settings.expression), (3, Some(2)));
    }

    #[test]
    fn listens_to_one_channel_or_all() {
        let pc = |channel| MidiMessage::Program {
            channel,
            program: 1,
        };
        let omni = MidiSettings::default();
        assert!(action(pc(9), &omni).is_some());
        let ch2 = MidiSettings {
            channel: 2,
            ..Default::default()
        };
        assert!(action(pc(1), &ch2).is_some());
        assert!(action(pc(0), &ch2).is_none());
    }

    #[test]
    fn expression_pedal_steps_skip_global_commands() {
        assert_eq!(expression_step(None, 1), Some(1));
        assert_eq!(expression_step(None, -1), None);
        assert_eq!(expression_step(Some(1), -1), None);
        assert_eq!(expression_step(Some(48), 1), Some(74));
        assert_eq!(expression_step(Some(74), 1), Some(78));
        assert_eq!(expression_step(Some(74), -1), Some(48));
        assert_eq!(expression_step(Some(119), 1), Some(119));
        assert_eq!(expression_step(Some(64), 1), Some(1), "not a choice");
    }

    #[test]
    fn scales_controller_values() {
        let full = MidiAssign::new(1, 0, MidiTarget::Parameter(0));
        let at = |assign: &MidiAssign, value| scale(assign.position(value), 0.0, 10.0, false);
        assert_eq!(at(&full, 0), 0.0);
        assert_eq!(at(&full, 127), 10.0);
        assert_eq!(scale(full.position(64), 0.0, 2.0, true), 1.0);
        // Heel and toe narrow the range, or reverse it as on Helix
        let wah = MidiAssign {
            heel: 20,
            toe: 60,
            ..full
        };
        assert_eq!(at(&wah, 0), 2.0);
        assert!((at(&wah, 127) - 6.0).abs() < 1e-5);
        let volume = MidiAssign {
            heel: 100,
            toe: 0,
            ..full
        };
        assert_eq!(at(&volume, 127), 0.0);
        // Saved without the range when it is the whole one
        let json = serde_json::to_string(&full).unwrap();
        assert!(!json.contains("heel") && !json.contains("toe"), "{json}");
        let back: MidiAssign = serde_json::from_str(&json).unwrap();
        assert_eq!(back, full);
    }

    #[test]
    fn clock_tempo_is_averaged_over_a_beat() {
        let mut clock = ClockTracker::default();
        // 120 BPM: a tick every 20.833 ms, with ±1 ms of jitter
        let tick = 500_000.0 / 24.0;
        let mut reported = Vec::new();
        for i in 0..96u64 {
            let jitter = if i % 2 == 0 { 1000.0 } else { -1000.0 };
            let t = (i as f64 * tick + jitter) as u64 + 1_000_000;
            reported.extend(clock.tick(t));
        }
        assert_eq!(reported, vec![120.0]);

        // The clock stops, then comes back at 90 BPM
        let start = 10_000_000u64;
        let tick = 60_000_000.0 / 90.0 / 24.0;
        let later: Vec<f32> = (0..30u64)
            .filter_map(|i| clock.tick(start + (i as f64 * tick) as u64))
            .collect();
        assert_eq!(later, vec![90.0]);
    }

    #[test]
    fn plugins_get_notes_and_free_controllers() {
        let omni = MidiSettings::default();
        let note = for_plugins(&[0x90, 60, 100], &omni).unwrap();
        assert_eq!(note.as_slice(), &[0x90, 60, 100]);
        assert_eq!(
            for_plugins(&[0xd3, 40], &omni).unwrap().as_slice(),
            &[0xd3, 40]
        );
        assert!(for_plugins(&[0xb0, 1, 64], &omni).is_some());
        // Presets, the global map and system messages stay with the host
        assert_eq!(for_plugins(&[0xc0, 3], &omni), None);
        assert_eq!(for_plugins(&[0xb0, 69, 1], &omni), None);
        assert_eq!(for_plugins(&[0xb0, 57, 65], &omni), None);
        assert_eq!(for_plugins(&[0xb0, 105, 65], &omni), None);
        assert!(for_plugins(&[0xb0, 91, 40], &omni).is_some());
        assert_eq!(for_plugins(&[0xf8], &omni), None);
        assert_eq!(for_plugins(&[0x90, 60], &omni), None);
        let ch2 = MidiSettings { channel: 2, ..omni };
        assert_eq!(for_plugins(&[0x90, 60, 100], &ch2), None);
        assert!(for_plugins(&[0x91, 60, 100], &ch2).is_some());
    }
}
