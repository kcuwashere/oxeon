//! The editor's text field (docs/editor/API.md, "UI", "Text fields"),
//! headless: a plugin puts `editor::TextField` on a node of its panel; a
//! press on it focuses it, the keys (Bevy's `KeyboardInput`, written by
//! hand) edit it in the core, Enter writes its `value` and triggers
//! `editor::TextSubmitted`, Escape drops the edit. The plugin sees neither
//! the keys nor the text being typed.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyCode, KeyboardInput};
use bevy::input::mouse::{MouseButton, MouseButtonInput};
use bevy::math::Vec2;
use bevy::window::CursorMoved;
use bevy_app::App;
use bevy_ecs::message::{Message, Messages};
use bevy_ecs::prelude::*;
use bevy_text::TextSpan;
use bevy_ui::widget::Text;
use bevy_ui::{ComputedNode, UiGlobalTransform};
use oxeon::{HiddenFromMods, ModLog, ModReport};
use oxeon_editor::Editor;
use oxeon_editor_app::command_line::{Clipboard, MAX_LINE_WIDTH, Pasting};
use oxeon_editor_app::text_field::{self, MAX_FIELD, TextField};
use oxeon_editor_app::{CommandLine, Core};

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("field-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Installs plugin `name` from `root/name`, `lib` its `src/lib.ox`.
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
    std::fs::write(dir.join("src/lib.ox"), lib).unwrap();
    editor
        .run_line(&format!(":install \"{}\"", dir.display()))
        .unwrap();
}

/// A plugin with one field holding `abc` in its panel. It logs what it
/// sees each frame: its field's value and whether it's focused, and every
/// text its queries reach; and the value of each field submitted.
const FIELDS: &str = r#"use bevy::prelude::*;

fn setup(mut commands: Commands) {
    let panel = editor::ui::panel("main", "Fields", "left").unwrap();
    commands.spawn((Node::default(), editor::TextField::new("abc"), ChildOf(panel.entity)));
}

fn watch(fields: Query<&editor::TextField>, texts: Query<&Text>) {
    for field in &fields {
        info!("value {} {}", field.value, field.focused);
    }
    for text in &texts {
        info!("text {}", text.0);
    }
}

