//! Shared by the views drawn above a block's parameters (eq_ui, dynamics_ui,
//! scope_ui, step_ui): the block's controls as the editor shows them, each view read
//! once per plugin, the plot the views are drawn in and their paths. Rust
//! draws, and reads the handles back: the UI only gives positions
//! (PlotEvents), as fractions of the plot from its bottom left.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;

use slint::{ComponentHandle, Model, ModelRc, VecModel};

use pedalboard::plugins::lv2_host::Catalogue;
use pedalboard::plugins::scanner::{PluginInfo, PortInfo};
use pedalboard::plugins::view_infer::PluginView;
use pedalboard::state::AppState;

use crate::{dynamics_ui, eq_ui, id, model, scope_ui, step_ui, App, PlotEvents};

/// Path coordinates: a plot is VIEW high and VIEW × its aspect wide (a Path
/// keeps the proportions of its box)
pub(crate) const VIEW: f32 = 1000.0;

thread_local! {
    /// Width over height of the wide plot of the view shown (one at a time),
    /// as last laid out
    static ASPECT: Cell<f32> = const { Cell::new(3.0) };
    /// Its width and height, logical pixels
    static SIZE: Cell<(f32, f32)> = const { Cell::new((0.0, 0.0)) };
    /// A handle is setting its controls (see `turn`): no redraw for each
    static TURNING: Cell<bool> = const { Cell::new(false) };
}

/// Width over height of the wide plot
pub(crate) fn aspect() -> f32 {
    ASPECT.get()
}

/// Width and height of the wide plot, logical pixels (0 before it is laid
/// out)
pub(crate) fn size() -> (f32, f32) {
    SIZE.get()
}

/// The selected block's plugin, its view, and the editor's values of its
/// controls
pub(crate) struct Controls {
    pub uri: String,
    catalogue: Arc<Catalogue>,
    /// The plugin's view (see `view_infer`), read once per scan
    pub view: Option<Arc<PluginView>>,
    /// Editor row of each control input, by symbol: rows are numbered
    /// like the plugin's control inputs
    rows: HashMap<String, usize>,
    values: HashMap<usize, f32>,
    /// `set` puts controls back to their default, whatever the value asked
    to_default: bool,
}

impl Controls {
    pub fn of_selection(app: &App, state: &AppState) -> Option<Self> {
        let instance_id = id(app.get_selected_instance_id())?;
        let uri = state.plugin_uri(instance_id)?;
        let catalogue = state.lv2_host.scanner();
        let info = catalogue.find_by_uri(&uri)?;
        let rows = info
            .control_inputs()
            .enumerate()
            .map(|(row, p)| (p.symbol.clone(), row))
            .collect();
        let view = catalogue.view(&uri);
        let values = app
            .get_selected_parameters()
            .iter()
            .filter_map(|p| Some((usize::try_from(p.index).ok()?, p.value)))
            .collect();
        Some(Self {
            uri,
            catalogue,
            view,
            rows,
            values,
            to_default: false,
        })
    }

    /// The plugin, as scanned
    pub fn info(&self) -> Option<&PluginInfo> {
        self.catalogue.find_by_uri(&self.uri)
    }

    /// Editor row and port of a control input
    fn port(&self, symbol: &str) -> Option<(usize, &PortInfo)> {
        let row = *self.rows.get(symbol)?;
        Some((row, self.info()?.control_inputs().nth(row)?))
    }

    pub fn value(&self, symbol: &str) -> Option<f32> {
        let (row, port) = self.port(symbol)?;
        Some(self.values.get(&row).copied().unwrap_or(port.default))
    }

    /// Value of every control, by its row (as `PluginInstance::set_parameter`
    /// takes it)
    pub fn values(&self) -> Vec<(usize, f32)> {
        let mut values: Vec<(usize, f32)> = self
            .rows
            .keys()
            .filter_map(|symbol| Some((self.port(symbol)?.0, self.value(symbol)?)))
            .collect();
        values.sort_by_key(|(row, _)| *row);
        values
    }

    /// The control exists (a handle on it can be dragged)
    pub fn has(&self, symbol: Option<&str>) -> bool {
        symbol.is_some_and(|s| self.rows.contains_key(s))
    }

    pub fn range(&self, symbol: Option<&str>) -> (f32, f32) {
        symbol
            .and_then(|s| self.port(s))
            .map_or((0.0, 0.0), |(_, p)| (p.min, p.max))
    }

