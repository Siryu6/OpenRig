//! What a delay, reverb, drive, modulation, cabinet, filter or pitch block
//! does to the sound (see plugins::scope), above its parameters: from its
//! controls (dragged to set them) a delay's echoes, a modulation's LFO cycles
//! on the tempo, a reverb's decay, a filter's cutoff, a wah's or envelope
//! filter's sweep with its peak where it is now, the strings a pitch
//! shifter retunes, a drive's tone knobs; a drive's or a filter's response
//! at its settings and a drive's transfer (plugins::response, measured on an
//! instance of its own); and measured on
//! what goes through (block_sound), the level in and out over the last
//! seconds or the spectrum.

use std::cell::{Cell, RefCell};

use pedalboard::audio::spectrum::BlockTap;
use pedalboard::plugins::response::{self, Measured, Probe};
use pedalboard::plugins::scope::{
    band_pass_db, note_name, shift_name, swell_at, Cutoff, Cycle, Decay, Drawn as Lines, Echoes,
    Scope, ScopeKind, Shift, Sweep, ToneStack, STANDARD_TUNING,
};
use pedalboard::plugins::view_infer::PluginView;
use pedalboard::state::AppState;
use slint::{ComponentHandle, SharedString};

use pedalboard::ui::text::{hertz, seconds};

use crate::level_history::{amplitude_up, down, up, History, FLOOR};
use crate::plugin_view::{self, freq, line, Controls, VIEW};
use crate::{App, EchoTap, PlotBeat, PlotHandle, ScopeCurve, ScopeLive, ScopeView};

/// How fast the shown levels fall back, dB per second: fast, so a reverb's
/// tail or a delay's echoes show as they are, not as a meter falls
const RELEASE: f32 = 300.0;
/// Room left and right of the echoes, in path coordinates
const MARGIN: f32 = 40.0;
/// Steps of a response across the plot, and the gains it spans, dB
const RESPONSE_STEPS: usize = 120;
const RESPONSE_RANGE: f32 = 48.0;
/// A sweep's peak: the gain at the top of the plot, dB (the plot spans
/// `RESPONSE_RANGE` down from it, 0 dB halfway)
const PEAK_TOP: f32 = 24.0;
/// Height of the handles on a sweep's ends: on its travel, along the top
const SWEEP_ENDS: f32 = 0.92;
/// A drive's transfer: the sine played from this level (peak dBFS) to full
/// scale, in steps of this many dB; the levels out span as many dB
const TRANSFER_FROM: f32 = -48.0;
const TRANSFER_STEP: f32 = 3.0;
/// The level out this far below a clean one: it clips
const CLIPPED: f32 = 3.0;

/// A plugin at the values of its parameters (by index), as measured
#[derive(Clone, PartialEq)]
struct Setting {
    uri: String,
    values: Vec<(usize, u32)>,
}

thread_local! {
    /// Time across the echoes when the drag of the first began: it is
    /// dragged against that, as the plot follows the time
    static HELD_SPAN: Cell<Option<f32>> = const { Cell::new(None) };
    /// The last response asked for, and the last measured (gains in dB at
    /// `freq::steps(RESPONSE_STEPS)`, levels out at `transfer_levels`)
    static ASKED: RefCell<Option<Setting>> = const { RefCell::new(None) };
    static MEASURED: RefCell<Option<(Setting, Measured)>> = const { RefCell::new(None) };
    /// The controls of the block shown say what it is set to (its summary):
    /// what is measured draws under it and does not replace it
    static SAID: Cell<bool> = const { Cell::new(false) };
    /// The LFO's cycle as drawn, against the time across the plot: where
    /// its phase cursor goes
    static CYCLE_SHARE: Cell<Option<f32>> = const { Cell::new(None) };
}

/// Show what the selected block does, or hide it (`None`)
pub(crate) fn refresh(app: &App, state: &AppState, shown: Option<(&Controls, &Scope)>) {
    let current = app.get_selected_scope();
    let drawn = shown
        .map(|(controls, scope)| view(app, state, controls, scope))
        .unwrap_or_default();
    let mut view = drawn.view;
    view.echo_taps = plugin_view::in_place(&current.echo_taps, drawn.taps);
    view.beats = plugin_view::in_place(&current.beats, drawn.beats);
    let mut curves = drawn.curves;
    stack_labels(&mut curves, &mut view.span, plugin_view::size());
    view.curves = plugin_view::in_place(&current.curves, curves);
    // In place: a handle held stays the same element as it is dragged
    view.handles = plugin_view::in_place(&current.handles, drawn.handles);
    if view != current {
        app.set_selected_scope(view);
    }
}

/// The view, with the rows of its lists
#[derive(Default)]
struct Drawn {
    view: ScopeView,
    taps: Vec<EchoTap>,
    beats: Vec<PlotBeat>,
    curves: Vec<ScopeCurve>,
    handles: Vec<PlotHandle>,
}

/// A tag on the wide plot (plot.slint `Tag`, caption font): its height,
/// its padding across and a generous width per character
const TAG_HEIGHT: f32 = 18.0;
const TAG_PAD: f32 = 12.0;
const TAG_CHAR: f32 = 6.5;
/// Room left between a curve's tag and the plot's edge, between stacked
/// tags, and around the span's tag (as scope_graph.slint places them)
const TAG_EDGE: f32 = 4.0;
const TAG_GAP: f32 = 2.0;
const SPAN_EDGE: f32 = 6.0;

fn tag_width(text: &str) -> f32 {
    TAG_PAD + TAG_CHAR * text.chars().count() as f32
}

/// A tag's box on the plot, pixels: left, top, right, bottom
type TagBox = (f32, f32, f32, f32);

fn overlap(a: &TagBox, b: &TagBox) -> bool {
    a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
}

