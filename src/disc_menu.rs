//! Legacy commands for frontends without disc control. They operate the
//! same drive, but the option value does not track the current tray state.
use crate::mcd::Mcd;
use retroflux_sdk::CoreError;

pub(crate) const CHOICES: &[&str] = &[
    "status", "open", "empty", "1", "2", "3", "4", "5", "6", "7", "8",
];

/// Execute one changed choice and return the notice for the next frame.
pub(crate) fn select(unit: Option<&mut Mcd>, value: &str) -> String {
    let Some(unit) = unit else {
        return "This console has no disc drive.".into();
    };
    match command(unit, value) {
        Ok(()) => status(unit),
        Err(error) => format!("Disc not changed: {error}."),
    }
}

fn command(unit: &mut Mcd, value: &str) -> Result<(), CoreError> {
    match value {
        "status" => Ok(()),
        "open" => {
            unit.open_tray();
            Ok(())
        }
        "empty" => unit.insert(None),
        number => unit.insert(Some(number.parse()?)),
    }
}

fn status(unit: &Mcd) -> String {
    match unit.inserted_disc() {
        _ if unit.tray_open() => "Disc tray open.".into(),
        Some(number) => format!("Disc {number} inserted."),
        None => "Disc tray empty.".into(),
    }
}
