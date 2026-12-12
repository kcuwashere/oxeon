//! The theme's calls in the core (docs/editor/API.md, "Theme"): the
//! contrast check against WCAG's own values, names in the caller's
//! namespace, the errors, `core.theme`. (The app's `tests/theme.rs` checks
//! the resource and the nodes.)

use oxeon_editor::{
    CONTRAST_PAIRS, DEFAULT_THEME, Editor, Event, MAX_THEMES, MIN_CONTRAST, Plugin, Tokens,
    contrast, luminance, parse_color,
};
use serde_json::{Value, json};

fn call(editor: &mut Editor, plugin: &Plugin, message: Value) -> Result<Value, String> {
    editor.call_json_as(plugin, message).map_err(|e| e.code)
}

fn rgb(text: &str) -> [u8; 3] {
    parse_color(text).unwrap()
}

fn tokens() -> Value {
    serde_json::to_value(Tokens::default_dark()).unwrap()
}

fn define(name: &str, tokens: Value) -> Value {
    json!({ "call": "theme.define", "name": name, "tokens": tokens })
}

#[test]
fn contrast_matches_wcags_values() {
    // WCAG 2's definitions, and the values its techniques give.
    assert_eq!(luminance(rgb("#000000")), 0.0);
    assert_eq!(luminance(rgb("#ffffff")), 1.0);
    assert_eq!(contrast(rgb("#000000"), rgb("#ffffff")), 21.0);
    assert_eq!(contrast(rgb("#ffffff"), rgb("#000000")), 21.0);
    assert_eq!(contrast(rgb("#3a7bd5"), rgb("#3a7bd5")), 1.0);
    let near = |a: &str, b: &str, want: f64| {
        let got = contrast(rgb(a), rgb(b));
        assert!((got - want).abs() < 0.005, "{a} on {b}: {got}, not {want}");
    };
    // #767676 is the lightest grey at 4.5:1 on white; #777777 falls short.
    near("#767676", "#ffffff", 4.54);
    near("#777777", "#ffffff", 4.48);
    // #595959 is the lightest at 7:1.
    near("#595959", "#ffffff", 7.0);
    near("#ff0000", "#ffffff", 4.0);
    near("#0000ff", "#ffffff", 8.59);
    near("#008000", "#ffffff", 5.14);
    assert!(contrast(rgb("#767676"), rgb("#ffffff")) >= MIN_CONTRAST);
    assert!(contrast(rgb("#777777"), rgb("#ffffff")) < MIN_CONTRAST);
}

#[test]
fn colours_are_rrggbb() {
    assert_eq!(parse_color("#0aF0c3"), Some([0x0a, 0xf0, 0xc3]));
    for bad in [
        "", "#", "0af0c3", "#0af0c", "#0af0c3f", "#0af0cg", "#fff", "#+1+2+3", "red",
    ] {
        assert_eq!(parse_color(bad), None, "{bad}");
    }
}

#[test]
fn the_default_theme_is_current_and_high_contrast() {
    let mut editor = Editor::new();
    let theme = editor.call_json(json!({ "call": "theme.get" })).unwrap();
    assert_eq!(theme["name"], DEFAULT_THEME);
    assert_eq!(theme["tokens"], tokens());
    assert_eq!(
        editor.call_json(json!({ "call": "theme.list" })).unwrap(),
        json!([DEFAULT_THEME])
    );
    let t = Tokens::default_dark();
    let pair = |a: &str, b: &str| contrast(rgb(t.color(a).unwrap()), rgb(t.color(b).unwrap()));
    // EDITOR.md: 7:1 for body text in the default theme.
    assert!(pair("text", "surface") >= 7.0);
    for (front, back) in CONTRAST_PAIRS {
        assert!(pair(front, back) >= 7.0, "{front} on {back}");
    }
}