/// Place the curves' labels on a plot `width` × `height` pixels so their
/// tags do not overlap: the main curve's first, then the others across,
/// each at its curve's end if it is free, else beside the tag in its way
/// (no further than its own width), else a row away from the edge it sits
/// on. The span's tag (bottom right) gives way to them: hidden when one
/// takes its place. Before the plot is laid out, each stays at its curve.
fn stack_labels(curves: &mut [ScopeCurve], span: &mut SharedString, (width, height): (f32, f32)) {
    for curve in curves.iter_mut() {
        curve.label_x = curve.x;
        curve.row = 0;
    }
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let clear = |taken: &[TagBox], tag: &TagBox| !taken.iter().any(|t| overlap(t, tag));
    let mut taken: Vec<TagBox> = Vec::new();
    let mut order: Vec<(usize, bool, f32)> = curves
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.label.is_empty())
        .map(|(i, c)| (i, c.main, c.x))
        .collect();
    order.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.total_cmp(&b.2)));
    let rows = ((height - 2.0 * TAG_EDGE) / (TAG_HEIGHT + TAG_GAP))
        .floor()
        .max(1.0) as i32;
    for (i, ..) in order {
        let Some(curve) = curves.get_mut(i) else {
            continue;
        };
        let w = tag_width(&curve.label);
        let anchor = (curve.x * width - w / 2.0)
            .max(TAG_EDGE)
            .min(width - w - TAG_EDGE);
        let top = ((1.0 - curve.y) * height - TAG_HEIGHT - TAG_EDGE)
            .max(TAG_EDGE)
            .min(height - TAG_HEIGHT - TAG_EDGE);
        // Up from a label near the bottom, down from one near the top
        let step = if curve.y < 0.5 { -1.0 } else { 1.0 } * (TAG_HEIGHT + TAG_GAP);
        let at = |row: i32, left: f32| {
            let top = top + row as f32 * step;
            (left, top, left + w, top + TAG_HEIGHT)
        };
        // At its curve, or just past either side of a tag placed before
        let lefts: Vec<f32> = std::iter::once(anchor)
            .chain(
                taken
                    .iter()
                    .flat_map(|t| [t.2 + TAG_GAP, t.0 - TAG_GAP - w]),
            )
            .filter(|&left| {
                left >= TAG_EDGE && left + w <= width - TAG_EDGE && (left - anchor).abs() <= w
            })
            .collect();
        let (row, left) = (0..rows)
            .find_map(|row| {
                lefts
                    .iter()
                    .copied()
                    .filter(|&left| clear(&taken, &at(row, left)))
                    .min_by(|a, b| (a - anchor).abs().total_cmp(&(b - anchor).abs()))
                    .map(|left| (row, left))
            })
            .unwrap_or((0, anchor));
        taken.push(at(row, left));
        curve.row = row;
        curve.label_x = (left + w / 2.0) / width;
    }
    if !span.is_empty() {
        let w = tag_width(span);
        let (right, bottom) = (width - SPAN_EDGE, height - SPAN_EDGE);
        if !clear(&taken, &(right - w, bottom - TAG_HEIGHT, right, bottom)) {
            *span = SharedString::new();
        }
    }
}

/// A delay's echoes as drawn: the dry sound and each echo (seconds,
/// amplitude), the time between echoes, the time across the plot (at least
/// two echoes, where the feedback would put the second, and half a delay
/// after the last) and the amplitude of the first echo; none while synced
/// to the tempo
struct Layout {
    taps: Vec<(f32, f32)>,
    time: f32,
    span: f32,
    first: f32,
    /// Ping-pong: the echoes take the left (top) and right (bottom) lanes
    /// in turn
    lanes: bool,
}

impl Layout {
    fn of(echoes: &Echoes, value: &impl Fn(&str) -> Option<f32>) -> Option<Self> {
        let taps = echoes.taps(value)?;
        let time = echoes.seconds(value)?;
        let span = taps.last().map_or(time, |t| t.0).max(2.0 * time) + time / 2.0;
        let first = taps.get(1).map_or(0.0, |t| t.1);
        Some(Self {
            taps,
            time,
            span,
            first,
            lanes: echoes.ping_pong(value),
        })
    }

    /// Where tap `i` stands and how much of the height it has, 0 to 1 from
    /// the bottom: all of it, or with lanes, the top half for the odd
    /// echoes (left) and the bottom half for the even ones (right); the dry
    /// sound is on both
    fn lane(&self, i: usize) -> (f32, f32) {
        match (self.lanes, i) {
            (false, _) | (true, 0) => (0.0, 1.0),
            (true, i) if i % 2 == 1 => (0.5, 0.5),
            (true, _) => (0.0, 0.5),
        }
    }

    /// Height of tap `i` at `amplitude`, 0 to 1 from the bottom of the plot
    fn height(&self, i: usize, amplitude: f32) -> f32 {
        let (base, scale) = self.lane(i);
        base + scale * amplitude_up(amplitude)
    }

    /// Amplitude of tap `i` at height `y` (the reverse of `height`)
    fn amplitude(&self, i: usize, y: f32) -> f32 {
        let (base, scale) = self.lane(i);
        let up = (y - base) / scale;
        match up > 0.0 {
            true => 10f32.powf(down(up) / 20.0),
            false => 0.0,
        }
    }
}

/// Beats drawn behind the echoes: none when they would be too close
const MOST_BEATS: usize = 48;

/// The tempo's beats across a plot `span` seconds wide (4/4 bars)
fn beats(bpm: f32, span: f32) -> Vec<PlotBeat> {
    if !bpm.is_finite() || !span.is_finite() || bpm <= 0.0 || span <= 0.0 {
        return Vec::new();
    }
    let beat = 60.0 / bpm;
    let count = (span / beat).floor() as usize;
    if count > MOST_BEATS {
        return Vec::new();
    }
    (1..=count)
        .map(|k| PlotBeat {
            x: x(k as f32 * beat, span),
            bar: k % 4 == 0,
        })
        .collect()
}

/// Where `seconds` sits across a plot `span` seconds wide, 0 to 1, and back
fn x(seconds: f32, span: f32) -> f32 {
    (MARGIN + (VIEW - 2.0 * MARGIN) * seconds / span) / VIEW
}

fn seconds_at(x: f32, span: f32) -> f32 {
    (x * VIEW - MARGIN) / (VIEW - 2.0 * MARGIN) * span
}

