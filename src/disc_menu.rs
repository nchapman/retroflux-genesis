//! Changing discs during play. The SDK has no disk control interface, so this
//! is a core option. It gives commands to the drive and doesn't show its state.
use crate::mcd::Mcd;
use retroflux_sdk::CoreError;

pub(crate) const CHOICES: &[&str] = &[
    "status", "open", "empty", "1", "2", "3", "4", "5", "6", "7", "8",
];

pub(crate) struct Menu {
    /// Frontends can send all options again when another one changes.
    last: String,
    /// What to tell the player in the next frame.
    pub notice: Option<String>,
}

impl Menu {
    /// Consoles start with the first disc, whatever the option was left at.
    pub fn new(value: &str) -> Self {
        Self {
            last: value.into(),
            notice: None,
        }
    }

    pub fn select(&mut self, unit: Option<&mut Mcd>, value: &str) {
        if self.last == value {
            return;
        }
        self.last = value.into();
        let Some(unit) = unit else {
            self.notice = Some("This console has no disc drive.".into());
            return;
        };
        self.notice = Some(match command(unit, value) {
            Ok(()) => status(unit),
            Err(error) => format!("Disc not changed: {error}."),
        });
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