fn submitted(e: On<editor::TextSubmitted>, fields: Query<&editor::TextField>) {
    match fields.get(e.entity) {
        Ok(field) => info!("submitted {}", field.value),
        Err(_) => info!("submitted elsewhere"),
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_systems(Update, watch);
    app.add_observer(submitted);
}
"#;

struct Run {
    app: App,
    logs: Vec<String>,
}

impl Run {
    fn start(name: &str) -> Run {
        let root = folder(name);
        let mut editor = Editor::with_config(root.join("config"));
        plugin(&mut editor, &root, "fields", FIELDS);
        let mut app = oxeon_editor_app::app(editor);
        app.finish();
        app.cleanup();
        let mut run = Run {
            app,
            logs: Vec::new(),
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        while run.field().is_none() {
            assert!(Instant::now() < deadline, "no field: {:?}", run.logs);
            run.frame();
        }
        run
    }

    fn frame(&mut self) {
        self.app.update();
        self.logs.extend(
            drain::<ModLog>(&mut self.app)
                .into_iter()
                .map(|log| log.text),
        );
        let mut reports = drain::<ModReport>(&mut self.app);
        reports.retain(|r| !matches!(r, ModReport::Loaded { .. }));
        assert!(reports.is_empty(), "{reports:?} {:?}", self.logs);
    }

    /// Runs frames until `done`, within a few seconds.
    fn until(&mut self, what: &str, done: impl Fn(&Run) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            assert!(Instant::now() < deadline, "{what}: {:?}", self.logs);
            self.frame();
        }
    }

    fn field(&mut self) -> Option<Entity> {
        let world = self.app.world_mut();
        world
            .query_filtered::<Entity, With<TextField>>()
            .iter(world)
            .next()
    }

    fn value(&self, field: Entity) -> String {
        self.app
            .world()
            .get::<TextField>(field)
            .unwrap()
            .value
            .clone()
    }

    /// The field's text as the core draws it: before the cursor, at it,
    /// after it.
    fn shown(&self, field: Entity) -> (String, String, String) {
        let world = self.app.world();
        let shown = world.get::<Children>(field).expect("the field's text")[0];
        assert!(world.get::<HiddenFromMods>(shown).is_some());
        let spans = world.get::<Children>(shown).unwrap();
        (
            world.get::<Text>(shown).unwrap().0.clone(),
            world.get::<TextSpan>(spans[0]).unwrap().0.clone(),
            world.get::<TextSpan>(spans[1]).unwrap().0.clone(),
        )
    }

    fn focused(&self) -> Option<Entity> {
        text_field::focused(self.app.world())
    }

    /// Presses `keys` in one frame, as the command line's tests do: each
    /// character typed, `\n` Enter, `\x1b` Escape, `\x08` Backspace, `←`.
    fn press(&mut self, keys: &str) {
        for c in keys.chars() {
            let text = c.to_string();
            let key = match c {
                '\n' => key(Key::Enter, Some("\r")),
                '\x1b' => key(Key::Escape, Some("\x1b")),
                '\x08' => key(Key::Backspace, Some("\x08")),
                '←' => key(Key::ArrowLeft, None),
                _ => key(Key::Character(text.as_str().into()), Some(&text)),
            };
            self.app.world_mut().write_message(key);
        }
        self.frame();
    }

    fn logged(&self, text: &str) -> bool {
        self.logs.iter().any(|l| l == text)
    }

    /// Lays `entity` out at `centre`, 100 by 20 (headless, nothing does).
    fn lay_out(&mut self, entity: Entity, centre: Vec2) {
        self.app.world_mut().entity_mut(entity).insert((
            ComputedNode {
                size: Vec2::new(100.0, 20.0),
                inverse_scale_factor: 1.0,
                ..ComputedNode::default()
            },
            UiGlobalTransform::from_translation(centre),
        ));
    }

    /// A left click at `at`.
    fn click(&mut self, at: Vec2) {
        let world = self.app.world_mut();
        world.write_message(CursorMoved {
            window: Entity::PLACEHOLDER,
            position: at,
            delta: None,
        });
        for state in [ButtonState::Pressed, ButtonState::Released] {
            world.write_message(MouseButtonInput {
                button: MouseButton::Left,
                state,
                window: Entity::PLACEHOLDER,
            });
        }
        self.frame();
    }
}

fn drain<M: Message + Clone>(app: &mut App) -> Vec<M> {
    app.world_mut()
        .resource_mut::<Messages<M>>()
        .drain()
        .collect()
}

fn key(logical_key: Key, text: Option<&str>) -> KeyboardInput {
    KeyboardInput {
        key_code: KeyCode::KeyA,
        logical_key,
        state: ButtonState::Pressed,
        text: text.map(Into::into),
        repeat: false,
        window: Entity::PLACEHOLDER,
    }
}

const AT: Vec2 = Vec2::new(200.0, 100.0);

/// A click on the field focuses it; typing edits it where its cursor is,
/// keys going to it and not to the command line (`:` opens no line);
/// Enter writes the value and the plugin hears `TextSubmitted`. Meanwhile
/// the plugin sees the old value only: no key, and not the text typed.
#[test]
fn a_clicked_field_takes_the_keys_and_enter_submits_it() {
    let mut run = Run::start("submit");
    let field = run.field().unwrap();
    run.until("shown", |run| run.shown(field).0 == "abc");
    assert_eq!(
        run.shown(field),
        ("abc".into(), String::new(), String::new())
    );
    run.lay_out(field, AT);
    run.click(AT);
    assert_eq!(run.focused(), Some(field));
    run.until("focused", |run| run.logged("value abc true"));
    assert_eq!(run.shown(field), ("abc".into(), " ".into(), String::new()));

    run.press(":x\x08←←d");
    assert_eq!(run.shown(field), ("abd".into(), "c".into(), ":".into()));
    assert_eq!(run.value(field), "abc", "the value changes on Enter");
    assert_eq!(run.app.world().resource::<CommandLine>().typing, None);
    run.frame();
    run.frame();
    let seen: Vec<&String> = run
        .logs
        .iter()
        .filter(|l| l.contains('d') || l.contains(':') || l.contains('x'))
        .collect();
    assert!(seen.is_empty(), "the plugin saw what was typed: {seen:?}");
    run.press("\n");
    assert_eq!(run.focused(), None);
    assert_eq!(run.value(field), "abdc:");
    assert_eq!(
        run.shown(field),
        ("abdc:".into(), String::new(), String::new())
    );
    run.until("submitted", |run| run.logged("submitted abdc:"));
    run.until("unfocused", |run| run.logged("value abdc: false"));

    // Unfocused, keys go to the command line again.
    run.press(":");
    assert_eq!(
        run.app.world().resource::<CommandLine>().typing,
        Some(String::new())
    );
}

/// Escape drops what was typed and unfocuses: no submit.
#[test]
fn escape_keeps_the_value() {
    let mut run = Run::start("escape");
    let field = run.field().unwrap();
    assert!(text_field::focus(run.app.world_mut(), field));
    run.press("zz\x1b");
    assert_eq!(run.focused(), None);
    assert_eq!(run.value(field), "abc");
    run.until("shown", |run| run.shown(field).0 == "abc");
    run.frame();
    assert!(!run.logs.iter().any(|l| l.starts_with("submitted")));
}

/// Focus goes with a click elsewhere, the field's node, or its plugin
/// (uninstalled); the edit is dropped each time.
#[test]
fn focus_goes_with_a_click_elsewhere_the_node_or_the_plugin() {
    let mut run = Run::start("lost");
    let field = run.field().unwrap();
    run.lay_out(field, AT);
    run.click(AT);
    run.press("q");
    run.click(AT + Vec2::new(0.0, 200.0));
    assert_eq!(run.focused(), None);
    assert_eq!(run.value(field), "abc");

    assert!(text_field::focus(run.app.world_mut(), field));
    run.app.world_mut().entity_mut(field).despawn();
    run.press("q");
    assert_eq!(run.focused(), None);
    assert_eq!(
        run.app.world().resource::<CommandLine>().typing,
        None,
        "`q` typed nowhere"
    );

    // Its panel hidden (an ancestor `Display::None`): the keys go to the
    // command line again, not to a field no one sees.
    let mut run = Run::start("hidden");
    let field = run.field().unwrap();
    assert!(text_field::focus(run.app.world_mut(), field));
    let parent = run.app.world().get::<ChildOf>(field).unwrap().parent();
    run.app
        .world_mut()
        .get_mut::<bevy::ui::Node>(parent)
        .unwrap()
        .display = bevy::ui::Display::None;
    run.frame();
    assert_eq!(run.focused(), None);
    assert!(!run.app.world().get::<TextField>(field).unwrap().focused);

    // A plugin's field, its plugin uninstalled.
    let mut run = Run::start("uninstalled");
    let field = run.field().unwrap();
    assert!(text_field::focus(run.app.world_mut(), field));
    run.app
        .world_mut()
        .resource_mut::<Core>()
        .editor
        .run_line(":uninstall fields")
        .unwrap();
    run.until("taken out", |run| {
        run.app.world().get_entity(field).is_err()
    });
    run.frame();
    assert_eq!(run.focused(), None);
    run.press(":");
    assert_eq!(
        run.app.world().resource::<CommandLine>().typing,
        Some(String::new())
    );
}

/// A field takes at most `MAX_FIELD` bytes; a paste goes in as one line,
/// control and format characters dropped, as on the command line. A
/// longer value is shown cut.
#[test]
fn a_field_is_bounded_and_pastes_one_line() {
    struct Fixed(String);
    impl Clipboard for Fixed {
        fn text(&mut self) -> Option<String> {
            Some(self.0.clone())
        }
    }
    let mut run = Run::start("paste");
    let field = run.field().unwrap();
    run.app
        .insert_resource(Pasting(Box::new(Fixed("x\ny\u{202E}z\u{7}".into()))));
    assert!(text_field::focus(run.app.world_mut(), field));
    let paste = |run: &mut Run| {
        let world = run.app.world_mut();
        world.write_message(key(Key::Control, None));
        world.write_message(key(Key::Character("v".into()), Some("\u{16}")));
        world.write_message(KeyboardInput {
            state: ButtonState::Released,
            ..key(Key::Control, None)
        });
        run.frame();
    };
    paste(&mut run);
    run.press("\n");
    assert_eq!(run.value(field), "abcx yz");

    let long = "é".repeat(MAX_FIELD);
    run.app.insert_resource(Pasting(Box::new(Fixed(long))));
    assert!(text_field::focus(run.app.world_mut(), field));
    paste(&mut run);
    run.press("w\n");
    let value = run.value(field);
    assert!(value.len() <= MAX_FIELD, "{}", value.len());
    assert!(value.len() > MAX_FIELD - 2, "{}", value.len());
    assert!(value.starts_with("abcx yzé"));

    // A long value the plugin set is shown cut, and taken as typed within
    // the bound.
    run.app
        .world_mut()
        .get_mut::<TextField>(field)
        .unwrap()
        .value = "é".repeat(100_000);
    run.frame();
    let (shown, ..) = run.shown(field);
    assert!(
        shown.len() <= MAX_LINE_WIDTH && shown.ends_with('…'),
        "{}",
        shown.len()
    );
    assert!(text_field::focus(run.app.world_mut(), field));
    run.press("\n");
    assert_eq!(run.value(field), "é".repeat(MAX_FIELD / 2));
}
