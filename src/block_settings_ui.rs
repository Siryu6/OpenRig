//! The Settings card of the block editor and the knob strip's Settings
//! field: the settings a block can load (the user's saved ones by name,
//! then the plugin's factory presets), and saving, renaming and deleting
//! the user's ones (`state.block_settings`, presets::block).

use std::sync::Arc;

use anyhow::Result;
use pedalboard::state::AppState;
use slint::{ComponentHandle, SharedString};

use crate::{id, model, refresh_chain, report, show_status, App, BlockSetting};

/// Show the settings block `instance_id` can load
pub(crate) fn refresh(app: &App, state: &AppState, instance_id: usize) {
    let settings = state.block_settings(instance_id);
    let saved = settings.iter().filter(|s| s.user).count();
    let factory = settings.len() - saved;
    app.set_selected_settings_summary(summary(saved, factory).into());
    app.set_selected_strip_settings(model(
        settings
            .iter()
            .map(|s| SharedString::from(s.name.as_str()))
            .collect(),
    ));
    app.set_selected_settings(model(
        settings
            .into_iter()
            .map(|s| BlockSetting {
                name: s.name.into(),
                detail: match s.files {
                    0 => SharedString::new(),
                    1 => "Loads a file".into(),
                    n => format!("Loads {n} files").into(),
                },
                user: s.user,
            })
            .collect(),
    ));
}

/// "2 saved · 12 from the plugin"
fn summary(saved: usize, factory: usize) -> String {
    match (saved, factory) {
        (0, 0) => "None saved yet".to_string(),
        (s, 0) => format!("{s} saved"),
        (0, f) => format!("{f} from the plugin"),
        (s, f) => format!("{s} saved · {f} from the plugin"),
    }
}

/// A change of the saved settings of block `instance_id`: shown at once
fn changed<T>(app: &App, state: &AppState, instance_id: usize, result: Result<T>) -> Option<T> {
    let done = report(app, result)?;
    refresh(app, state, instance_id);
    Some(done)
}

pub(crate) fn setup(app: &App, state: &Arc<AppState>) {
    on!(
        app,
        state,
        on_apply_block_setting,
        |app, state, instance_id, position| {
            let (Some(target), Ok(position)) = (id(instance_id), usize::try_from(position)) else {
                return;
            };
            if report(&app, state.apply_block_setting(target, position)).is_some() {
                refresh_chain(&app, state);
            }
        }
    );
    on!(
        app,
        state,
        on_save_block_setting,
        |app, state, instance_id, name| {
            let Some(target) = id(instance_id) else {
                return;
            };
            let saved = state.save_block_setting(target, &name);
            if let Some(name) = changed(&app, state, target, saved) {
                show_status(&app, format!("Saved: {name}").into());
            }
        }
    );
    on!(
        app,
        state,
        on_rename_block_setting,
        |app, state, instance_id, name, new_name| {
            if let Some(target) = id(instance_id) {
                let renamed = state.rename_block_setting(target, &name, &new_name);
                changed(&app, state, target, renamed);
            }
        }
    );
    on!(
        app,
        state,
        on_delete_block_setting,
        |app, state, instance_id, name| {
            if let Some(target) = id(instance_id) {
                let deleted = state.delete_block_setting(target, &name);
                changed(&app, state, target, deleted);
            }
        }
    );
}

#[cfg(test)]
mod tests {
    use super::summary;

    #[test]
    fn the_summary_counts_saved_and_factory_settings() {
        assert_eq!(summary(0, 0), "None saved yet");
        assert_eq!(summary(2, 0), "2 saved");
        assert_eq!(summary(0, 12), "12 from the plugin");
        assert_eq!(summary(2, 12), "2 saved · 12 from the plugin");
    }
}
