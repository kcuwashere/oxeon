//! The docks' sizes kept between starts: `docks.toml` in the editor's
//! configuration folder (`--config`, by default `$OXEON_HOME/editor`),
//! read at start and written when a drag of a splitter ends. It holds the
//! sizes the user wanted ([`DockSizes`]), not those fitted to the window,
//! in logical pixels:
//!
//! ```toml
//! left = 320
//! bottom = 240
//! ```
//!
//! A dock missing keeps its first size. A file that can't be read or
//! parsed, or a value that isn't a finite number, falls back to the first
//! sizes with one warning; a number is clamped to [`MIN_SAVED`]..=
//! [`MAX_SAVED`]. The file is written to a temporary file beside it, then
//! renamed over it, so a crash never leaves half of one.

use std::io::Read;
use std::path::{Path, PathBuf};

use bevy_ecs::prelude::*;
use oxeon_editor::Dock;

use crate::mouse::{DockSizes, MIN_DOCK, Mouse};

/// The file's name in the configuration folder.
pub const DOCKS_FILE: &str = "docks.toml";

/// The smallest size read back: a dock's minimum.
pub const MIN_SAVED: f32 = MIN_DOCK;

/// The largest size read back, in logical pixels.
pub const MAX_SAVED: f32 = 10_000.0;

/// The most of `docks.toml` read: a longer file is wrong.
pub const MAX_FILE: u64 = 64 * 1024;

const DOCKS: [(Dock, &str); 3] = [
    (Dock::Left, "left"),
    (Dock::Right, "right"),
    (Dock::Bottom, "bottom"),
];

/// The sizes in `text` (a `docks.toml`), and what was wrong with it, if
/// anything (one line).
pub fn parse(text: &str) -> (DockSizes, Option<String>) {
    let mut sizes = DockSizes::default();
    let table: toml::Table = match toml::from_str(text) {
        Ok(table) => table,
        Err(e) => {
            let message = e.message().trim().to_owned();
            return (sizes, Some(format!("it isn't TOML ({message})")));
        }
    };
    let mut wrong = Vec::new();
    for (dock, key) in DOCKS {
        let value = match table.get(key) {
            None => continue,
            Some(toml::Value::Integer(n)) => *n as f32,
            Some(toml::Value::Float(n)) => *n as f32,
            Some(_) => {
                wrong.push(format!("`{key}` isn't a number"));
                continue;
            }
        };
        if !value.is_finite() {
            wrong.push(format!("`{key}` isn't a finite number"));
            continue;
        }
        sizes.set(dock, value.clamp(MIN_SAVED, MAX_SAVED));
    }
    let wrong = (!wrong.is_empty())
        .then(|| format!("{}: those docks keep their first sizes", wrong.join(", ")));
    (sizes, wrong)
}

/// `docks.toml`'s text for `sizes`: the docks the user sized.
pub fn render(sizes: &DockSizes) -> String {
    let mut out = String::from(
        "# Written by the Oxeon editor: the docks' sizes, in logical pixels,\n# as you last dragged them.\n",
    );
    for (dock, key) in DOCKS {
        if let Some(size) = sizes.get(dock) {
            out += &format!("{key} = {size}\n");
        }
    }
    out
}

