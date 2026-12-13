//! The command line taking keys (docs/editor/API.md, "The command line"),
//! and the centre showing its lines and answers. `:` starts a line, typing
//! adds to it, Backspace takes the last character back (and the line, once
//! it's empty), Escape drops it, Up and Down go through the lines run
//! before, Enter runs it with [`oxeon_editor::Editor::run_line`] as the
//! user. The centre then gets the line as typed, and the answer: its JSON a
//! line at a time, or the error with its code, as `oxeon-editor` prints
//! them on its standard output and error without a window.
//!
//! Keys are Bevy's [`KeyboardInput`] messages: a window's from Bevy's
//! input, a test's written by hand. Plugins never see them (API.md,
//! "Input"); a key reaches a plugin only as a command it registered.

use std::collections::VecDeque;

use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy_app::{App, Update};
use bevy_ecs::message::{MessageCursor, Messages};
use bevy_ecs::prelude::*;
use bevy_text::TextSpan;
use bevy_ui::Node;
use bevy_ui::widget::Text;
use oxeon::HiddenFromMods;
use serde_json::Value;

use crate::theme::{self, Styled};
use crate::{Core, Frame};

/// The most lines the centre keeps; older ones go.
pub const MAX_CENTRE_LINES: usize = 500;

/// The most lines of one answer the centre shows; a line counts the rest.
pub const MAX_ANSWER_LINES: usize = 200;

/// The most lines the command line remembers for Up and Down.
pub const MAX_HISTORY: usize = 100;

/// The longest line the command line takes, in bytes.
pub const MAX_LINE: usize = 4096;

/// The longest line the centre shows, in bytes: a longer one (an answer's
/// long string, a report) is cut there, ending in `…`.
pub const MAX_LINE_WIDTH: usize = 1024;

/// The command line's state, a resource.
#[derive(Resource, Debug, Default)]
pub struct CommandLine {
    /// What's typed after the `:`, while a line is.
    pub typing: Option<String>,
    /// The lines run, oldest first, without repeats in a row.
    pub history: Vec<String>,
    /// Which line of `history` Up and Down show, and what was typed before
    /// the first Up, given back by Down past the newest.
    browsing: Option<(usize, String)>,
    /// The centre's lines, oldest first.
    lines: VecDeque<Entity>,
}

/// What a key did.
#[derive(Debug, PartialEq, Eq)]
enum Pressed {
    Nothing,
    Changed,
    Run(String),
}

impl CommandLine {
    /// The centre's lines, oldest first: a node each, its text a
    /// [`Text`].
    pub fn lines(&self) -> impl Iterator<Item = Entity> + '_ {
        self.lines.iter().copied()
    }

    fn press(&mut self, key: &KeyboardInput) -> Pressed {
        if key.state != ButtonState::Pressed {
            return Pressed::Nothing;
        }
        let Some(typing) = self.typing.as_mut() else {
            if typed(key) == Some(":") {
                self.typing = Some(String::new());
                self.browsing = None;
                return Pressed::Changed;
            }
            return Pressed::Nothing;
        };
        match &key.logical_key {
            Key::Enter => {
                let line = self.typing.take().unwrap_or_default();
                self.browsing = None;
                if line.trim().is_empty() {
                    return Pressed::Changed;
                }
                if self.history.last() != Some(&line) {
                    self.history.push(line.clone());
                    if self.history.len() > MAX_HISTORY {
                        self.history.remove(0);
                    }
                }
                Pressed::Run(line)
            }
            Key::Escape => {
                self.typing = None;
                self.browsing = None;
                Pressed::Changed
            }
            Key::Backspace => {
                if typing.pop().is_none() {
                    self.typing = None;
                    self.browsing = None;
                }
                Pressed::Changed
            }
            Key::ArrowUp => {
                let at = match &self.browsing {
                    Some((0, _)) => return Pressed::Nothing,
                    Some((at, _)) => at - 1,
                    None if self.history.is_empty() => return Pressed::Nothing,
                    None => {
                        let draft = typing.clone();
                        self.browsing = Some((self.history.len(), draft));
                        self.history.len() - 1
                    }
                };
                if let Some((browsing, _)) = &mut self.browsing {
                    *browsing = at;
                }
                self.typing = Some(self.history[at].clone());
                Pressed::Changed
            }
            Key::ArrowDown => {
                let Some((at, draft)) = &mut self.browsing else {
                    return Pressed::Nothing;
                };
                *at += 1;
                self.typing = Some(match self.history.get(*at) {
                    Some(line) => line.clone(),
                    None => {
                        let draft = std::mem::take(draft);
                        self.browsing = None;
                        draft
                    }
                });
                Pressed::Changed
            }
            _ => match typed(key) {
                Some(text) if typing.len() + text.len() <= MAX_LINE => {
                    typing.push_str(text);
                    Pressed::Changed
                }
                _ => Pressed::Nothing,
            },
        }
    }
}

/// The text a key types, if any: none for keys typing control characters
/// (Ctrl with a letter, Tab, Delete).
fn typed(key: &KeyboardInput) -> Option<&str> {
    key.text
        .as_deref()
        .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<CommandLine>()
        // (Bevy's input adds it too, in a window.)
        .add_message::<KeyboardInput>()
        .add_systems(Update, keys);
}

