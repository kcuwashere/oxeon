//! The theme in the editor's world (docs/editor/API.md, "Theme"), headless:
//! `editor::Theme` as a resource plugins read, the core's nodes styled from
//! it, and both restyled when the theme changes. (The core's
//! `tests/theme.rs` checks the calls and the contrast.)

use std::path::{Path, PathBuf};

use bevy_app::App;
use bevy_color::Color;
use bevy_ecs::hierarchy::{ChildOf, Children};
use bevy_ecs::message::{Message, Messages};
use bevy_ecs::prelude::*;
use bevy_text::{FontSize, TextColor, TextFont};
use bevy_ui::BackgroundColor;
use oxeon::{ModLog, ModReport};
use oxeon_editor::{ApiError, DEFAULT_THEME, Editor, Tokens};
use oxeon_editor_app::{Core, Frame, Styled, Theme};
use serde_json::{Value, json};

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("theme-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes plugin `name` into `root/name`, with `lib` as its `src/lib.ox`,
/// and installs it.
fn plugin(editor: &mut Editor, root: &Path, name: &str, lib: &str) {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"mod\"\n\n[editor]\napi = 0\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.ox"),
        format!("use bevy::prelude::*;\n\n{lib}"),
    )
    .unwrap();
    editor
        .run_line(&format!(":install \"{}\"", dir.display()))
        .unwrap();
}

fn drain<M: Message + Clone>(app: &mut App) -> Vec<M> {
    app.world_mut()
        .resource_mut::<Messages<M>>()
        .drain()
        .collect()
}

/// Runs `frames` frames: what the plugins logged, and the reports.
fn run(app: &mut App, frames: usize) -> (Vec<String>, Vec<ModReport>) {
    let (mut logs, mut reports) = (Vec::new(), Vec::new());
    for _ in 0..frames {
        app.update();
        logs.extend(drain::<ModLog>(app).into_iter().map(|log| log.text));
        reports.extend(drain::<ModReport>(app));
    }
    (logs, reports)
}

fn start(editor: Editor) -> App {
    let mut app = oxeon_editor_app::app(editor);
    app.finish();
    app.cleanup();
    app
}

fn line(app: &mut App, line: &str) -> Result<Value, ApiError> {
    app.world_mut().resource_mut::<Core>().editor.run_line(line)
}

fn rgb(hex: &str) -> Color {
    let [r, g, b] = oxeon_editor::parse_color(hex).unwrap();
    Color::srgb_u8(r, g, b)
}

fn background(app: &App, e: Entity) -> Option<Color> {
    app.world().get::<BackgroundColor>(e).map(|b| b.0)
}

/// The core's nodes are styled from `tokens`: the root a surface, the
/// command line and each title row raised, their text in `text`.
fn assert_frame(app: &App, tokens: &Tokens) {
    let frame = app.world().resource::<Frame>();
    assert_eq!(background(app, frame.root), Some(rgb(&tokens.surface)));
    let raised = [frame.command_line]
        .into_iter()
        .chain(frame.panels.values().map(|outer| {
            assert_eq!(background(app, *outer), Some(rgb(&tokens.surface)));
            app.world().get::<Children>(*outer).unwrap()[0]
        }))
        .collect::<Vec<_>>();
    for e in raised {
        assert_eq!(app.world().get::<Styled>(e), Some(&Styled::Raised));
        assert_eq!(background(app, e), Some(rgb(&tokens.surface_raised)));
        assert_eq!(
            app.world().get::<TextColor>(e).map(|c| c.0),
            Some(rgb(&tokens.text))
        );
        assert_eq!(
            app.world().get::<TextFont>(e).map(|f| f.font_size),
            Some(FontSize::Px(tokens.font_size))
        );
    }
}

/// A plugin with a panel whose nodes it styles from `Res<editor::Theme>`
/// each frame, logging what it read.
const PAINTER: &str = r#"
fn setup(mut commands: Commands) {
    let panel = editor::ui::panel("main", "Painter", "left").unwrap();
    commands.entity(panel.entity).with_children(|c| {
        c.spawn((Text::new("hello"), BackgroundColor(Color::BLACK)));
    });
}

fn paint(theme: Res<editor::Theme>, mut q: Query<&mut BackgroundColor>) {
    let mut n = 0;
    for mut b in &mut q {
        b.0 = theme.surface;
        n += 1;
    }
    info!("{} {} {} {} {}", theme.name, theme.space[2], theme.font_size, theme.line_height, n);
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_systems(Update, paint);
}
"#;

