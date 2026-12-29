//! The rack's editing callbacks: blocks added, moved, coloured and
//! removed, splits, bypass, and the block editor's parameters

use super::*;

pub(crate) fn setup(app: &App, state: &Arc<AppState>) {
    blocks(app, state);
    live(app, state);
    parameters(app, state);
}

/// Split type from its UI name
fn split_type(kind: &str) -> Result<SplitType> {
    match kind {
        "ab" => Ok(SplitType::Ab),
        "mix" => Ok(SplitType::Mix),
        "lr" => Ok(SplitType::Lr),
        other => Err(anyhow::anyhow!("Unknown split type: {}", other)),
    }
}

/// Blocks added, moved, coloured and removed: the chain is built again
fn blocks(app: &App, state: &Arc<AppState>) {
    app.set_block_colors(model(
        views::BLOCK_COLORS
            .iter()
            .map(|(name, label, value)| ColorChoice {
                name: (*name).into(),
                label: (*label).into(),
                color: rgb(*value),
            })
            .collect(),
    ));
    on!(app, state, on_drag_started, |app, state, instance_id| {
        let slots = id(instance_id).map_or_else(Vec::new, |i| drop_slots(state, i));
        app.set_drop_slots(model(
            slots
                .into_iter()
                .map(|s| DropSlotView { x: s.x, y: s.y })
                .collect(),
        ));
    });
    on!(
        app,
        state,
        on_node_dropped,
        |app, state, instance_id, x, y| {
            let Some(instance_id) = id(instance_id) else {
                return;
            };
            let slots = drop_slots(state, instance_id);
            let Some(slot) = chain_layout::slot_at(&slots, x, y) else {
                return;
            };
            if report(&app, state.move_node_to(instance_id, slot.place)).is_some() {
                // Keep the moved block selected
                select_block(&app, state, instance_id);
            }
        }
    );
    on!(app, state, on_set_trails, |app, state, instance_id, on| {
        if let Some(instance_id) = id(instance_id) {
            report(&app, state.set_trails(instance_id, on));
            refresh_chain(&app, state);
        }
    });
    on!(
        app,
        state,
        on_set_auto_engage,
        |app, state, instance_id, on| {
            if let Some(instance_id) = id(instance_id) {
                report(&app, state.set_auto_engage(instance_id, on));
                refresh_chain(&app, state);
            }
        }
    );
    on!(app, state, on_set_color, |app, state, instance_id, name| {
        if let Some(instance_id) = id(instance_id) {
            let name = Some(name.to_string()).filter(|n| views::block_color(n).is_some());
            state.set_color(instance_id, name);
            refresh_chain(&app, state);
        }
    });
    // New blocks go right after the selected one (-1: at the end) and
    // become the selected block
    on!(
        app,
        state,
        on_add_plugin_to_chain,
        |app, state, after, uri| {
            if let Some(added) = report(&app, state.insert_plugin(id(after), &uri)) {
                select_block(&app, state, added);
                warn_if_loaded(&app);
            }
        }
    );
    on!(app, state, on_add_split, |app, state, kind, after| {
        let result = split_type(&kind).and_then(|kind| state.insert_split(id(after), kind));
        if let Some(added) = report(&app, result) {
            select_block(&app, state, added);
        }
    });
    on!(app, state, on_set_split_type, |app, state, split, kind| {
        let result = id(split)
            .ok_or_else(|| anyhow::anyhow!("No split selected"))
            .and_then(|split| state.set_split_type(split, split_type(&kind)?));
        if report(&app, result).is_some() {
            refresh_chain(&app, state);
        }
    });
    on!(
        app,
        state,
        on_add_plugin_to_split,
        |app, state, split, top, uri| {
            let result = id(split)
                .ok_or_else(|| anyhow::anyhow!("No split selected"))
                .and_then(|split| state.add_plugin_to_split(split, top, &uri));
            if let Some(added) = report(&app, result) {
                select_block(&app, state, added);
                warn_if_loaded(&app);
            }
        }
    );
    on!(
        app,
        state,
        on_remove_node_by_id,
        |app, state, instance_id| {
            if let Some(instance_id) = id(instance_id) {
                if report(&app, state.remove_node(instance_id)).is_some() {
                    refresh_chain(&app, state);
                    show_status_action(&app, "Block removed".into(), StatusAction::UndoRemove);
                }
            }
        }
    );

    // The toast's action: undo the last removal, or the last preset switch
    on!(app, state, on_status_action_clicked, |app, state| {
        app.set_status_message(SharedString::new());
        let undone = match crate::status::take_status_action() {
            Some(StatusAction::UndoRemove) => report(&app, state.undo_remove()),
            Some(StatusAction::UndoSwitch) => {
                let undone = report(&app, state.undo_switch());
                if undone == Some(true) {
                    app.set_selected_instance_id(-1);
                    refresh_presets(&app, state);
                    refresh_setlists(&app, state);
                }
                undone
            }
            None => Some(false),
        };
        match undone {
            Some(true) => refresh_chain(&app, state),
            Some(false) => show_status(&app, "Nothing to undo".into()),
            None => {}
        }
    });
    on!(app, state, on_t3k_add_model, |app, state, uri, file| {
        let added = state.add_plugin(&uri).and_then(|id| {
            state.set_plugin_file(id, Some(file.to_string()))?;
            Ok(id)
        });
        if let Some(id) = report(&app, added) {
            select_block(&app, state, id);
            warn_if_loaded(&app);
        }
    });
}

