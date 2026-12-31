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
    One {
        file: File,
        path: Option<PathBuf>,
        source: PathBuf,
    },
    Listed(RelativeFile, Vec<(String, PathBuf)>),
}

impl Shelf {
    pub(super) fn one(file: &File, path: Option<&Path>, source: &Path) -> Result<Self, CoreError> {
        Ok(Self::One {
            file: file.try_clone()?,
            path: path.map(Path::to_path_buf),
            source: source.to_owned(),
        })
    }

    pub(super) fn listed(list: &File, source: &Path) -> Result<Self, CoreError> {
        let mut list = RelativeFile::from_file(list.try_clone()?)?;
        let names = Playlist::parse(&list.text(128 * 1024)?, MAX_DISCS)?.entries;
        // Absolute paths are metadata only. Open each validated name relative
        // to the descriptor, never via the host's original spelling.
        let entries = names
            .into_iter()
            .map(|name| {
                let path = source.with_file_name(&name);
                (name, path)
            })
            .collect();
        Ok(Self::Listed(list, entries))
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Bare => 0,
            Self::One { .. } => 1,
            Self::Listed(_, entries) => entries.len(),
        }
    }

    pub fn source(&self, index: usize) -> Option<&Path> {
        match self {
            Self::One { source, .. } if index == 0 => Some(source),
            Self::Listed(_, entries) => Some(&entries.get(index)?.1),
            _ => None,
        }
    }

    pub fn open(&self, index: usize) -> Result<Disc, CoreError> {
        match self {
            Self::Bare if index == 0 => Ok(Disc::none()),
            Self::One { file, path, .. } if index == 0 => {
                Disc::open(file.try_clone()?, path.as_deref())
            }
            Self::Listed(list, names) if index < names.len() => {
                let (name, _) = &names[index];
                let image = list.relative(name).map_err(|error| {
                    std::io::Error::new(error.kind(), format!("can't open {name}: {error}"))
                })?;
                Disc::open_relative(image)
            }
            _ => Err(format!("there is no disc {}", index + 1).into()),
        }
    }
}