/// The view of a block: what its controls say of it (echoes, LFO cycles,
/// decay) when they are understood, else what is measured
fn view(app: &App, state: &AppState, controls: &Controls, scope: &Scope) -> Drawn {
    let value = |symbol: &str| controls.value(symbol);
    let mut view = ScopeView {
        shown: true,
        kind: format!("{:?}", scope.kind).into(),
        ..Default::default()
    };
    // A sweep draws where its filter is now, not a response at its settings
    let measured = matches!(scope.kind, ScopeKind::Drive | ScopeKind::Filter)
        && scope.sweep().is_none()
        && response::measurable(&controls.uri);
    match scope.kind {
        ScopeKind::Delay | ScopeKind::Reverb => view.right = "history".into(),
        ScopeKind::Drive | ScopeKind::Filter | ScopeKind::Modulation | ScopeKind::Cabinet => {
            view.right = "spectrum".into();
        }
        ScopeKind::Pitch => view.right = "pitch".into(),
    }
    // Before it is measured too, for the plots not to move when it comes
    if measured && scope.kind == ScopeKind::Drive {
        view.left = "transfer".into();
    }
    CYCLE_SHARE.set(None);
    let mut drawn = match &scope.drawn {
        Some(Lines::Echoes(echoes)) => echoes_view(view, state, echoes, &value),
        Some(Lines::Cycle(cycle)) => cycle_view(view, controls, state, cycle, &value),
        Some(Lines::Decay(decay)) => decay_view(view, controls, decay, &value),
        Some(Lines::Cutoff(cutoff)) => cutoff_view(view, controls, cutoff, &value),
        Some(Lines::Sweep(sweep)) => sweep_view(view, controls, sweep, &value),
        Some(Lines::Shift(shift)) => shift_view(view, controls, shift, &value),
        Some(Lines::Tone(tone)) => tone_view(view, tone, &value),
        None => Drawn {
            view,
            ..Default::default()
        },
    };
    SAID.set(!drawn.view.summary.is_empty());
    if measured {
        let transfer = scope.kind == ScopeKind::Drive;
        if let Some(shown) = drawn_measure(app, state, controls, transfer) {
            shown.apply(&mut drawn.view);
        }
    }
    drawn
}

/// A delay's dry sound and echoes, and the beats behind them
fn echoes_view(
    mut view: ScopeView,
    state: &AppState,
    echoes: &Echoes,
    value: &impl Fn(&str) -> Option<f32>,
) -> Drawn {
    let mut handles = Vec::new();
    let Some(layout) = Layout::of(echoes, value) else {
        view.summary = if echoes.synced(value) {
            "tempo sync"
        } else {
            "no delay"
        }
        .into();
        return Drawn {
            view,
            ..Default::default()
        };
    };
    let Layout { time, first, .. } = layout;
    view.left = "history".into();
    view.right = "echoes".into();
    let taps = layout
        .taps
        .iter()
        .enumerate()
        .map(|(i, &(t, level))| EchoTap {
            x: x(t, layout.span),
            base: layout.lane(i).0,
            height: layout.height(i, level) - layout.lane(i).0,
        })
        .collect();
    view.echo_lanes = layout.lanes;
    view.span = seconds(layout.span).into();
    handles.push(PlotHandle {
        shown: true,
        name: "time".into(),
        label: "T".into(),
        on: true,
        x: x(time, layout.span),
        y: layout.height(1, first),
    });
    handles.push(PlotHandle {
        shown: echoes.feedback.is_some() && first > 1e-3,
        name: "feedback".into(),
        label: "F".into(),
        on: true,
        x: x(2.0 * time, layout.span),
        y: layout.height(2, first * echoes.feedback(value)),
    });
    let count = layout.taps.len().saturating_sub(1);
    view.summary = format!(
        "{} · {count} echo{}",
        seconds(time),
        if count == 1 { "" } else { "es" }
    )
    .into();
    Drawn {
        handles,
        view,
        taps,
        beats: beats(state.tempo(), layout.span),
        curves: Vec::new(),
    }
}

/// Points along a drawn line, across the plot
const CURVE_STEPS: usize = 360;
/// Cycles drawn at most and at least, and the bars they span otherwise
const MOST_CYCLES: f32 = 16.0;
const FEWEST_CYCLES: f32 = 2.0;

/// Height of an LFO's amount (0 to 1), 0 to 1 from the bottom: inside the
/// plot, the dots of its handles whole
fn cycle_height(amount: f32) -> f32 {
    0.1 + 0.8 * amount.clamp(0.0, 1.0)
}

/// Time across the plot of an LFO cycling every `period` seconds: a bar of
/// the tempo, from two cycles to sixteen
fn cycle_span(period: f32, bpm: f32) -> f32 {
    let bar = 4.0 * 60.0 / bpm;
    let bar = if bar.is_finite() && bar > 0.0 {
        bar
    } else {
        0.0
    };
    bar.clamp(FEWEST_CYCLES * period, MOST_CYCLES * period)
}

/// Phase (turns) where an LFO is lowest in its cycle
fn trough(cycle: &Cycle, value: &impl Fn(&str) -> Option<f32>) -> f32 {
    (0..64)
        .map(|i| i as f32 / 64.0)
        .filter_map(|p| Some((p, cycle.wave(value, p)?)))
        .fold(
            (0.75, f32::INFINITY),
            |low, (p, w)| {
                if w < low.1 {
                    (p, w)
                } else {
                    low
                }
            },
        )
        .0
}

/// A modulation's LFO: its cycles across a bar of the tempo (the right
/// channel's too when its phase differs), the first cycle's end dragged
/// across for the rate, its trough up and down for the depth
fn cycle_view(
    mut view: ScopeView,
    controls: &Controls,
    state: &AppState,
    cycle: &Cycle,
    value: &impl Fn(&str) -> Option<f32>,
) -> Drawn {
    let mut handles = Vec::new();
    let bpm = state.tempo();
    let Some(period) = cycle.period(value, bpm) else {
        view.summary = "stopped".into();
        return Drawn {
            view,
            ..Default::default()
        };
    };
    let span = HELD_SPAN.get().unwrap_or_else(|| cycle_span(period, bpm));
    view.left = "history".into();
    view.right = "cycle".into();
    view.span = seconds(span).into();
    CYCLE_SHARE.set(Some(period / span));
    let width = VIEW * plugin_view::aspect();
    let path = |offset: f32| -> Option<String> {
        let points: Option<Vec<(f32, f32)>> = (0..=CURVE_STEPS)
            .map(|i| {
                let t = span * i as f32 / CURVE_STEPS as f32;
                let amount = cycle.amount(value, t / period + offset)?;
                Some((x(t, span) * width, (1.0 - cycle_height(amount)) * VIEW))
            })
            .collect();
        points.map(line)
    };
    let stereo = cycle.stereo(value);
    let mut curves = Vec::new();
    if let Some(right) = stereo.and_then(|offset| path(-offset)) {
        curves.push(ScopeCurve {
            path: right.into(),
            label: "R".into(),
            x: x(span, span),
            y: 0.0,
            main: false,
            ..Default::default()
        });
    }
    let depth = cycle.depth(value);
    if let Some(left) = path(0.0) {
        curves.push(ScopeCurve {
            path: left.into(),
            label: if stereo.is_some() { "L" } else { "" }.into(),
            x: x(0.0, span),
            y: 1.0,
            main: true,
            ..Default::default()
        });
        let top = cycle.amount(value, 0.0).unwrap_or(1.0);
        handles.push(PlotHandle {
            shown: cycle.synced_beats(value).is_none(),
            name: "rate".into(),
            label: "T".into(),
            on: true,
            x: x(period, span),
            y: cycle_height(top),
        });
        let low = trough(cycle, value);
        handles.push(PlotHandle {
            shown: controls.has(cycle.depth.as_ref().map(|d| d.symbol.as_str())),
            name: "depth".into(),
            label: "D".into(),
            on: true,
            x: x(low * period, span),
            y: cycle_height(cycle.amount(value, low).unwrap_or(1.0 - depth)),
        });
    }
    let synced = if cycle.synced_beats(value).is_some() {
        " · sync"
    } else {
        ""
    };
    view.summary = format!(
        "{} · {:.0} % deep{synced}",
        hertz(1.0 / period),
        depth * 100.0
    )
    .into();
    Drawn {
        handles,
        view,
        beats: beats(bpm, span),
        curves,
        ..Default::default()
    }
}

