//! The rack: the chain of blocks, their names, colours and bypass, and the block editor

use super::models_ui::{file_slots, pack_picture};
use super::*;

pub(crate) fn refresh_chain(app: &App, state: &AppState) {
    let chain = state.chain();
    let chain_layout::ChainLayout {
        nodes,
        connectors,
        width,
        min_y,
        max_y,
        ..
    } = chain_layout::layout_chain_with(&chain.nodes, &state.signal_map(&chain));

    let plate_size = plates::block_size(app, 1.0);
    let nodes: Vec<PositionedNode> = nodes
        .into_iter()
        .map(|n| {
            // An OpenRig FX block is drawn in its own look; else only a
            // picture of the gear's face stands for the block
            let look = (!n.is_split)
                .then(|| state.plugin_faceplate(&n.uri))
                .flatten();
            let face = if n.is_split || look.is_some() {
                None
            } else {
                store_picture(&n.uri).filter(|(_, face)| *face)
            };
            PositionedNode {
                instance_id: n.instance_id as i32,
                x: n.x,
                y: n.y,
                width: n.width,
                height: n.height,
                name: if n.is_split {
                    n.name
                } else {
                    block_name(state, &chain, n.instance_id, &n.uri)
                }
                .into(),
                is_split: n.is_split,
                split_type: n.split_type.into(),
                bypassed: n.bypassed,
                ab_select_a: n.ab_select_a,
                mix_ratio: n.mix_ratio,
                pan_a: n.pan[0],
                pan_b: n.pan[1],
                input_a: input_index(n.inputs[0]),
                input_b: input_index(n.inputs[1]),
                kind: scanner::shape(&n.uri).into(),
                tint: rgb(block_tint(state, &chain, n.instance_id, &n.uri)),
                t3k: !n.is_split
                    && chain
                        .files
                        .get(&n.instance_id)
                        .and_then(|f| state.model_pack(&n.uri, f))
                        .is_some_and(|p| p.tone3000),
                has_picture: face.is_some(),
                picture: face.map(|(p, _)| p).unwrap_or_default(),
                faceplate: plates::block_face(
                    &n.uri,
                    look.as_ref(),
                    state.plugin_category(&n.uri).as_ref(),
                    plate_size,
                ),
            }
        })
        .collect();
    let connectors: Vec<Connector> = connectors
        .into_iter()
        .map(|c| Connector {
            x1: c.x1,
            y1: c.y1,
            x2: c.x2,
            y2: c.y2,
            is_stereo: c.is_stereo,
            is_mono: c.is_mono,
            wide: c.wide,
        })
        .collect();

    app.set_positioned_nodes(model(nodes));
    app.set_connectors(model(connectors));
    app.set_chain_width(width);
    app.set_chain_top(min_y);
    app.set_chain_bottom(max_y);
    app.set_stereo_mode(chain.stereo_mode);
    refresh_editor(app, state, &chain);
    routing_ui::chain_changed(app, state);
    // Scenes and stomp switches follow the chain
    live_ui::refresh(app, state);
}

/// Input feeding a split branch, as the rack shows it: -1 for the signal
/// reaching the split
pub(crate) fn input_index(input: Option<usize>) -> i32 {
    input.map_or(-1, |i| i32::try_from(i).unwrap_or(i32::MAX))
}

/// Name of a block: blocks loading a file are named after its tone
/// ("Boss MT-2")
pub(crate) fn block_name(
    state: &AppState,
    chain: &EffectChainState,
    instance_id: usize,
    uri: &str,
) -> String {
    if let Some(name) = routing_ui::routing_block_name(uri, chain.params.get(&instance_id)) {
        return name;
    }
    match chain.files.get(&instance_id) {
        Some(file) => state
            .model_pack(uri, file)
            .map_or_else(|| ModelPack::preset_name(file), |p| p.short_title()),
        None => state.plugin_name(uri),
    }
}