/// Bypass, splits and their mix: live, no chain built again
fn live(app: &App, state: &Arc<AppState>) {
    on!(
        app,
        state,
        on_toggle_node_bypass,
        |app, state, instance_id| {
            let Some(target) = id(instance_id) else {
                return;
            };
            if let Some(bypassed) = report(&app, state.toggle_bypass(target)) {
                show_bypass(&app, instance_id, bypassed);
            }
        }
    );
    on!(app, state, on_toggle_split_ab, |app, state, split| {
        let Some(target) = id(split) else { return };
        if let Some(select_a) = report(&app, state.toggle_split_ab(target)) {
            update_node(&app, split, |n| n.ab_select_a = select_a);
        }
    });
    on!(
        app,
        state,
        on_set_split_mix_ratio,
        |app, state, split, ratio| {
            let Some(target) = id(split) else { return };
            if let Some(ratio) = report(&app, state.set_split_mix(target, ratio)) {
                update_node(&app, split, |n| n.mix_ratio = ratio);
            }
        }
    );
    on!(app, state, on_set_split_pan, |app, state, split, a, b| {
        let Some(target) = id(split) else { return };
        // Panned hard to opposite sides, a final Mix is drawn as an L/R split
        let hard = |pan: [f32; 2]| pan[0].abs() == 1.0 && pan[1] == -pan[0];
        let was_hard = node(&app, split).is_some_and(|n| hard([n.pan_a, n.pan_b]));
        if let Some((pan, rebuilt)) = report(&app, state.set_split_pan(target, [a, b])) {
            if rebuilt || hard(pan) != was_hard {
                // The split now outputs mono or stereo: redraw the lines
                refresh_chain(&app, state);
            } else {
                update_node(&app, split, |n| [n.pan_a, n.pan_b] = pan);
            }
        }
    });
    // A branch of a split fed by an input of the interface (-1: the signal
    // reaching the split)
    on!(
        app,
        state,
        on_set_split_input,
        |app, state, split, branch, input| {
            let (Some(target), Ok(branch)) = (id(split), usize::try_from(branch)) else {
                return;
            };
            let input = usize::try_from(input).ok();
            if report(&app, state.set_split_input(target, branch, input)).is_some() {
                let shown = rack_ui::input_index(input);
                update_node(&app, split, |n| match branch {
                    0 => n.input_a = shown,
                    _ => n.input_b = shown,
                });
            }
        }
    );
}

/// The block editor: the block selected, its parameters and their layout
fn parameters(app: &App, state: &Arc<AppState>) {
    on!(app, state, on_select_node, |app, state, instance_id| {
        app.set_selected_instance_id(instance_id);
        refresh_editor(&app, state, &state.chain());
    });
    on!(
        app,
        state,
        on_set_parameter,
        |app, state, instance_id, index, value| {
            let (Some(target), Ok(index)) = (id(instance_id), usize::try_from(index)) else {
                return;
            };
            let Some(applied) = report(&app, state.set_parameter(target, index, value)) else {
                return;
            };
            #[cfg(feature = "remote")]
            remote_ui::touched(instance_id, index as i32);
            // Keep the editor model in sync (the value may have been clamped).
            // The row is updated in place so the control being dragged stays.
            if app.get_selected_instance_id() == instance_id {
                let params = app.get_selected_parameters();
                // Rows are in the arranged order
                let row = params.iter().position(|p| p.index as usize == index);
                if let Some((row, mut param)) = row.and_then(|r| Some((r, params.row_data(r)?))) {
                    if param.value != applied {
                        param.value = applied;
                        params.set_row_data(row, param);
                    }
                }
                plugin_view::refresh(&app, state);
            }
        }
    );
    // Arrange (pedalboard::state::param_layout): every instance of the plugin
    on!(
        app,
        state,
        on_arrange_parameter,
        |app, state, instance_id, index, places| {
            arrange(&app, state, instance_id, |view, layout| {
                let shown: Vec<&str> = view.parameters.iter().map(|p| p.symbol.as_str()).collect();
                layout.moved(&shown, &param_symbol(view, index), places)
            });
        }
    );
    on!(
        app,
        state,
        on_toggle_parameter_strip,
        |app, state, instance_id, index| {
            arrange(&app, state, instance_id, |view, layout| {
                layout.toggled(&param_symbol(view, index))
            });
        }
    );
    on!(
        app,
        state,
        on_reset_parameter_layout,
        |app, state, instance_id| {
            arrange(&app, state, instance_id, |_, _| Layout::default());
        }
    );
    on!(app, state, on_set_stereo_mode, |app, state, stereo| {
        state.set_stereo_mode(stereo);
        // Lines are drawn single or double after the signal
        refresh_chain(&app, state);
    });
}