/// Level of a reverb `t` seconds after its pre-delay, dB: straight down to
/// -60 dB at `rt60`, faded in over `rise` seconds by a swell
fn decay_db(t: f32, rt60: f32, rise: Option<f32>) -> f32 {
    let db = FLOOR * t / rt60;
    match rise {
        Some(rise) => (db + 20.0 * swell_at(t, rise).max(1e-6).log10()).max(FLOOR),
        None => db,
    }
}

/// A reverb's decay: from the end of its pre-delay down to -60 dB at its
/// decay time (RT60), a line per band when the low and high ones decay
/// their own way, rising first over its rise time when it swells in; the
/// middle line dragged across for the decay, its start for the pre-delay,
/// the top of the swell for its rise
fn decay_view(
    mut view: ScopeView,
    controls: &Controls,
    decay: &Decay,
    value: &impl Fn(&str) -> Option<f32>,
) -> Drawn {
    let mut handles = Vec::new();
    let Some(rt60) = decay.rt60(value) else {
        return Drawn {
            view,
            ..Default::default()
        };
    };
    let pre = decay.pre_delay(value);
    let bands: Vec<(&str, f32)> = [("lows", &decay.low), ("highs", &decay.high)]
        .into_iter()
        .filter_map(|(name, band)| Some((name, decay.band(band.as_ref()?, value)?)))
        .collect();
    let longest = bands.iter().map(|b| b.1).fold(rt60, f32::max);
    let span = HELD_SPAN.get().unwrap_or(pre + 1.1 * longest);
    view.left = "history".into();
    view.right = "decay".into();
    view.span = seconds(span).into();
    let width = VIEW * plugin_view::aspect();
    let rise = decay.rise(value);
    // Straight in dB from 0 dB at the end of the pre-delay to the floor, or
    // first rising with the swell
    let slope = |time: f32| {
        let steps = if rise.is_some() { CURVE_STEPS } else { 1 };
        line((0..=steps).map(|i| {
            let t = time * i as f32 / steps as f32;
            let db = decay_db(t, time, rise);
            (x(pre + t, span) * width, (1.0 - up(db)) * VIEW)
        }))
    };
    let mut curves: Vec<ScopeCurve> = bands
        .iter()
        .map(|&(name, time)| ScopeCurve {
            path: slope(time).into(),
            label: format!("{name} {}", seconds(time)).into(),
            x: x(pre + time, span),
            y: 0.0,
            main: false,
            ..Default::default()
        })
        .collect();
    curves.push(ScopeCurve {
        path: slope(rt60).into(),
        label: match bands.is_empty() {
            true => String::new(),
            false => format!("mids {}", seconds(rt60)),
        }
        .into(),
        x: x(pre + rt60, span),
        y: 0.0,
        main: true,
        ..Default::default()
    });
    // The middle of the slope, at -30 dB
    handles.push(PlotHandle {
        shown: true,
        name: "decay".into(),
        label: "T".into(),
        on: true,
        x: x(pre + rt60 / 2.0, span),
        y: up(decay_db(rt60 / 2.0, rt60, rise)),
    });
    if let Some(rise) = rise {
        handles.push(PlotHandle {
            shown: true,
            name: "rise".into(),
            label: "R".into(),
            on: true,
            x: x(pre + rise, span),
            y: up(decay_db(rise, rt60, Some(rise))),
        });
    }
    handles.push(PlotHandle {
        shown: controls.has(decay.pre_delay.as_ref().map(|p| p.0.as_str())),
        name: "pre-delay".into(),
        label: "P".into(),
        on: true,
        x: x(pre, span),
        // At the start of the line: at the floor when it swells in
        y: up(decay_db(0.0, rt60, rise)),
    });
    let mut summary = format!("RT60 {}", seconds(rt60));
    if pre > 0.0 {
        summary += &format!(" · pre {}", seconds(pre));
    }
    if let Some(rise) = rise {
        summary += &format!(" · swell {}", seconds(rise));
    }
    let crossovers: Vec<String> = [&decay.low, &decay.high]
        .into_iter()
        .filter_map(|b| value(b.as_ref()?.crossover.as_deref()?))
        .map(hertz)
        .collect();
    if !crossovers.is_empty() {
        summary += &format!(" · bands at {}", crossovers.join(" / "));
    }
    view.summary = summary.into();
    Drawn {
        handles,
        view,
        curves,
        ..Default::default()
    }
}

/// Height of a handle for an amount dragged up and down (a filter's
/// resonance, a tone knob), 0 to 1 from the bottom, and back
fn amount_y(amount: f32) -> f32 {
    0.15 + 0.7 * amount
}

fn amount_at(y: f32) -> f32 {
    ((y - 0.15) / 0.7).clamp(0.0, 1.0)
}

/// A filter's cutoff over its response: across at its frequency, up with
/// its resonance
fn cutoff_view(
    mut view: ScopeView,
    controls: &Controls,
    cutoff: &Cutoff,
    value: &impl Fn(&str) -> Option<f32>,
) -> Drawn {
    let mut handles = Vec::new();
    if let Some(freq) = value(&cutoff.frequency).filter(|f| f.is_finite() && *f > 0.0) {
        let resonance = cutoff.resonance.as_ref().and_then(|r| r.read(value));
        handles.push(PlotHandle {
            shown: true,
            name: "cutoff".into(),
            label: "F".into(),
            on: true,
            x: freq::x(freq),
            y: amount_y(resonance.unwrap_or(0.5)),
        });
        let mut summary = hertz(freq);
        if let (Some(amount), true) = (
            resonance,
            controls.has(cutoff.resonance.as_ref().map(|r| r.symbol.as_str())),
        ) {
            summary += &format!(" · resonance {:.0} %", amount * 100.0);
        }
        view.summary = summary.into();
    }
    Drawn {
        handles,
        view,
        ..Default::default()
    }
}