/// Colour of a block: the user's, else its plate's, else the colour of its
/// family
pub(crate) fn block_tint(
    state: &AppState,
    chain: &EffectChainState,
    instance_id: usize,
    uri: &str,
) -> u32 {
    let chosen = chain.colors.get(&instance_id).map(String::as_str);
    views::rack_color(chosen, uri, state.lv2_host.scanner().find_by_uri(uri)).1
}

/// URI of the plugin `instance_id`, if it is one
pub(crate) fn block_uri(chain: &EffectChainState, instance_id: usize) -> Option<String> {
    match chain.find(instance_id)? {
        ChainNode::Plugin { uri, .. } => Some(uri.clone()),
        ChainNode::Split { .. } => None,
    }
}

/// The store picture of plugin `uri`, once downloaded, and whether it
/// shows the gear's face (so may stand for its block)
pub(crate) fn store_picture(uri: &str) -> Option<(slint::Image, bool)> {
    #[cfg(feature = "store")]
    return catalog_ui::picture_for(uri);
    #[cfg(not(feature = "store"))]
    {
        let _ = uri;
        None
    }
}

pub(crate) fn rgb(value: u32) -> slint::Color {
    slint::Color::from_rgb_u8((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

/// Drop slots of the current chain for the dragged block
pub(super) fn drop_slots(state: &AppState, dragged: usize) -> Vec<chain_layout::DropSlot> {
    let chain = state.chain();
    chain_layout::drop_slots(&chain_layout::layout_chain(&chain.nodes), &chain, dragged)
}

/// Show the chain with node `instance_id` selected in the rack (its quick
/// controls and editor filled)
pub(super) fn select_block(app: &App, state: &AppState, instance_id: usize) {
    app.set_selected_instance_id(instance_id as i32);
    refresh_chain(app, state);
    let nodes = app.get_positioned_nodes();
    if let Some(index) = (0..nodes.row_count()).find(|&i| {
        nodes
            .row_data(i)
            .is_some_and(|n| n.instance_id == instance_id as i32)
    }) {
        app.set_selected_plugin(index as i32);
    }
}

/// Fill the editor with the selected node of `chain` (a snapshot of the
/// state's chain), or clear the selection if the node is gone
pub(super) fn refresh_editor(app: &App, state: &AppState, chain: &EffectChainState) {
    let selected =
        id(app.get_selected_instance_id()).and_then(|i| views::selected_node_view(state, i));
    let Some(view) = selected else {
        app.set_selected_instance_id(-1);
        app.set_selected_parameters(model(Vec::new()));
        app.set_selected_eq(EqView::default());
        app.set_selected_dyn(DynView::default());
        app.set_selected_scope(ScopeView::default());
        app.set_selected_file_slots(model(Vec::new()));
        app.set_selected_settings(model(Vec::new()));
        app.set_selected_strip_settings(model(Vec::new()));
        app.set_selected_strip_models(model(Vec::new()));
        if app.get_current_view() == View::Editor {
            app.set_current_view(View::Rack);
        }
        return;
    };
    let parameters: Vec<ParameterInfo> = view
        .parameters
        .into_iter()
        .map(|p| ParameterInfo {
            strip_pos: p.strip_pos.map_or(-1, |pos| pos as i32),
            index: p.index as i32,
            name: p.name.into(),
            min: p.min,
            max: p.max,
            default: p.default,
            value: p.value,
            unit: p.unit.into(),
            kind: p.kind.as_str().into(),
            options: model(p.options.into_iter().map(SharedString::from).collect()),
            option_values: model(p.option_values),
            has_off: p.off_value.is_some(),
            off_value: p.off_value.unwrap_or(0.0),
            midi: midi_label(chain, view.instance_id, MidiTarget::Parameter(p.index)),
        })
        .collect();
    let color = chain
        .colors
        .get(&view.instance_id)
        .cloned()
        .unwrap_or_default();
    app.set_selected_auto_color(rgb(view.auto_color));
    app.set_selected_color_value(rgb(views::block_color(&color).unwrap_or(view.auto_color)));
    app.set_selected_color(color.into());
    app.set_selected_plugin_name(view.name.into());
    app.set_selected_plugin_category(view.category.into());
    plates::refresh_editor(
        app,
        &view.uri,
        view.faceplate.as_ref(),
        state.plugin_category(&view.uri).as_ref(),
    );
    app.set_selected_plugin_bypassed(view.bypassed);
    // Trails are offered on the blocks that hold a tail
    let trails = match chain.find(view.instance_id) {
        Some(ChainNode::Plugin { uri, .. }) if state.rings_out(uri) => {
            Some(chain.trails.get(&view.instance_id).copied().unwrap_or(true))
        }
        _ => None,
    };
    app.set_selected_trails_available(trails.is_some());
    app.set_selected_trails(trails.unwrap_or(false));
    // The expression pedal card, on the blocks with a pedal (a wah)
    let pedal = state.pedal_target(chain, view.instance_id);
    app.set_selected_pedal_available(pedal.is_some());
    app.set_selected_pedal_midi(
        pedal
            .map(|target| midi_label(chain, view.instance_id, target))
            .unwrap_or_default(),
    );
    app.set_selected_pedal_auto(chain.pedal(view.instance_id).auto_engage);
    app.set_selected_bypass_midi(midi_label(chain, view.instance_id, MidiTarget::Bypass));
    app.set_selected_strip_count(parameters.iter().filter(|p| p.strip_pos >= 0).count() as i32);
    app.set_selected_parameters(model(parameters));
    plugin_view::refresh(app, state);
    app.set_selected_uses_file(view.uses_file);
    let pack = match chain.find(view.instance_id) {
        Some(ChainNode::Plugin { uri, .. }) if !view.file.is_empty() => {
            state.model_pack(uri, &view.file)
        }
        _ => None,
    };
    let labels = pack
        .as_ref()
        .map(ModelPack::preset_labels)
        .unwrap_or_default();
    let presets: Vec<ModelChoice> = pack
        .iter()
        .flat_map(|p| &p.files)
        .zip(&labels)
        .map(|(f, label)| ModelChoice {
            title: label.as_str().into(),
            subtitle: SharedString::new(),
            image: Default::default(),
            t3k: false,
            file: f.as_str().into(),
            current: *f == view.file,
            ..Default::default()
        })
        .collect();
    let preset_name = presets.iter().find(|p| p.current).map_or_else(
        || ModelPack::preset_name(&view.file).into(),
        |p| p.title.clone(),
    );
    app.set_selected_file_title(
        pack.as_ref()
            .map(|p| p.title.clone())
            .unwrap_or_default()
            .into(),
    );
    app.set_selected_file_subtitle(
        pack.as_ref()
            .and_then(|p| p.creator.as_ref())
            .map(|c| format!("by @{c}"))
            .unwrap_or_default()
            .into(),
    );
    app.set_selected_file_t3k(pack.as_ref().is_some_and(|p| p.tone3000));
    app.set_selected_file_image(pack_picture(pack.as_ref()));
    // The strip's model field: another model, then the tone's presets
    let (strip_models, strip_model_current) = if !view.uses_file {
        (Vec::new(), -1)
    } else if presets.len() > 1 {
        let current = presets
            .iter()
            .position(|p| p.current)
            .map_or(-1, |i| i as i32 + 1);
        let models = std::iter::once(SharedString::from(format!(
            "Choose another {}…",
            view.file_label.to_lowercase()
        )))
        .chain(presets.iter().map(|p| p.title.clone()))
        .collect();
        (models, current)
    } else {
        (vec![SharedString::from("Choose…")], -1)
    };
    app.set_selected_strip_models(model(strip_models));
    app.set_selected_strip_model_current(strip_model_current);
    app.set_selected_preset_name(preset_name);
    app.set_selected_presets(model(presets));
    app.set_selected_file(view.file.into());
    app.set_selected_file_label(view.file_label.into());
    app.set_selected_file_types(view.file_types.into());
    app.set_selected_file_slots(model(file_slots(state, chain, view.instance_id)));
    block_settings_ui::refresh(app, state, view.instance_id);
}

/// "CC n" when a controller drives this target of the block
fn midi_label(chain: &EffectChainState, instance_id: usize, target: MidiTarget) -> SharedString {
    chain
        .midi_controller(instance_id, target)
        .map(|cc| format!("CC {cc}").into())
        .unwrap_or_default()
}

/// Show a bypass change in place (a footswitch may be pressed while a knob
/// of the editor is being dragged)
pub(crate) fn show_bypass(app: &App, instance_id: i32, bypassed: bool) {
    update_node(app, instance_id, |n| n.bypassed = bypassed);
    if app.get_selected_instance_id() == instance_id {
        app.set_selected_plugin_bypassed(bypassed);
    }
}

/// Show what a control (a learned MIDI controller, a stomp switch) changed,
/// in place: the knob moves without rebuilding the page. True when a block
/// was turned on or off.
pub(crate) fn show_controlled(
    app: &App,
    state: &AppState,
    changed: impl IntoIterator<Item = (usize, MidiTarget)>,
) -> bool {
    let chain = state.chain();
    let selected = app.get_selected_instance_id();
    let mut bypass = false;
    for (id, target) in changed {
        match target {
            MidiTarget::Bypass => {
                show_bypass(app, id as i32, chain.is_enabled(id) == Some(false));
                bypass = true;
            }
            MidiTarget::Parameter(index) if id as i32 == selected => {
                let Some(value) = chain.params.get(&id).and_then(|p| p.get(index)) else {
                    continue;
                };
                let rows = app.get_selected_parameters();
                for row in 0..rows.row_count() {
                    if let Some(mut p) = rows.row_data(row) {
                        if p.index == index as i32 {
                            p.value = *value;
                            rows.set_row_data(row, p);
                        }
                    }
                }
            }
            MidiTarget::Parameter(_) => {}
        }
    }
    bypass
}

/// Update one rack node in place (keeps sliders alive while dragging)
/// The rack node of `instance_id`
pub(super) fn node(app: &App, instance_id: i32) -> Option<PositionedNode> {
    app.get_positioned_nodes()
        .iter()
        .find(|n| n.instance_id == instance_id)
}

pub(super) fn update_node(app: &App, instance_id: i32, f: impl FnOnce(&mut PositionedNode)) {
    let nodes = app.get_positioned_nodes();
    for row in 0..nodes.row_count() {
        if let Some(mut node) = nodes.row_data(row) {
            if node.instance_id == instance_id {
                f(&mut node);
                nodes.set_row_data(row, node);
                return;
            }
        }
    }
}

/// Wire a callback that needs the app and the state:
/// `on!(app, state, on_x, |app, state, arg1, arg2| { ... })`
/// Changes the parameter layout of the plugin of `instance_id`, then shows it
pub(super) fn arrange(
    app: &App,
    state: &AppState,
    instance_id: i32,
    change: impl Fn(&views::SelectedNodeView, Layout) -> Layout,
) {
    let Some(view) = id(instance_id).and_then(|i| views::selected_node_view(state, i)) else {
        return;
    };
    let layout = change(&view, state.param_layout(&view.uri));
    if report(app, state.set_param_layout(&view.uri, layout)).is_some() {
        refresh_editor(app, state, &state.chain());
    }
}

/// Symbol of the parameter with port `index`
pub(super) fn param_symbol(view: &views::SelectedNodeView, index: i32) -> String {
    view.parameters
        .iter()
        .find(|p| p.index as i32 == index)
        .map(|p| p.symbol.clone())
        .unwrap_or_default()
}
