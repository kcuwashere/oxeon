use std::time::{Duration, Instant};

use bevy_app::{App, TaskPoolPlugin};
use bevy_asset::{AssetPlugin, AssetServer, Assets, LoadState};
use oxeon::prelude::*;

#[test]
fn loads_and_compiles_example_mod() {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        AssetPlugin {
            file_path: "../../examples".into(),
            ..Default::default()
        },
        OxeonPlugin::default(),
    ));
    let handle = app
        .world()
        .resource::<AssetServer>()
        .load::<OxeonSource>("mods/regen.ox");

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.update();
        match app.world().resource::<AssetServer>().load_state(&handle) {
            LoadState::Loaded => break,
            LoadState::Failed(err) => panic!("mod failed to load: {err}"),
            _ if Instant::now() > deadline => panic!("timed out loading mod"),
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    }

    let sources = app.world().resource::<Assets<OxeonSource>>();
    let source = sources.get(&handle).expect("asset is loaded");
    assert!(source.source.contains("fn regen"));
    wasm_header(&source.wasm);
}

fn wasm_header(bytes: &[u8]) {
    assert_eq!(&bytes[..4], b"\0asm", "compiled output is a wasm module");
}