/// Height of a sweep's peak of gain `db`, 0 to 1 from the bottom, and back
fn peak_y(db: f32) -> f32 {
    (1.0 - (PEAK_TOP - db) / RESPONSE_RANGE).clamp(0.0, 1.0)
}

fn peak_db(y: f32) -> f32 {
    PEAK_TOP - RESPONSE_RANGE * (1.0 - y)
}

/// A sweep's peak at `centre` Hz and `q`, as a line across the wide plot
/// and the area under it
fn peak_paths(centre: f32, q: f32) -> (String, String) {
    let width = VIEW * plugin_view::aspect();
    let points: Vec<(f32, f32)> = freq::steps(RESPONSE_STEPS)
        .into_iter()
        .map(|f| {
            let y = (1.0 - peak_y(band_pass_db(f, centre, q))) * VIEW;
            (freq::x(f) * width, y)
        })
        .collect();
    (
        line(points.iter().copied()),
        plugin_view::area(points, VIEW),
    )
}

/// The position along a sweep (0 to 1) of `freq`, none for a sweep that
/// does not move
fn sweep_position(low: f32, high: f32, freq: f32) -> Option<f32> {
    let span = (high / low).ln();
    (span.abs() > 1e-6).then(|| ((freq / low).ln() / span).clamp(0.0, 1.0))
}

/// A wah's or envelope filter's sweep: the band between its ends over the
/// spectrum, a handle at each end of its travel along the top (dragged
/// across), one at the pedal on top of the peak its resonance gives
/// (across for the pedal, up and down for the resonance), and grey the
/// peak where the pedal sets it when a meter tells where the filter is
/// (drawn live, see `Live`)
fn sweep_view(
    mut view: ScopeView,
    controls: &Controls,
    sweep: &Sweep,
    value: &impl Fn(&str) -> Option<f32>,
) -> Drawn {
    view.right = "sweep".into();
    let Some((low, high)) = sweep.ends(value) else {
        return Drawn {
            view,
            ..Default::default()
        };
    };
    let q = sweep.q(value);
    let top = peak_y(20.0 * q.log10());
    view.sweep_from = freq::x(low);
    view.sweep_to = freq::x(high);
    let resonance = controls.has(sweep.resonance.as_deref());
    let mut handles = vec![
        PlotHandle {
            shown: controls.has(Some(&sweep.low)),
            name: "low".into(),
            label: "L".into(),
            on: true,
            x: view.sweep_from,
            y: SWEEP_ENDS,
        },
        PlotHandle {
            shown: controls.has(Some(&sweep.high)),
            name: "high".into(),
            label: "H".into(),
            on: true,
            x: view.sweep_to,
            y: SWEEP_ENDS,
        },
    ];
    let mut curves = Vec::new();
    let mut summary = format!("{} → {}", hertz(low), hertz(high));
    if let (Some(pedal), Some(at)) = (&sweep.pedal, sweep.pedal(value)) {
        let centre = sweep.frequency(value, at).unwrap_or(low);
        handles.push(PlotHandle {
            shown: controls.has(Some(&pedal.symbol)),
            name: "pedal".into(),
            label: "P".into(),
            on: true,
            x: freq::x(centre),
            y: top,
        });
        if sweep.position.is_some() {
            curves.push(ScopeCurve {
                path: peak_paths(centre, q).0.into(),
                label: Default::default(),
                x: freq::x(centre),
                y: top,
                main: false,
                ..Default::default()
            });
        }
        summary += &format!(" · pedal {:.0} %", at * 100.0);
    }
    if resonance {
        summary += &format!(" · Q {q:.1}");
    }
    view.summary = summary.into();
    Drawn {
        handles,
        view,
        curves,
        ..Default::default()
    }
}

/// Height of each string, low E first, and of the shift's handle, 0 to 1
/// from the bottom
const STRINGS: [f32; 6] = [0.3, 0.4, 0.5, 0.6, 0.7, 0.8];
const SHIFT_HANDLE: f32 = 0.12;
/// Widest shift drawn either way, semitones
const SHIFT_SPAN: f32 = 36.0;

/// The semitones across the neck: the control's range, at least an octave
/// either way, at most three
fn shift_range(controls: &Controls, shift: &Shift) -> (f32, f32) {
    let (min, max) = controls.range(Some(&shift.control));
    let ends = [min, max].map(|v| shift.semitones_of(v).unwrap_or(0.0));
    let low = ends[0].min(ends[1]).clamp(-SHIFT_SPAN, -12.0).floor();
    let high = ends[0].max(ends[1]).clamp(12.0, SHIFT_SPAN).ceil();
    (low, high)
}

/// The strings of a guitar as the shift retunes them: a fret per semitone,
/// the nut at no shift, each string's open note on the left and the note it
/// plays now where the shift is
fn shift_view(
    mut view: ScopeView,
    controls: &Controls,
    shift: &Shift,
    value: &impl Fn(&str) -> Option<f32>,
) -> Drawn {
    let mut handles = Vec::new();
    let Some(semitones) = shift.semitones(value) else {
        return Drawn {
            view,
            ..Default::default()
        };
    };
    let (low, high) = shift_range(controls, shift);
    let span = high - low;
    let across = |st: f32| x(st.clamp(low, high) - low, span);
    let beats = (low as i32..=high as i32)
        .map(|st| PlotBeat {
            x: across(st as f32),
            bar: st % 12 == 0,
        })
        .collect();
    let width = VIEW * plugin_view::aspect();
    let at = across(semitones);
    let whole = semitones.round();
    let mut curves = Vec::new();
    // Only the low string is named: it names the tuning, and six names
    // stacked a few pixels apart would cover each other
    for (string, (&open, &height)) in STANDARD_TUNING.iter().zip(&STRINGS).enumerate() {
        let y = (1.0 - height) * VIEW;
        let named = |note: i32| match string {
            0 => note_name(note).into(),
            _ => Default::default(),
        };
        curves.push(ScopeCurve {
            path: line([(0.0, y), (width, y)]).into(),
            label: named(open),
            x: 0.0,
            y: height,
            main: false,
            ..Default::default()
        });
        // The note it plays now, as a fret held
        curves.push(ScopeCurve {
            path: line([(at * width, y - 30.0), (at * width, y + 30.0)]).into(),
            label: named(open + whole as i32),
            x: at,
            y: height,
            main: true,
            ..Default::default()
        });
    }
    handles.push(PlotHandle {
        shown: true,
        name: "shift".into(),
        label: format!("{whole:+}").into(),
        on: true,
        x: at,
        y: SHIFT_HANDLE,
    });
    view.summary = if (semitones - whole).abs() < 0.005 {
        let name = shift_name(whole as i32);
        match whole == 0.0 {
            true => name,
            false => format!("{whole:+} st · {name}"),
        }
    } else {
        format!("{semitones:+.2} st")
    }
    .into();
    Drawn {
        handles,
        view,
        beats,
        curves,
        ..Default::default()
    }
}