/// The tokens of a light theme, as `theme.define` takes them.
fn light() -> Value {
    json!({
        "surface": "#fafafa", "surface_raised": "#eeeeee", "text": "#1a1a1a",
        "text_muted": "#595959", "accent": "#0b5cad", "selection": "#cce0ff",
        "warning": "#7a4d00", "error": "#b00020", "border": "#c0c0c0",
        "space": [3.0, 6.0, 12.0, 24.0], "font_size_small": 13.0, "font_size": 15.0,
        "font_size_large": 20.0, "line_height": 1.5
    })
}

/// The painter's own node (its panel's child).
fn painted(app: &mut App) -> Entity {
    let panels = line(app, ":panels").unwrap();
    let panel = Entity::from_bits(panels[0]["entity"].as_u64().unwrap());
    app.world().get::<Children>(panel).unwrap()[0]
}

/// With nothing installed the theme is `core.default`; a plugin reads it
/// as `Res<editor::Theme>`, and the core's nodes are styled from it. The
/// user's `:theme` changes both.
#[test]
fn plugins_and_the_core_style_from_the_theme() {
    let root = folder("painter");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(&mut editor, &root, "painter", PAINTER);
    let mut app = start(editor);
    let (logs, reports) = run(&mut app, 3);

    let dark = Tokens::default_dark();
    let theme = app.world().resource::<Theme>().clone();
    assert_eq!(theme.name, DEFAULT_THEME);
    assert_eq!(theme.surface, rgb(&dark.surface));
    assert_eq!(theme.space, dark.space.to_vec());
    // Its own two nodes only (its panel's and the child): the core's are
    // out of its queries' reach.
    assert!(
        logs.iter().any(|l| l == "core.default 8 14 1.4 2"),
        "{logs:?} {reports:?}"
    );
    let node = painted(&mut app);
    assert_eq!(background(&app, node), Some(rgb(&dark.surface)));
    assert_eq!(app.world().resource::<Frame>().panels.len(), 1);
    assert_frame(&app, &dark);

    app.world_mut()
        .resource_mut::<Core>()
        .editor
        .call_json(json!({ "call": "theme.define", "name": "mine.light", "tokens": light() }))
        .unwrap();
    // Defined, not chosen: nothing changes.
    run(&mut app, 1);
    assert_eq!(app.world().resource::<Theme>().name, DEFAULT_THEME);

    let chosen = line(&mut app, ":theme mine.light").unwrap();
    assert_eq!(chosen["name"], "mine.light");
    let (logs, _) = run(&mut app, 2);
    let light: Tokens = serde_json::from_value(light()).unwrap();
    assert!(
        logs.iter().any(|l| l == "mine.light 12 15 1.5 2"),
        "{logs:?}"
    );
    assert_eq!(background(&app, node), Some(rgb(&light.surface)));
    assert_frame(&app, &light);
    assert_eq!(
        line(&mut app, ":theme mine.dusk").unwrap_err().code,
        "no_theme"
    );
}

