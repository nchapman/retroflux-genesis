//! The discs that a player has for one game. See the parent module for its
//! license.
use super::{Disc, MAX_DISCS};
use retroflux_disc::{Playlist, RelativeFile};
use retroflux_sdk::CoreError;
use std::{
    fs::File,
    path::{Path, PathBuf},
};

/// Where to open each disc again. Only the inserted one stays open, since
/// others may never be needed, or even be there.
#[derive(Default)]
pub(crate) enum Shelf {
    /// For a drive that starts empty.
    #[default]
    Bare,
    One(File, Option<PathBuf>),
    Listed(RelativeFile, Vec<String>),
}

impl Shelf {
    pub(super) fn one(file: &File, path: Option<&Path>) -> Result<Self, CoreError> {
        Ok(Self::One(file.try_clone()?, path.map(Path::to_path_buf)))
    }

    pub(super) fn listed(list: &File) -> Result<Self, CoreError> {
        let mut list = RelativeFile::from_file(list.try_clone()?)?;
        let names = Playlist::parse(&list.text(128 * 1024)?, MAX_DISCS)?.entries;
        Ok(Self::Listed(list, names))
    }

    pub fn open(&self, index: usize) -> Result<Disc, CoreError> {
        match self {
            Self::Bare if index == 0 => Ok(Disc::none()),
            Self::One(file, path) if index == 0 => Disc::open(file.try_clone()?, path.as_deref()),
            Self::Listed(list, names) if index < names.len() => {
                let name = &names[index];
                let image = list
                    .relative(name)
                    .map_err(|error| format!("can't open {name}: {error}"))?;
                Disc::open_relative(image)
            }
            _ => Err(format!("there is no disc {}", index + 1).into()),
        }
    }
}