/// A drive's tone knobs over its response: each across at the part of the
/// spectrum it works on, up as far as it is turned
fn tone_view(view: ScopeView, tone: &ToneStack, value: &impl Fn(&str) -> Option<f32>) -> Drawn {
    let handles = tone
        .bands
        .iter()
        .map(|band| PlotHandle {
            shown: true,
            name: band.band.name().into(),
            label: band.band.label().into(),
            on: true,
            x: freq::x(band.band.frequency()),
            y: amount_y(band.level.read(value).unwrap_or(0.5)),
        })
        .collect();
    Drawn {
        view,
        handles,
        ..Default::default()
    }
}

/// What is measured of a block, as drawn: its response across the wide
/// plot and what it says ("+18 dB at 720 Hz", "clips at -24 dBFS"), and a
/// drive's transfer in the square, beside the line a clean one would follow
struct Shown {
    response: String,
    summary: String,
    transfer: String,
    clean: String,
}

impl Shown {
    fn apply(self, view: &mut ScopeView) {
        view.response = self.response.into();
        view.transfer = self.transfer.into();
        view.transfer_clean = self.clean.into();
        if !SAID.get() {
            view.summary = self.summary.into();
        }
    }
}

/// What is measured of the selected block at its settings (its response,
/// and its `transfer` if asked); measured first if not yet, then drawn when
/// it comes
fn drawn_measure(
    app: &App,
    state: &AppState,
    controls: &Controls,
    transfer: bool,
) -> Option<Shown> {
    let values = controls.values();
    let setting = Setting {
        uri: controls.uri.clone(),
        values: values.iter().map(|&(i, v)| (i, v.to_bits())).collect(),
    };
    let measured = MEASURED.with_borrow(|m| {
        m.as_ref()
            .filter(|(s, _)| *s == setting)
            .map(|(_, measured)| measured.clone())
    });
    if measured.is_none() && ASKED.with_borrow(|a| a.as_ref() != Some(&setting)) {
        let levels = match transfer {
            true => transfer_levels(),
            false => Vec::new(),
        };
        ask(app, state, setting, values, levels);
    }
    shown(&measured?)
}

/// Levels of the sine played through a drive, peak dBFS
fn transfer_levels() -> Vec<f32> {
    let steps = (-TRANSFER_FROM / TRANSFER_STEP) as usize;
    (0..=steps)
        .map(|i| TRANSFER_FROM + TRANSFER_STEP * i as f32)
        .collect()
}

/// A measure as drawn: the response (gains in dB at
/// `freq::steps(RESPONSE_STEPS)`) as a line across the wide plot, its
/// loudest gain near the top; the transfer, if any, in the square
fn shown(measured: &Measured) -> Option<Shown> {
    let freqs = freq::steps(RESPONSE_STEPS);
    let (peak, at) =
        measured
            .gains
            .iter()
            .zip(&freqs)
            .fold((f32::NEG_INFINITY, 0.0), |best, (&g, &f)| {
                if g > best.0 {
                    (g, f)
                } else {
                    best
                }
            });
    if !peak.is_finite() {
        return None;
    }
    // The loudest gain an eighth of the range from the top, on 6 dB steps
    let top = ((peak + RESPONSE_RANGE / 8.0) / 6.0).ceil() * 6.0;
    let width = VIEW * plugin_view::aspect();
    let response = line(measured.gains.iter().zip(&freqs).map(|(&g, &f)| {
        let y = ((top - g) / RESPONSE_RANGE).clamp(0.0, 1.0) * VIEW;
        (freq::x(f) * width, y)
    }));
    let mut summary = format!("{peak:+.0} dB at {}", hertz(at));
    let (mut transfer, mut clean) = (String::new(), String::new());
    if let Some(drawn) = drawn_transfer(&measured.transfer) {
        transfer = drawn.0;
        clean = drawn.1;
        if let Some(knee) = drawn.2 {
            summary += &format!(" · clips at {knee:.0} dBFS");
        }
    }
    Some(Shown {
        response,
        summary,
        transfer,
        clean,
    })
}

/// A drive's levels out against `transfer_levels` in the square (level in
/// across, out up, as many dB each way, the loudest near the top), the line
/// of a clean gain as much as its most, and the level in where it falls
/// `CLIPPED` dB below that line: where it clips
fn drawn_transfer(out: &[f32]) -> Option<(String, String, Option<f32>)> {
    let levels = transfer_levels();
    if out.len() != levels.len() || out.iter().any(|l| !l.is_finite()) {
        return None;
    }
    let range = -TRANSFER_FROM;
    let loudest = out.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let top = ((loudest + range / 8.0) / 6.0).ceil() * 6.0;
    let point = |level: f32, out: f32| {
        (
            (level - TRANSFER_FROM) / range * VIEW,
            ((top - out) / range).clamp(0.0, 1.0) * VIEW,
        )
    };
    let transfer = line(levels.iter().zip(out).map(|(&l, &o)| point(l, o)));
    let (most, from) = levels.iter().zip(out).map(|(&l, &o)| (o - l, l)).fold(
        (f32::NEG_INFINITY, TRANSFER_FROM),
        |best, g| {
            if g.0 > best.0 {
                g
            } else {
                best
            }
        },
    );
    // Up to where it leaves the square
    let last = (top - most).min(0.0);
    let clean = line([
        point(TRANSFER_FROM, TRANSFER_FROM + most),
        point(last, last + most),
    ]);
    let knee = levels
        .iter()
        .zip(out)
        .find(|&(&l, &o)| l > from && o - l < most - CLIPPED)
        .map(|(&l, _)| l);
    Some((transfer, clean, knee))
}

