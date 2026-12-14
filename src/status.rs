//! The status line: short messages, pinned ones and chain errors

use super::*;

/// How long a status message stays visible
pub(super) const STATUS_SECONDS: f32 = 4.0;

pub(super) const STATUS_ACTION_SECONDS: f32 = 8.0;

/// How long the chain errors are added to a pinned toast
const PIN_TIME: Duration = Duration::from_secs(15);

pub(super) struct Pinned {
    message: String,
    since: std::time::Instant,
    /// Chain errors since
    errors: Vec<String>,
}

/// Show a toast that the errors of the chain being built (a block without
/// its model) add to instead of replacing, for `PIN_TIME`
pub(crate) fn show_status_pinned(app: &App, message: SharedString) {
    PINNED.with(|p| {
        *p.borrow_mut() = Some(Pinned {
            message: message.to_string(),
            since: std::time::Instant::now(),
            errors: Vec::new(),
        })
    });
    show_status(app, message);
}

/// An error of the chain builder: with the pinned toast if it is recent
pub(super) fn show_chain_error(app: &App, error: String) {
    let merged = PINNED.with(|p| {
        let mut pinned = p.borrow_mut();
        match pinned.as_mut() {
            Some(pin) if pin.since.elapsed() < PIN_TIME => {
                pin.errors.push(error.clone());
                Some(with_chain_errors(&pin.message, &pin.errors))
            }
            _ => {
                *pinned = None;
                None
            }
        }
    });
    show_status(app, merged.unwrap_or(error).into());
}

/// `message`, then the chain errors that came after it
fn with_chain_errors(message: &str, errors: &[String]) -> String {
    match errors {
        [] => message.to_string(),
        [one] => format!("{message}. Not loaded: {one}"),
        [first, ..] => format!("{message}. {} blocks not loaded: {first}", errors.len()),
    }
}

/// What the action button of a toast does
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusAction {
    /// Put back the block just removed
    UndoRemove,
    /// Back to the preset a switch left with unsaved edits
    UndoSwitch,
}

impl StatusAction {
    fn label(self) -> &'static str {
        match self {
            Self::UndoRemove | Self::UndoSwitch => "Undo",
        }
    }
}

/// Show a toast for `STATUS_SECONDS`
pub(crate) fn show_status(app: &App, message: SharedString) {
    show(app, message, None);
}

/// Show a toast with an action button (`STATUS_ACTION_SECONDS`, to leave
/// time to reach it)
pub(crate) fn show_status_action(app: &App, message: SharedString, action: StatusAction) {
    show(app, message, Some(action));
}

fn show(app: &App, message: SharedString, action: Option<StatusAction>) {
    STATUS_SHOWN.with(|n| n.set(n.get().wrapping_add(1)));
    STATUS_ACTION.with(|a| a.set(action));
    app.set_status_action(action.map_or("", StatusAction::label).into());
    app.set_status_message(message);
}

/// The action of the toast shown, taken: its button was pressed
pub(super) fn take_status_action() -> Option<StatusAction> {
    STATUS_ACTION.with(|a| a.take())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_errors_follow_the_pinned_toast() {
        let added = "Preset \"Lead\" added, 1 item missing";
        assert_eq!(with_chain_errors(added, &[]), added);
        assert_eq!(
            with_chain_errors(added, &["Amp: no model".into()]),
            format!("{added}. Not loaded: Amp: no model")
        );
        assert_eq!(
            with_chain_errors(added, &["Amp: no model".into(), "Cab: no IR".into()]),
            format!("{added}. 2 blocks not loaded: Amp: no model")
        );
    }
}