/// A theme plugin defines its theme and chooses it through the `editor`
/// library; one under the contrast rule is refused, naming the pair.
#[test]
fn a_theme_plugin_defines_and_sets_its_theme() {
    let root = folder("night");
    let mut editor = Editor::with_config(root.join("config"));
    let lib = format!(
        r###"
fn setup() {{
    let tokens = editor::json::parse(r##"{}"##).unwrap();
    match editor::theme::define("day", tokens) {{
        Ok(()) => info!("defined"),
        Err(e) => info!("{{}}", e.code),
    }}
    let dim = editor::json::parse(r##"{}"##).unwrap();
    match editor::theme::define("dim", dim) {{
        Ok(()) => info!("defined dim"),
        Err(e) => info!("{{}}: {{}}", e.code, e.message),
    }}
    editor::theme::set("night.day").unwrap();
    info!("{{:?}}", editor::theme::list().unwrap());
}}

pub fn plugin(app: &mut App) {{
    app.add_systems(Startup, setup);
}}
"###,
        light(),
        {
            let mut dim = light();
            dim["text_muted"] = json!("#a0a0a0");
            dim
        }
    );
    plugin(&mut editor, &root, "night", &lib);
    let mut app = start(editor);
    let (logs, reports) = run(&mut app, 3);
    assert_eq!(
        logs.first().map(String::as_str),
        Some("defined"),
        "{logs:?} {reports:?}"
    );
    assert!(
        logs[1]
            .starts_with("low_contrast: `text_muted` against `surface` has a contrast of 2.50:1"),
        "{logs:?}"
    );
    assert_eq!(logs[2], r#"["core.default", "night.day"]"#);
    let light: Tokens = serde_json::from_value(light()).unwrap();
    assert_eq!(app.world().resource::<Theme>().name, "night.day");
    assert_frame(&app, &light);
}

/// The core's nodes are marked with how they're styled, and only they are.
#[test]
fn only_the_cores_nodes_are_styled_by_the_core() {
    let mut app = start(Editor::new());
    run(&mut app, 1);
    let frame = app.world().resource::<Frame>();
    let (root, command_line, cursor, after) = (
        frame.root,
        frame.command_line,
        frame.cursor,
        frame.after_cursor,
    );
    let splitters = [
        frame.left_splitter,
        frame.right_splitter,
        frame.bottom_splitter,
    ];
    let mut styled: Vec<(Entity, Styled)> = app
        .world_mut()
        .query::<(Entity, &Styled)>()
        .iter(app.world())
        .map(|(e, s)| (e, *s))
        .collect();
    styled.sort_by_key(|(e, _)| *e);
    let mut want = vec![
        (root, Styled::Surface),
        (command_line, Styled::Raised),
        (cursor, Styled::Cursor),
        (after, Styled::AfterCursor),
    ];
    want.extend(splitters.map(|s| (s, Styled::Splitter)));
    want.sort_by_key(|(e, _)| *e);
    assert_eq!(styled, want);
    assert!(app.world().get::<ChildOf>(root).is_none());
}

/// A plugin without grants hears `core.theme_changed` with
/// `Res<editor::Theme>` already the new theme: when the user chooses one,
/// and when the current one is redefined; not when a theme is chosen
/// again or another is defined. Its observer can't change the theme
/// (`in_event`), so observers can't answer each other forever.
#[test]
fn a_plugin_hears_the_theme_change() {
    let root = folder("restyle");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(
        &mut editor,
        &root,
        "restyle",
        r#"
fn on_theme(_e: On<editor::ThemeChanged>, theme: Res<editor::Theme>) {
    info!("changed to {} {}", theme.name, theme.font_size);
    match editor::theme::set("core.default") {
        Ok(_) => info!("set"),
        Err(e) => info!("{}", e.code),
    }
}

pub fn plugin(app: &mut App) {
    app.add_observer(on_theme);
}
"#,
    );
    let mut app = start(editor);
    let (logs, reports) = run(&mut app, 2);
    assert!(logs.is_empty(), "{logs:?} {reports:?}");
    let define = |app: &mut App, font_size: f64| {
        let mut tokens = light();
        tokens["font_size"] = json!(font_size);
        app.world_mut()
            .resource_mut::<Core>()
            .editor
            .call_json(json!({ "call": "theme.define", "name": "mine.light", "tokens": tokens }))
            .unwrap();
    };
    define(&mut app, 15.0);
    let (logs, _) = run(&mut app, 2);
    assert!(logs.is_empty(), "{logs:?}");

    line(&mut app, ":theme mine.light").unwrap();
    let (logs, reports) = run(&mut app, 2);
    assert_eq!(
        logs,
        ["changed to mine.light 15", "in_event"],
        "{reports:?}"
    );
    assert_eq!(app.world().resource::<Theme>().name, "mine.light");

    line(&mut app, ":theme mine.light").unwrap();
    let (logs, _) = run(&mut app, 2);
    assert!(logs.is_empty(), "{logs:?}");

    define(&mut app, 16.0);
    let (logs, _) = run(&mut app, 2);
    assert_eq!(logs, ["changed to mine.light 16", "in_event"]);
}

/// The bindings `oxeon check` and the language server check an editor
/// plugin with (`library/editor/bindings.gen.ox`: `Theme`, the events,
/// Bevy UI's built-ins) are what the app builds plugins with: its prelude
/// is Bevy's and then exactly these. `OXEON_BLESS=1` (or
/// `scripts/gen-library.sh`) rewrites the file.
#[test]
fn generated_bindings_are_current() {
    let root = folder("bindings");
    let app = start(Editor::with_config(root.join("config")));
    let bindings = app.world().resource::<oxeon::OxeonBindings>();
    let generated = format!(
        "// The editor app's bindings, what it gives plugins after Bevy's prelude:\n\
         // for `oxeon check` and the language server. Generated by\n\
         // editor/app/tests/theme.rs from the app; rewrite it with scripts/gen-library.sh.\n\n{}",
        bindings.declarations
    );
    assert_eq!(
        bindings.prelude,
        format!(
            "{}{}",
            oxeon_compiler::bevy_prelude(),
            bindings.declarations
        )
    );
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/oxeon-types/library/editor/bindings.gen.ox"
    );
    if std::env::var_os("OXEON_BLESS").is_some() {
        std::fs::write(path, &generated).unwrap();
        return;
    }
    let current = std::fs::read_to_string(path).unwrap();
    assert!(
        current == generated,
        "library/editor/bindings.gen.ox is out of date: run scripts/gen-library.sh"
    );
}