/// Measure `setting` on the chain builder (its transfer at `levels` too, if
/// any); the view is drawn again when it comes
fn ask(app: &App, state: &AppState, setting: Setting, values: Vec<(usize, f32)>, levels: Vec<f32>) {
    let weak = app.as_weak();
    let asked = setting.clone();
    let probe = Probe {
        uri: setting.uri.clone(),
        values,
        freqs: freq::steps(RESPONSE_STEPS),
        levels,
        done: Box::new(move |measured| {
            let Some(measured) = measured else { return };
            crate::ui(&weak, move |app| {
                // Drawn if still the one shown
                let current = ASKED.with_borrow(|a| a.as_ref() == Some(&asked));
                let drawn = shown(&measured);
                MEASURED.set(Some((asked, measured)));
                let mut view = app.get_selected_scope();
                if let (true, Some(drawn)) = (current && view.shown, drawn) {
                    drawn.apply(&mut view);
                    app.set_selected_scope(view);
                }
            });
        }),
    };
    if state.measure_response(probe) {
        ASKED.set(Some(setting));
    }
}

/// A handle of the view dragged to (`x`, `y`): a delay's first echo across
/// (its time) or its second up and down (the feedback, against the first);
/// an LFO's first cycle across (its rate) or its trough up and down (the
/// depth); a reverb's slope across (its decay) or its start (the pre-delay);
/// a filter's cutoff across (its frequency) and up (its resonance); a pitch
/// shifter's shift across, fret by fret; a drive's tone knob up and down
pub(crate) fn drag(
    app: &App,
    state: &AppState,
    controls: &Controls,
    scope: &Scope,
    handle: &str,
    x: f32,
    y: f32,
) {
    let value = |symbol: &str| controls.value(symbol);
    // Dragged against the time across when the drag began: the plot follows
    // what is dragged
    let held = |span: f32| {
        let span = HELD_SPAN.get().unwrap_or(span);
        HELD_SPAN.set(Some(span));
        span
    };
    match &scope.drawn {
        Some(Lines::Echoes(echoes)) => {
            let Some(layout) = Layout::of(echoes, &value) else {
                return;
            };
            if handle == "time" {
                let time = seconds_at(x, held(layout.span)).max(0.001);
                controls.set(app, Some(&echoes.time), echoes.time_value(time));
            } else if let Some(feedback) = &echoes.feedback {
                let amount = layout.amplitude(2, y) / layout.first;
                controls.set(
                    app,
                    Some(&feedback.symbol),
                    feedback.value(amount.clamp(0.0, 0.99)),
                );
            }
        }
        Some(Lines::Cycle(cycle)) => {
            let bpm = state.tempo();
            let Some(period) = cycle.period(&value, bpm) else {
                return;
            };
            if handle == "rate" {
                let period = seconds_at(x, held(cycle_span(period, bpm))).max(0.001);
                controls.set(app, Some(&cycle.rate), 1.0 / period);
            } else if let Some(depth) = &cycle.depth {
                // The trough is at 1 - depth
                let amount = ((y - 0.1) / 0.8).clamp(0.0, 1.0);
                controls.set(app, Some(&depth.symbol), depth.value(1.0 - amount));
            }
        }
        Some(Lines::Decay(decay)) => {
            let Some(rt60) = decay.rt60(&value) else {
                return;
            };
            let pre = decay.pre_delay(&value);
            let longest = [&decay.low, &decay.high]
                .into_iter()
                .filter_map(|b| decay.band(b.as_ref()?, &value))
                .fold(rt60, f32::max);
            let at = seconds_at(x, held(pre + 1.1 * longest));
            let rise = decay.swell.as_ref().and_then(|s| s.rise.as_ref());
            match (handle, rise) {
                // The handle is halfway down the slope
                ("decay", _) => {
                    let time = (2.0 * (at - pre)).max(0.01);
                    controls.set(app, Some(&decay.time), decay.time_value(time));
                }
                ("rise", Some((symbol, seconds))) => {
                    controls.set(app, Some(symbol), (at - pre).max(0.0) / seconds);
                }
                _ => {
                    if let Some((symbol, seconds)) = &decay.pre_delay {
                        controls.set(app, Some(symbol), at.max(0.0) / seconds);
                    }
                }
            }
        }
        Some(Lines::Cutoff(cutoff)) => {
            controls.set(app, Some(&cutoff.frequency), freq::at(x));
            if let Some(resonance) = &cutoff.resonance {
                controls.set(app, Some(&resonance.symbol), resonance.value(amount_at(y)));
            }
        }
        Some(Lines::Sweep(sweep)) => {
            let Some((low, high)) = sweep.ends(&value) else {
                return;
            };
            let freq = freq::at(x);
            match handle {
                "low" => controls.set(app, Some(&sweep.low), freq),
                "high" => controls.set(app, Some(&sweep.high), freq),
                _ => {
                    if let (Some(pedal), Some(at)) = (&sweep.pedal, sweep_position(low, high, freq))
                    {
                        controls.set(app, Some(&pedal.symbol), pedal.value(at));
                    }
                    let q = 10f32.powf(peak_db(y) / 20.0);
                    controls.set(app, sweep.resonance.as_deref(), q);
                }
            }
        }
        Some(Lines::Shift(shift)) => {
            // Whole semitones, as frets
            let (low, high) = shift_range(controls, shift);
            let semitones = (low + seconds_at(x, high - low)).round().clamp(low, high);
            controls.set(app, Some(&shift.control), shift.value(semitones));
        }
        Some(Lines::Tone(tone)) => {
            // Up and down only: each knob stays on its part of the spectrum
            if let Some(band) = tone.bands.iter().find(|b| b.band.name() == handle) {
                controls.set(
                    app,
                    Some(&band.level.symbol),
                    band.level.value(amount_at(y)),
                );
            }
        }
        None => {}
    }
}

/// The handle dragged was let go
pub(crate) fn released() {
    HELD_SPAN.set(None);
}

/// What went through, frame after frame
#[derive(Default)]
pub(crate) struct Live {
    history: History,
}

impl Live {
    /// Show the samples that went in and out since the last frame (`recent`),
    /// `elapsed` seconds ago, and what the plugin's meters tell (see
    /// [`read_meters`])
    pub fn frame(
        &mut self,
        app: &App,
        state: &AppState,
        tap: &BlockTap,
        recent: (&[f32], &[f32]),
        elapsed: f32,
    ) {
        let view = app.get_selected_scope();
        let mut live = ScopeLive::default();
        if view.right == "history" || view.left == "history" {
            self.history.levels(recent.0, recent.1, RELEASE * elapsed);
            self.history.push(0.0);
            // In the square, else across
            let aspect = match view.left == "history" {
                true => 1.0,
                false => plugin_view::aspect(),
            };
            live.history_in = self.history.area(false, aspect).into();
            live.history_out = self.history.area(true, aspect).into();
        }
        // Read only for the views that draw what the plugin's meters say
        if matches!(view.right.as_str(), "cycle" | "sweep" | "decay") {
            if let Some(controls) = Controls::of_selection(app, state) {
                if let Some(PluginView::Scope(scope)) = controls.view.as_deref() {
                    read_meters(&controls, scope, tap, &mut live);
                }
            }
        }
        if live != app.get_selected_scope_live() {
            app.set_selected_scope_live(live);
        }
    }
}

