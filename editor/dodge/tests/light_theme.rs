//! The light theme (`editor/examples/light_theme`), the editor's example
//! theme plugin: installed from its folder as a user installs it, beside
//! the edit log, run by the editor's app headless against dodge. Choosing a
//! theme restyles the core's frame and every plugin's panel at once.

mod common;

use std::path::Path;

use bevy::prelude::*;
use oxeon_editor::{CONTRAST_PAIRS, DEFAULT_THEME, Tokens, contrast, parse_color};
use oxeon_editor_app::{Frame, Theme};
use serde_json::json;

use common::{Run, attach, example, first, free_port, rgb, start_dodge};

const LIGHT: &str = "light_theme.light";

/// The current theme's tokens, as the core keeps them, once it's `name`.
fn tokens(run: &mut Run, name: &str) -> Tokens {
    let theme = run
        .editor()
        .editor
        .call_json(json!({ "call": "theme.get" }))
        .unwrap();
    assert_eq!(theme["name"], name, "{:?}", run.logs);
    serde_json::from_value(theme["tokens"].clone()).unwrap()
}

/// The resource `editor::Theme` has `tokens`' colours.
fn assert_theme(theme: &Theme, name: &str, tokens: &Tokens) {
    assert_eq!(theme.name, name);
    assert_eq!(theme.surface, rgb(&tokens.surface));
    assert_eq!(theme.surface_raised, rgb(&tokens.surface_raised));
    assert_eq!(theme.text, rgb(&tokens.text));
    assert_eq!(theme.text_muted, rgb(&tokens.text_muted));
    assert_eq!(theme.warning, rgb(&tokens.warning));
}

/// The resource `editor::Theme` once it's `name`: the plugin's `Startup`
/// runs once the app has loaded it, and the resource follows in `First`.
fn theme_once(run: &mut Run, name: &str) -> Theme {
    for _ in 0..50 {
        let theme = run.theme();
        if theme.name == name {
            return theme;
        }
        run.frames(1);
    }
    panic!("not {name}: {:?} {:?}", run.theme().name, run.logs);
}

fn background(run: &Run, e: Entity) -> Option<Color> {
    run.app.world().get::<BackgroundColor>(e).map(|b| b.0)
}

/// The core's frame, the edit log's rows and their colours, all in
/// `theme`'s.
fn assert_styled(run: &mut Run, theme: &Theme) {
    let frame = run.app.world().resource::<Frame>();
    let (root, command_line) = (frame.root, frame.command_line);
    assert_eq!(background(run, root), Some(theme.surface));
    assert_eq!(background(run, command_line), Some(theme.surface_raised));
    let rows = run.log_rows();
    assert_eq!(background(run, rows), Some(theme.surface));
    let lines = run.log_lines();
    assert_eq!(
        lines.iter().map(|(_, c)| *c).collect::<Vec<_>>(),
        [theme.text_muted, theme.text],
        "{lines:?}"
    );
}

/// Installed with the edit log, the light theme is the current one from
/// the start: the core's frame and the edit log's panel take its colours.
/// `:theme core.default` and back restyles both.
#[test]
fn the_light_theme_styles_the_frame_and_the_edit_log() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut run = Run::start(
        "light-theme",
        &[(example("light_theme"), ""), (example("edit_log"), "read")],
    );
    let light = theme_once(&mut run, LIGHT);
    run.assert_ran();
    let light_tokens = tokens(&mut run, LIGHT);
    assert_theme(&light, LIGHT, &light_tokens);
    assert_eq!(light_tokens.surface, "#fafafa");

    attach(&mut run.editor().editor, port);
    run.line("set #score Transform.translation.1 100");
    run.log_lines_once(|l| first(l, "1 edit"));
    assert_styled(&mut run, &light);

    run.line(&format!(":theme {DEFAULT_THEME}"));
    run.frames(2);
    let dark = run.theme();
    assert_theme(&dark, DEFAULT_THEME, &Tokens::default_dark());
    assert_styled(&mut run, &dark);

    run.line(&format!(":theme {LIGHT}"));
    run.frames(2);
    assert_eq!(run.theme(), light);
    assert_styled(&mut run, &light);
    run.assert_ran();
}

/// Every pair the editor checks is at least 7:1 in the light theme, the
/// bar `core.default` meets, not only the rule's 4.5:1; its border is at
/// least 3:1 on its surface, WCAG's for what isn't text.
#[test]
fn the_light_theme_meets_the_default_themes_contrast() {
    let mut run = Run::start("light-theme-contrast", &[(example("light_theme"), "")]);
    theme_once(&mut run, LIGHT);
    run.assert_ran();
    let list = run
        .editor()
        .editor
        .call_json(json!({ "call": "theme.list" }))
        .unwrap();
    let tokens = tokens(&mut run, LIGHT);
    let ratio = |fg: &str, bg: &str| {
        contrast(
            parse_color(tokens.color(fg).unwrap()).unwrap(),
            parse_color(tokens.color(bg).unwrap()).unwrap(),
        )
    };
    for (fg, bg) in CONTRAST_PAIRS {
        assert!(ratio(fg, bg) >= 7.0, "{fg} on {bg}: {}", ratio(fg, bg));
    }
    assert!(ratio("border", "surface") >= 3.0);
    assert_eq!(list, json!([DEFAULT_THEME, LIGHT]));
}

/// A copy of the example whose tokens fail the contrast rule says why and
/// leaves the theme as it was: the editor stays readable.
#[test]
fn a_copy_under_the_contrast_rule_leaves_the_theme_as_it_was() {
    let copy = Path::new(env!("CARGO_TARGET_TMPDIR")).join("light-theme-copy/low");
    let _ = std::fs::remove_dir_all(&copy);
    std::fs::create_dir_all(copy.join("src")).unwrap();
    let from = example("light_theme");
    std::fs::copy(from.join("Oxeon.toml"), copy.join("Oxeon.toml")).unwrap();
    let lib = std::fs::read_to_string(from.join("src/lib.ox")).unwrap();
    let low = lib.replace(
        r##""text_muted": "#4f4f4f""##,
        r##""text_muted": "#c0c0c0""##,
    );
    assert_ne!(low, lib);
    std::fs::write(copy.join("src/lib.ox"), low).unwrap();

    let mut run = Run::start("light-theme-low", &[(copy, "")]);
    for _ in 0..50 {
        if !run.logs.is_empty() {
            break;
        }
        run.frames(1);
    }
    run.assert_ran();
    assert_eq!(run.theme().name, DEFAULT_THEME);
    assert!(
        run.logs.iter().any(|l| l.starts_with(
            "light theme: not defined: low_contrast: `text_muted` against `surface` has a contrast of 1.74:1"
        )),
        "{:?}",
        run.logs
    );
}