#[test]
fn define_set_get_and_list() {
    let mut editor = Editor::new();
    let light = Plugin::new("light-theme", []);
    let mut t = tokens();
    t["surface"] = json!("#FAFAFA");
    t["surface_raised"] = json!("#eeeeee");
    t["text"] = json!("#1a1a1a");
    t["text_muted"] = json!("#595959");
    t["accent"] = json!("#0b5cad");
    t["selection"] = json!("#cce0ff");
    t["warning"] = json!("#7a4d00");
    t["error"] = json!("#b00020");
    assert_eq!(
        call(&mut editor, &light, define("day", t.clone())),
        Ok(json!({}))
    );
    // Defined, not chosen.
    assert_eq!(editor.theme().name, DEFAULT_THEME);
    assert_eq!(editor.theme_generation(), 0);
    assert_eq!(editor.take_events(64), []);
    assert_eq!(
        call(&mut editor, &light, json!({ "call": "theme.list" })),
        Ok(json!(["core.default", "light_theme.day"]))
    );
    let set = call(
        &mut editor,
        &light,
        json!({ "call": "theme.set", "name": "light_theme.day" }),
    )
    .unwrap();
    assert_eq!(set["name"], "light_theme.day");
    // Colours are kept lowercase.
    assert_eq!(set["tokens"]["surface"], "#fafafa");
    assert_eq!(editor.theme_generation(), 1);
    assert_eq!(editor.take_events(64), [Event::ThemeChanged]);
    assert_eq!(
        call(&mut editor, &light, json!({ "call": "theme.get" })).unwrap(),
        set
    );
    // Setting the current theme again changes nothing.
    call(
        &mut editor,
        &light,
        json!({ "call": "theme.set", "name": "light_theme.day" }),
    )
    .unwrap();
    assert_eq!(editor.theme_generation(), 1);
    assert_eq!(editor.take_events(64), []);
    // Redefining (a reload) replaces it, and the current one changes.
    t["accent"] = json!("#004c99");
    assert_eq!(
        call(&mut editor, &light, define("light_theme.day", t)),
        Ok(json!({}))
    );
    assert_eq!(editor.theme().tokens.accent, "#004c99");
    assert_eq!(editor.theme_generation(), 2);
    assert_eq!(editor.take_events(64), [Event::ThemeChanged]);
    assert_eq!(
        call(
            &mut editor,
            &light,
            json!({ "call": "theme.set", "name": "light_theme.night" })
        ),
        Err("no_theme".into())
    );
    // The user's command; short names find `core.`.
    let theme = editor.run_line("theme core.default").unwrap();
    assert_eq!(theme["name"], DEFAULT_THEME);
    assert_eq!(editor.theme_generation(), 3);
    assert_eq!(editor.take_events(64), [Event::ThemeChanged]);
    let error = editor.run_line("core.theme nothing.here").unwrap_err();
    assert_eq!(error.code, "no_theme");
    assert!(
        error.message.contains("`light_theme.day`"),
        "{}",
        error.message
    );
}

#[test]
fn low_contrast_is_refused_naming_the_pair_and_ratio() {
    let mut editor = Editor::new();
    let plugin = Plugin::new("dim", []);
    // #777777 on #ffffff is 4.48:1; rounded down, it shows as 4.47.
    let pairs = [
        ("text", "surface", "#777777", "#ffffff"),
        ("text_muted", "surface", "#333333", "#181818"),
        ("accent", "surface", "#20406f", "#181818"),
        ("warning", "surface", "#5a4a00", "#181818"),
        ("error", "surface", "#6a1010", "#181818"),
        ("text", "surface_raised", "#ececec", "#a0a0a0"),
        ("text", "selection", "#ececec", "#9090c0"),
    ];
    for (front, back, fg, bg) in pairs {
        let mut t = tokens();
        t[front] = json!(fg);
        t[back] = json!(bg);
        if back == "surface" && front != "text" {
            // Keep the other pairs readable on the new surface.
            t["text"] = json!(if bg == "#ffffff" {
                "#000000"
            } else {
                "#ececec"
            });
        }
        let error = editor
            .call_json_as(&plugin, define("t", t))
            .expect_err(front);
        assert_eq!(error.code, "low_contrast", "{front} on {back}");
        let ratio = contrast(rgb(fg), rgb(bg));
        assert!(ratio < MIN_CONTRAST);
        let shown = format!("{:.2}:1", (ratio * 100.0).floor() / 100.0);
        assert!(
            error
                .message
                .contains(&format!("`{front}` against `{back}`"))
                && error.message.contains(&shown),
            "{}",
            error.message
        );
    }
    let error = {
        let mut t = tokens();
        t["text"] = json!("#777777");
        t["surface"] = json!("#ffffff");
        editor.call_json_as(&plugin, define("t", t)).unwrap_err()
    };
    assert!(error.message.contains("4.47:1"), "{}", error.message);
    // Nothing was kept.
    assert_eq!(editor.themes(), [DEFAULT_THEME]);
    // `border` isn't checked: it's no text's background.
    let mut t = tokens();
    t["border"] = json!("#181818");
    assert_eq!(call(&mut editor, &plugin, define("t", t)), Ok(json!({})));
}