    /// Turn a control to `value` (or back to its default, see
    /// `to_default`), within its range, as its knob would
    pub fn set(&self, app: &App, symbol: Option<&str>, value: f32) {
        let Some((row, port)) = symbol.and_then(|s| self.port(s)) else {
            return;
        };
        let value = if self.to_default { port.default } else { value };
        if let Some(value) = within(port, value) {
            app.invoke_set_parameter(app.get_selected_instance_id(), row as i32, value);
        }
    }
}

/// `value` within the range of a control (None: the range cannot be read)
fn within(port: &PortInfo, value: f32) -> Option<f32> {
    let (low, high) = (port.min.min(port.max), port.max.max(port.min));
    // A range from the plugin's metadata: clamp panics on NaN bounds
    (!low.is_nan() && !high.is_nan()).then(|| value.clamp(low, high))
}

/// Answer the views' plots and handles
pub(crate) fn setup(app: &App, state: &Arc<AppState>) {
    let events = app.global::<PlotEvents>();
    macro_rules! answer {
        ($setter:ident, |$app:ident, $state:ident $(, $arg:ident)*| $body:expr) => {{
            let (weak, state) = (app.as_weak(), state.clone());
            events.$setter(move |$($arg),*| {
                if let Some($app) = weak.upgrade() {
                    let $state: &AppState = &state;
                    $body;
                }
            });
        }};
    }
    answer!(on_resized, |app, state, w, h| resized(&app, state, w, h));
    answer!(on_drag, |app, state, handle, x, y| drag(
        &app, state, &handle, x, y
    ));
    answer!(on_double_tapped, |app, state, handle| double_tapped(
        &app, state, &handle
    ));
    answer!(on_released, |app, state| released(&app, state));
}

/// Show the view of the selected block, and hide the others: a plugin has
/// one view at most (see `view_infer::infer`)
pub(crate) fn refresh(app: &App, state: &AppState) {
    if TURNING.get() {
        return;
    }
    let controls = Controls::of_selection(app, state);
    let view = controls
        .as_ref()
        .and_then(|c| Some((c, c.view.as_deref()?)));
    let (mut step, mut eq, mut dynamics, mut scope) = (false, None, None, None);
    match view {
        Some((_, PluginView::StepGrid(_))) => step = true,
        Some((c, PluginView::Eq(display))) => eq = Some((c, display)),
        Some((c, PluginView::Dynamics(d))) => dynamics = Some((c, d)),
        Some((c, PluginView::Scope(s))) => scope = Some((c, s)),
        None => {}
    }
    step_ui::refresh(app, state, step);
    eq_ui::refresh(app, eq);
    dynamics_ui::refresh(app, dynamics);
    scope_ui::refresh(app, state, scope);
}

/// The wide plot was laid out at `width` × `height`: the view is drawn
/// again for its shape and size (where the scope's labels go)
pub(crate) fn resized(app: &App, state: &AppState, width: f32, height: f32) {
    let changed = SIZE.replace((width, height)) != (width, height);
    if changed && width > 0.0 && height > 0.0 {
        ASPECT.set(width / height);
        refresh(app, state);
    }
}

/// A handle was dragged to (`x`, `y`): passed to the view shown
pub(crate) fn drag(app: &App, state: &AppState, handle: &str, x: f32, y: f32) {
    if let Some(controls) = Controls::of_selection(app, state) {
        turn(app, state, &controls, handle, x, y);
        refresh(app, state);
    }
}

/// Set the controls `handle` stands for, from its place (`x`, `y`). The
/// caller draws the view again, once: Slint loses a row changed twice in the
/// same event (see `in_place`).
fn turn(app: &App, state: &AppState, controls: &Controls, handle: &str, x: f32, y: f32) {
    TURNING.set(true);
    match controls.view.as_deref() {
        Some(PluginView::Eq(display)) => {
            if let Some(band) = band(handle) {
                eq_ui::drag(app, controls, display, band, x, y);
            }
        }
        Some(PluginView::Dynamics(d)) => dynamics_ui::drag(app, controls, d, handle, x, y),
        Some(PluginView::Scope(scope)) => scope_ui::drag(app, state, controls, scope, handle, x, y),
        Some(PluginView::StepGrid(_)) | None => {}
    }
    TURNING.set(false);
}

/// The handle dragged was let go: the view is drawn again, for the time
/// across that the drag held still
pub(crate) fn released(app: &App, state: &AppState) {
    scope_ui::released();
    refresh(app, state);
}