/// What the selected block's meters say now: where its LFO is in the
/// first cycle drawn, where its sweep's filter is (else where its pedal
/// sets it), the level its swell lets through
fn read_meters(controls: &Controls, scope: &Scope, tap: &BlockTap, live: &mut ScopeLive) {
    let meter = |symbol: &str| {
        let port = controls.info()?.ports.iter().find(|p| p.symbol == symbol)?;
        tap.control(port.index).filter(|v| v.is_finite())
    };
    let value = |symbol: &str| controls.value(symbol);
    if let (Some(cycle), Some(share)) = (scope.cycle(), CYCLE_SHARE.get()) {
        if let Some(phase) = cycle.phase.as_deref().and_then(meter) {
            live.cursor_shown = true;
            live.cursor = x(phase.rem_euclid(1.0) * share, 1.0);
        }
    }
    if let Some(sweep) = scope.sweep() {
        let at = (sweep.position.as_deref().and_then(meter)).or_else(|| sweep.pedal(&value));
        if let Some(centre) = at.and_then(|at| sweep.frequency(&value, at)) {
            let (peak, fill) = peak_paths(centre, sweep.q(&value));
            live.cursor_shown = true;
            live.cursor = freq::x(centre);
            live.peak = peak.into();
            live.peak_fill = fill.into();
            live.peak_text = hertz(centre).into();
        }
    }
    let swell = scope.decay().and_then(|d| d.swell.as_ref());
    if let Some(level) = swell.and_then(|s| meter(&s.level)) {
        live.swell_shown = true;
        live.swell = level.clamp(0.0, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_axis_goes_both_ways() {
        assert!((seconds_at(x(0.25, 1.0), 1.0) - 0.25).abs() < 1e-5);
    }

    #[test]
    fn beats_follow_the_tempo() {
        // 120 BPM over 2.1 s: four beats, the fourth starts a bar
        let b = beats(120.0, 2.1);
        assert_eq!(b.len(), 4);
        assert!(b.windows(2).all(|w| w[0].x < w[1].x));
        assert_eq!(b.iter().filter(|b| b.bar).count(), 1);
        assert!(b.last().is_some_and(|b| b.bar));
        // Too many, or no tempo: none
        assert!(beats(300.0, 60.0).is_empty());
        assert!(beats(0.0, 2.0).is_empty());
        assert!(beats(f32::NAN, 2.0).is_empty());
    }

    #[test]
    fn an_lfo_spans_a_bar_within_its_cycles() {
        // 2 Hz at 120 BPM: a 2 s bar holds four cycles
        assert_eq!(cycle_span(0.5, 120.0), 2.0);
        // Slow: two cycles at least; fast: sixteen at most
        assert_eq!(cycle_span(4.0, 120.0), 8.0);
        assert_eq!(cycle_span(0.01, 120.0), 0.16);
        // No tempo: two cycles
        assert_eq!(cycle_span(0.5, 0.0), 1.0);
        assert!(cycle_height(0.0) > 0.0 && cycle_height(1.0) < 1.0);
    }

    #[test]
    fn a_drive_clips_where_it_falls_below_a_clean_gain() {
        let levels = transfer_levels();
        assert_eq!(
            (levels.first(), levels.last()),
            (Some(&TRANSFER_FROM), Some(&0.0))
        );
        // 20 dB of gain, clean: no knee
        let clean: Vec<f32> = levels.iter().map(|l| l + 20.0).collect();
        assert_eq!(drawn_transfer(&clean).map(|t| t.2), Some(None));
        // The same, flat from -6 dBFS out (from -26 in): it clips once it
        // is 3 dB below, at -21 dBFS in
        let clipped: Vec<f32> = clean.iter().map(|o| o.min(-6.0)).collect();
        assert_eq!(drawn_transfer(&clipped).map(|t| t.2), Some(Some(-21.0)));
        // Not measured
        assert_eq!(drawn_transfer(&[]).map(|t| t.2), None);
    }

    /// A reverb's band labels close together go side by side, the span's
    /// tag giving way; apart, they stay at their curves
    #[test]
    fn labels_do_not_overlap() {
        let curve = |label: &str, x: f32, main: bool| ScopeCurve {
            label: label.into(),
            x,
            main,
            ..Default::default()
        };
        let mut span = SharedString::from("3.0 s");
        let mut curves = vec![
            curve("lows 2.8 s", 0.86, false),
            curve("highs 1.2 s", 0.45, false),
            curve("mids 2.5 s", 0.78, true),
        ];
        stack_labels(&mut curves, &mut span, (640.0, 60.0));
        let near = |a: f32, b: f32| (a - b).abs() < 1e-4;
        let (lows, highs, mids) = (&curves[0], &curves[1], &curves[2]);
        // The main one stays at its curve, the low band's goes past it
        assert!(near(mids.label_x, 0.78) && mids.row == 0);
        assert!(near(highs.label_x, 0.45) && highs.row == 0);
        let w = |c: &ScopeCurve| tag_width(&c.label) / 640.0;
        assert_eq!(lows.row, 0);
        assert!(lows.label_x - w(lows) / 2.0 >= mids.label_x + w(mids) / 2.0);
        assert!(span.is_empty());

        // Apart: where they are, the span kept
        let mut span = SharedString::from("3.0 s");
        let mut apart = vec![curve("lows 4 s", 0.3, false), curve("mids 2 s", 0.6, true)];
        stack_labels(&mut apart, &mut span, (640.0, 60.0));
        assert!(apart.iter().all(|c| near(c.label_x, c.x) && c.row == 0));
        assert_eq!(span, "3.0 s");

        // Not laid out yet: at their curves
        let mut fresh = vec![
            curve("lows 2.8 s", 0.84, false),
            curve("mids 2.5 s", 0.78, true),
        ];
        stack_labels(&mut fresh, &mut span, (0.0, 0.0));
        assert!(fresh.iter().all(|c| c.label_x == c.x && c.row == 0));
    }
}