#[test]
fn bad_colours_and_sizes_are_bad_arguments() {
    let mut editor = Editor::new();
    let plugin = Plugin::new("bad", []);
    let with = |key: &str, value: Value| {
        let mut t = tokens();
        t[key] = value;
        t
    };
    for t in [
        with("surface", json!("#fff")),
        with("text", json!("white")),
        with("border", json!("#12345g")),
        with("font_size", json!(0.0)),
        with("line_height", json!(-1.0)),
        with("space", json!([2.0, 4.0, 0.0, 16.0])),
        // Sizes are bounded, so no theme can break the layout.
        with("font_size", json!(3e38)),
        with("font_size_large", json!(1000.5)),
        with("space", json!([2.0, 4.0, 8.0, 1001.0])),
        with("line_height", json!(10.5)),
    ] {
        assert_eq!(
            call(&mut editor, &plugin, define("t", t.clone())),
            Err("bad_argument".into()),
            "{t}"
        );
    }
    // The bounds themselves are sizes.
    let mut t = with("font_size_large", json!(1000.0));
    t["line_height"] = json!(10.0);
    assert_eq!(call(&mut editor, &plugin, define("max", t)), Ok(json!({})));
    // A missing, extra or mistyped token is a call that isn't one.
    let mut missing = tokens();
    missing.as_object_mut().unwrap().remove("error");
    for t in [
        missing,
        with("shadow", json!("#000000")),
        with("space", json!([2.0, 4.0])),
    ] {
        assert_eq!(
            call(&mut editor, &plugin, define("t", t.clone())),
            Err("bad_call".into()),
            "{t}"
        );
    }
}

#[test]
fn themes_are_named_in_the_plugins_namespace() {
    let mut editor = Editor::new();
    let alpha = Plugin::new("alpha-theme", []);
    let beta = Plugin::new("beta", []);
    for name in [
        "beta.dark",
        "core.dark",
        "core.default",
        "alpha_theme.Dark",
        "alpha_theme.",
    ] {
        assert_eq!(
            call(&mut editor, &alpha, define(name, tokens())),
            Err("bad_name".into()),
            "{name}"
        );
    }
    let long = format!("alpha_theme.{}", "x".repeat(64));
    assert_eq!(
        call(&mut editor, &alpha, define(&long, tokens())),
        Err("bad_name".into())
    );
    call(&mut editor, &alpha, define("dark", tokens())).unwrap();
    // Each plugin's namespace is its own; the user may define in any but
    // can't take a plugin's theme, or the core's.
    assert_eq!(
        call(&mut editor, &beta, define("alpha_theme.dark", tokens())),
        Err("bad_name".into())
    );
    for name in ["alpha_theme.dark", "core.default"] {
        assert_eq!(
            editor.call_json(define(name, tokens())).unwrap_err().code,
            "taken",
            "{name}"
        );
    }
    editor.call_json(define("mine.dark", tokens())).unwrap();
    assert_eq!(
        editor.themes(),
        ["alpha_theme.dark", "core.default", "mine.dark"]
    );
    // A plugin may define at most MAX_THEMES.
    for i in 1..MAX_THEMES {
        call(&mut editor, &alpha, define(&format!("t{i}"), tokens())).unwrap();
    }
    assert_eq!(
        call(&mut editor, &alpha, define("one_more", tokens())),
        Err("too_many_themes".into())
    );
    // Redefining one it has is still allowed.
    assert_eq!(
        call(&mut editor, &alpha, define("t1", tokens())),
        Ok(json!({}))
    );
}

#[test]
fn plugins_need_no_grant_for_themes() {
    let mut editor = Editor::new();
    let plugin = Plugin::new("plain", []);
    for message in [
        json!({ "call": "theme.get" }),
        json!({ "call": "theme.list" }),
        json!({ "call": "theme.set", "name": "core.default" }),
        json!({ "call": "command.run", "line": "theme core.default" }),
    ] {
        assert!(
            call(&mut editor, &plugin, message.clone()).is_ok(),
            "{message}"
        );
    }
}

/// An observer of the editor's events can't change the current theme
/// (`in_event`: it would make `core.theme_changed`, and observers could
/// answer each other forever); it may define other themes and choose the
/// current one again, which change nothing. The user's `:theme` goes on.
#[test]
fn observers_cant_change_the_theme() {
    let mut editor = Editor::new();
    let plugin = Plugin::new("swap", []);
    assert_eq!(
        call(&mut editor, &plugin, define("a", tokens())),
        Ok(json!({}))
    );
    editor.set_delivering(true);
    let set = |editor: &mut Editor, name: &str| {
        call(
            editor,
            &plugin,
            json!({ "call": "theme.set", "name": name }),
        )
    };
    assert_eq!(set(&mut editor, "swap.a"), Err("in_event".into()));
    assert!(set(&mut editor, DEFAULT_THEME).is_ok());
    assert_eq!(
        call(&mut editor, &plugin, define("b", tokens())),
        Ok(json!({}))
    );
    assert_eq!(editor.take_events(64), []);
    editor.run_line("theme swap.a").unwrap();
    assert_eq!(editor.take_events(64), [Event::ThemeChanged]);
    assert_eq!(
        call(&mut editor, &plugin, define("a", tokens())),
        Err("in_event".into())
    );
    editor.set_delivering(false);
    assert_eq!(
        call(&mut editor, &plugin, define("a", tokens())),
        Ok(json!({}))
    );
    assert_eq!(editor.take_events(64), [Event::ThemeChanged]);
}