/// The sizes saved in the configuration folder `config`: the first sizes
/// where there's no file, and with a warning where it's wrong.
pub fn read(config: &Path) -> (DockSizes, Option<String>) {
    let path = config.join(DOCKS_FILE);
    let text = std::fs::File::open(&path).and_then(|file| {
        let mut text = String::new();
        file.take(MAX_FILE + 1).read_to_string(&mut text)?;
        Ok(text)
    });
    match text {
        Ok(text) if text.len() as u64 > MAX_FILE => (
            DockSizes::default(),
            Some(format!(
                "{}: it's longer than {MAX_FILE} bytes: the docks keep their first sizes",
                path.display()
            )),
        ),
        Ok(text) => {
            let (sizes, wrong) = parse(&text);
            (sizes, wrong.map(|w| format!("{}: {w}", path.display())))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (DockSizes::default(), None),
        Err(e) => (
            DockSizes::default(),
            Some(format!(
                "{}: could not read it ({e}): the docks keep their first sizes",
                path.display()
            )),
        ),
    }
}

/// Writes `sizes` into the configuration folder `config`, atomically.
pub fn write(config: &Path, sizes: &DockSizes) -> std::io::Result<()> {
    std::fs::create_dir_all(config)?;
    let path = config.join(DOCKS_FILE);
    let temporary = config.join(format!(".{DOCKS_FILE}.{}.tmp", std::process::id()));
    // A new file (`create_new`): never through a link left at its name.
    let _ = std::fs::remove_file(&temporary);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .and_then(|mut file| std::io::Write::write_all(&mut file, render(sizes).as_bytes()))
        .and_then(|()| std::fs::rename(&temporary, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// Where the sizes are saved, and what was saved last.
#[derive(Resource, Debug)]
pub(crate) struct Saved {
    config: Option<PathBuf>,
    sizes: DockSizes,
    /// A write failed: no more warnings.
    warned: bool,
}

/// Reads the saved sizes from `config` and saves them there when a drag
/// ends. Without a configuration folder nothing is read or saved.
pub(crate) fn build(app: &mut bevy_app::App, config: Option<&Path>) {
    let sizes = match config {
        Some(config) => {
            let (sizes, wrong) = read(config);
            if let Some(wrong) = wrong {
                bevy_log::warn!("{wrong}");
            }
            sizes
        }
        None => DockSizes::default(),
    };
    app.insert_resource(sizes).insert_resource(Saved {
        config: config.map(Path::to_path_buf),
        sizes,
        warned: false,
    });
}

/// Saves the sizes once no drag is going on and they changed: a drag
/// changes them, so they're written when it ends, not each frame.
pub(crate) fn save(mouse: Res<Mouse>, sizes: Res<DockSizes>, mut saved: ResMut<Saved>) {
    if mouse.dragging() || *sizes == saved.sizes {
        return;
    }
    saved.sizes = *sizes;
    let Some(config) = &saved.config else { return };
    if let Err(e) = write(config, &sizes)
        && !saved.warned
    {
        let path = config.join(DOCKS_FILE);
        bevy_log::warn!("the docks' sizes aren't saved: {}: {e}", path.display());
        saved.warned = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_back_as_written() {
        let sizes = DockSizes {
            left: Some(320.0),
            right: None,
            bottom: Some(240.5),
        };
        assert_eq!(parse(&render(&sizes)), (sizes, None));
        assert_eq!(
            parse(&render(&DockSizes::default())),
            (DockSizes::default(), None)
        );
    }

    #[test]
    fn numbers_are_clamped_to_what_a_dock_can_be() {
        let (sizes, wrong) = parse("left = 5\nright = -3.0\nbottom = 1e9\n");
        assert_eq!(wrong, None);
        assert_eq!(sizes.left, Some(MIN_SAVED));
        assert_eq!(sizes.right, Some(MIN_SAVED));
        assert_eq!(sizes.bottom, Some(MAX_SAVED));
    }

    #[test]
    fn a_wrong_value_falls_back_for_its_dock_alone() {
        let (sizes, wrong) = parse("left = \"wide\"\nright = nan\nbottom = 300\nother = 1\n");
        assert_eq!(sizes.left, None);
        assert_eq!(sizes.right, None);
        assert_eq!(sizes.bottom, Some(300.0));
        let wrong = wrong.unwrap();
        assert!(wrong.contains("`left` isn't a number"), "{wrong}");
        assert!(wrong.contains("`right` isn't a finite number"), "{wrong}");
        assert!(!wrong.contains('\n'), "one line: {wrong}");
    }

    #[test]
    fn nan_falls_back_for_its_dock_alone() {
        let (sizes, wrong) = parse("left = nan\nright = 250\n");
        assert_eq!(sizes.left, None);
        assert_eq!(sizes.right, Some(250.0));
        assert!(wrong.unwrap().contains("`left` isn't a finite number"));
    }

    #[test]
    fn a_file_too_long_or_a_folder_falls_back_and_isnt_written_over() {
        let dir = std::env::temp_dir().join(format!("oxeon-docks-long-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(DOCKS_FILE);
        let long = format!("left = 300\n{}", "#".repeat(MAX_FILE as usize));
        std::fs::write(&file, long).unwrap();
        let (sizes, wrong) = read(&dir);
        assert_eq!(sizes, DockSizes::default());
        assert!(wrong.unwrap().contains("longer than"));
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        let (sizes, wrong) = read(&dir);
        assert_eq!(sizes, DockSizes::default());
        assert!(wrong.unwrap().contains("could not read it"));
        assert!(write(&dir, &DockSizes::default()).is_err());
        assert!(file.is_dir());
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "no temporary file left"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_not_toml_falls_back_whole() {
        let (sizes, wrong) = parse("left = [");
        assert_eq!(sizes, DockSizes::default());
        assert!(wrong.unwrap().starts_with("it isn't TOML"));
    }

    #[test]
    fn no_file_is_the_first_sizes_without_a_warning() {
        let dir = std::env::temp_dir().join(format!("oxeon-docks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read(&dir), (DockSizes::default(), None));
        let sizes = DockSizes {
            right: Some(200.0),
            ..DockSizes::default()
        };
        write(&dir, &sizes).unwrap();
        assert_eq!(read(&dir), (sizes, None));
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(entries.len(), 1, "no temporary file left");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