/// A handle was double-tapped: an EQ band with a switch goes on or off, any
/// other handle puts the controls it drags back to their defaults
pub(crate) fn double_tapped(app: &App, state: &AppState, handle: &str) {
    let Some(mut controls) = Controls::of_selection(app, state) else {
        return;
    };
    if let (Some(PluginView::Eq(display)), Some(band)) = (controls.view.as_deref(), band(handle)) {
        if eq_ui::toggle(app, &controls, display, band) {
            return;
        }
    }
    // The drag says which controls, the place does not matter
    controls.to_default = true;
    turn(app, state, &controls, handle, 0.5, 0.5);
    released(app, state);
}

/// `rows` in the model `current`, changed in place when it has as many: a
/// new model re-creates the elements shown from it, and drops a handle being
/// dragged. The same model back means nothing to set.
pub(crate) fn in_place<T: Clone + PartialEq + 'static>(
    current: &ModelRc<T>,
    rows: Vec<T>,
) -> ModelRc<T> {
    match current.as_any().downcast_ref::<VecModel<T>>() {
        Some(shown) if shown.row_count() == rows.len() => {
            for (i, row) in rows.into_iter().enumerate() {
                if shown.row_data(i).as_ref() != Some(&row) {
                    shown.set_row_data(i, row);
                }
            }
            current.clone()
        }
        _ => model(rows),
    }
}

/// Name of the handle of an EQ band, and back
pub(crate) fn band_handle(band: usize) -> String {
    format!("band {band}")
}

fn band(handle: &str) -> Option<usize> {
    handle.strip_prefix("band ")?.parse().ok()
}

/// Line through `points`, in path coordinates
pub(crate) fn line(points: impl IntoIterator<Item = (f32, f32)>) -> String {
    let mut path = String::new();
    for (i, (x, y)) in points.into_iter().enumerate() {
        let cmd = if i == 0 { 'M' } else { 'L' };
        path += &format!("{cmd} {x:.1} {y:.1} ");
    }
    path
}

/// Area between the line through `points` and the height `base` (empty
/// without points)
pub(crate) fn area(points: impl IntoIterator<Item = (f32, f32)>, base: f32) -> String {
    let mut path = String::new();
    let mut last = None;
    for (x, y) in points {
        if last.is_none() {
            path += &format!("M {x:.1} {base:.1} ");
        }
        path += &format!("L {x:.1} {y:.1} ");
        last = Some(x);
    }
    match last {
        Some(x) => path + &format!("L {x:.1} {base:.1} Z"),
        None => path,
    }
}

/// Frequency axis of the EQ curve and the spectra, log scale; FreqAxis in
/// plot.slint draws its lines
pub(crate) mod freq {
    const LOW: f32 = 20.0;
    const HIGH: f32 = 20_000.0;

    /// Where `freq` sits across, 0 to 1
    pub fn x(freq: f32) -> f32 {
        ((freq / LOW).ln() / (HIGH / LOW).ln()).clamp(0.0, 1.0)
    }

    /// The frequency at `x` across
    pub fn at(x: f32) -> f32 {
        LOW * (HIGH / LOW).powf(x)
    }

    /// `steps` + 1 frequencies, evenly spread across
    pub fn steps(steps: usize) -> Vec<f32> {
        (0..=steps).map(|i| at(i as f32 / steps as f32)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_join_their_points() {
        assert_eq!(line([(0.0, 1.0), (2.0, 3.0)]), "M 0.0 1.0 L 2.0 3.0 ");
        assert_eq!(
            area([(0.0, 1.0), (2.0, 3.0)], 10.0),
            "M 0.0 10.0 L 0.0 1.0 L 2.0 3.0 L 2.0 10.0 Z"
        );
        assert_eq!(area([], 10.0), "");
    }

    #[test]
    fn a_control_stays_within_its_range() {
        let port = |min, max| PortInfo {
            min,
            max,
            ..Default::default()
        };
        assert_eq!(within(&port(-24.0, 24.0), 3.0), Some(3.0));
        assert_eq!(within(&port(-24.0, 24.0), 90.0), Some(24.0));
        // Bounds the wrong way round, or missing
        assert_eq!(within(&port(24.0, -24.0), -90.0), Some(-24.0));
        assert_eq!(within(&port(f32::NAN, f32::NAN), 0.5), None);
    }

    #[test]
    fn the_frequency_axis_goes_both_ways() {
        assert!((freq::at(freq::x(1000.0)) - 1000.0).abs() < 0.1);
        assert_eq!(freq::steps(4).len(), 5);
        assert_eq!(band(&band_handle(3)), Some(3));
    }
}