/// Takes the keys pressed since the last frame, and runs a line on Enter.
fn keys(world: &mut World, mut cursor: Local<MessageCursor<KeyboardInput>>) {
    let keys: Vec<KeyboardInput> = cursor
        .read(world.resource::<Messages<KeyboardInput>>())
        .cloned()
        .collect();
    let mut changed = false;
    for key in &keys {
        match world.resource_mut::<CommandLine>().press(key) {
            Pressed::Nothing => {}
            Pressed::Changed => changed = true,
            Pressed::Run(line) => {
                changed = true;
                run(world, &line);
            }
        }
    }
    if changed {
        show(world);
    }
}

/// Writes the command line's text and cursor as its state is.
fn show(world: &mut World) {
    let typing = world.resource::<CommandLine>().typing.clone();
    let frame = world.resource::<Frame>();
    let (line, cursor) = (frame.command_line, frame.cursor);
    let (text, block) = match typing {
        Some(typing) => (format!(":{typing}"), " "),
        None => (String::new(), ""),
    };
    if let Some(mut node) = world.get_mut::<Text>(line) {
        node.0 = text;
    }
    if let Some(mut span) = world.get_mut::<TextSpan>(cursor) {
        span.0 = block.to_owned();
    }
}

/// Runs `line` as the user, and shows it and its answer in the centre.
pub(crate) fn run(world: &mut World, line: &str) {
    let answer = world.resource_mut::<Core>().editor.run_line(line);
    let mut lines = vec![(format!(":{line}"), Styled::Typed)];
    match answer {
        Ok(Value::Null) => {}
        Ok(value) => {
            let pretty = serde_json::to_string_pretty(&value).unwrap_or_default();
            let all: Vec<&str> = pretty.lines().collect();
            for text in all.iter().take(MAX_ANSWER_LINES) {
                lines.push(((*text).to_owned(), Styled::Answer));
            }
            if all.len() > MAX_ANSWER_LINES {
                let more = all.len() - MAX_ANSWER_LINES;
                lines.push((format!("... and {more} more lines"), Styled::Typed));
            }
        }
        Err(error) => lines.push((
            format!("error[{}]: {}", error.code, error.message),
            Styled::Error,
        )),
    }
    push(world, lines);
}

/// Adds `lines` at the bottom of the centre, each styled as its role says;
/// past [`MAX_CENTRE_LINES`], the oldest go.
pub(crate) fn push(world: &mut World, lines: Vec<(String, Styled)>) {
    let centre = world.resource::<Frame>().centre;
    for (text, role) in lines {
        let text = cut(text);
        let entity = world
            .spawn((
                Node {
                    flex_shrink: 0.0,
                    ..Node::default()
                },
                Text::new(text),
                HiddenFromMods,
                ChildOf(centre),
            ))
            .id();
        theme::style(world, entity, role);
        let mut command_line = world.resource_mut::<CommandLine>();
        command_line.lines.push_back(entity);
        let old = (command_line.lines.len() > MAX_CENTRE_LINES)
            .then(|| command_line.lines.pop_front())
            .flatten();
        if let Some(old) = old {
            world.despawn(old);
        }
    }
}

/// `text` within [`MAX_LINE_WIDTH`] bytes: cut at a character's start,
/// ending in `…` (counted), when longer.
fn cut(mut text: String) -> String {
    if text.len() > MAX_LINE_WIDTH {
        let mut end = MAX_LINE_WIDTH - '…'.len_utf8();
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push('…');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lines_are_cut_at_a_character() {
        assert_eq!(cut("short".to_owned()), "short");
        let exact = "x".repeat(MAX_LINE_WIDTH);
        assert_eq!(cut(exact.clone()), exact);
        let long = cut("é".repeat(MAX_LINE_WIDTH));
        assert!(long.len() <= MAX_LINE_WIDTH, "{}", long.len());
        assert!(long.ends_with("é…"), "{long}");
    }
    use bevy::input::keyboard::KeyCode;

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

    fn typing(line: &mut CommandLine, text: &str) {
        for c in text.chars() {
            let s = c.to_string();
            line.press(&key(Key::Character(s.as_str().into()), Some(&s)));
        }
    }

    #[test]
    fn up_and_down_go_through_the_history_and_back_to_the_draft() {
        let mut line = CommandLine::default();
        for run in ["one", "two"] {
            typing(&mut line, ":");
            typing(&mut line, run);
            assert_eq!(line.press(&key(Key::Enter, None)), Pressed::Run(run.into()));
        }
        typing(&mut line, ":dr");
        let up = || key(Key::ArrowUp, None);
        let down = || key(Key::ArrowDown, None);
        line.press(&up());
        assert_eq!(line.typing.as_deref(), Some("two"));
        line.press(&up());
        assert_eq!(line.typing.as_deref(), Some("one"));
        assert_eq!(line.press(&up()), Pressed::Nothing);
        line.press(&down());
        assert_eq!(line.typing.as_deref(), Some("two"));
        line.press(&down());
        assert_eq!(line.typing.as_deref(), Some("dr"));
        assert_eq!(line.press(&down()), Pressed::Nothing);
        // A line run again in a row is remembered once.
        line.typing = Some("two".into());
        line.press(&key(Key::Enter, None));
        assert_eq!(line.history, ["one", "two"]);
    }

    #[test]
    fn control_characters_and_long_lines_arent_typed() {
        let mut line = CommandLine::default();
        typing(&mut line, ":");
        line.press(&key(Key::Character("c".into()), Some("\u{3}")));
        line.press(&key(Key::Tab, Some("\t")));
        assert_eq!(line.typing.as_deref(), Some(""));
        typing(&mut line, &"x".repeat(MAX_LINE + 1));
        assert_eq!(line.typing.as_ref().map(String::len), Some(MAX_LINE));
    }
}
