//! Fixed SDK playlist over the same tray as the guest and the legacy menu.
use super::{Mcd, NO_DISC};
use retroflux_sdk::{CoreError, DiscDrive, DiscImage};

impl DiscDrive for Mcd {
    fn ejected(&self) -> bool {
        self.tray_open()
    }

    fn selected(&self) -> Option<u32> {
        self.inserted_disc().map(|number| u32::from(number - 1))
    }

    fn count(&self) -> u32 {
        // Only the high nibble of the saved drive status stores the slot;
        // NO_DISC is reserved for an empty tray.
        self.shelf.len().min(usize::from(NO_DISC)) as u32
    }

    fn image(&self, index: u32) -> Option<DiscImage<'_>> {
        if index >= self.count() {
            return None;
        }
        let path = self.shelf.source(index as usize)?;
        Some(DiscImage {
            path: path.to_str(),
            label: path.file_stem().and_then(|s| s.to_str()),
        })
    }

    fn set_ejected(&mut self, open: bool) -> Result<(), CoreError> {
        if open {
            self.open_tray();
        } else {
            self.disturb();
            self.io.close_tray();
        }
        Ok(())
    }

    fn select(&mut self, index: Option<u32>) -> Result<(), CoreError> {
        let index = match index {
            Some(index) if index < self.count() => index as u8,
            Some(_) => return Err("invalid disc index".into()),
            None => NO_DISC,
        };
        let disc = self.open_disc(index)?;
        self.disturb();
        self.io.select_disc(index, disc);
        Ok(())
    }

    fn set_initial(&mut self, index: u32) -> Result<(), CoreError> {
        if self.selected() != Some(index)
            && let Err(error) = self.select(Some(index))
        {
            // A matching playlist path doesn't guarantee the files still open.
            // Only a later disc is optional. Failed selection leaves disc one
            // mounted unless an earlier pre-boot request changed it.
            let missing = error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound);
            if index == 0 || !missing {
                return Err(error);
            }
            if self.selected() != Some(0) {
                self.select(Some(0))?;
            }
        }
        self.io.close_tray();
        Ok(())
    }
}
