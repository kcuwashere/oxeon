//! The playground game on the desktop, for working on it: loads the `.ox`
//! files in a folder (`playground/templates` by default) as mods.

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    use bevy::prelude::*;
    use oxeon::LoadModSource;

    let dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "playground/templates".to_owned());
    let mut mods: Vec<(String, String)> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("can't read {dir}: {e}"))
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "ox"))
        .filter_map(|p| {
            Some((
                p.file_name()?.to_str()?.to_owned(),
                std::fs::read_to_string(&p).ok()?,
            ))
        })
        .collect();
    mods.sort();
    let mut app = oxeon_playground::app(None);
    app.add_systems(Startup, move |mut loads: MessageWriter<LoadModSource>| {
        for (name, source) in &mods {
            loads.write(LoadModSource {
                name: name.clone(),
                source: source.clone(),
            });
        }
    });
    app.run();
}

#[cfg(target_arch = "wasm32")]
fn main() {}
