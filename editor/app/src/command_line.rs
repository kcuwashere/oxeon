//! The command line taking keys (docs/editor/API.md, "The command line"),
//! and the centre showing its lines and answers. `:` starts a line, typing
//! inserts at the cursor, Left and Right move it a character, Home and End
//! (Ctrl+A, Ctrl+E) to either end, Backspace takes the character before it
//! back (and the line, once it's empty), Delete the one at it, Ctrl+V
//! (Cmd+V on macOS, Shift+Insert) pastes the clipboard's text at it, Escape
//! drops the line, Up and Down go through the lines run before, Enter runs
//! it with [`oxeon_editor::Editor::run_line`] as the user. The centre then gets the line as typed, and the answer: its JSON a
//! line at a time, or the error with its code, as `oxeon-editor` prints
//! them on its standard output and error without a window.
//!
//! Keys are Bevy's [`KeyboardInput`] messages: a window's from Bevy's
//! input, a test's written by hand. Plugins never see them (API.md,
//! "Input"); a key reaches a plugin only as a command it registered. Nor
//! does the clipboard: only a paste here reads it.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyboardFocusLost, KeyboardInput};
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
    /// Where the cursor is in `typing`, in characters (so never inside
    /// one): typing inserts there. Private: `press` keeps it within
    /// `typing` (and clamps it first, as `typing` is public).
    cursor: usize,
    /// The lines run, oldest first, without repeats in a row.
    pub history: Vec<String>,
    /// Which line of `history` Up and Down show, and what was typed before
    /// the first Up, given back by Down past the newest.
    browsing: Option<(usize, String)>,
    /// The centre's lines, oldest first.
    lines: VecDeque<Entity>,
    /// The modifiers held, from the keys' own messages (headless tests
    /// write no `ButtonInput`), all let go when the window loses focus.
    held: Held,
}

/// Modifier keys held down.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Held {
    control: bool,
    alt: bool,
    shift: bool,
    command: bool,
}

/// Where a paste's text comes from: the system's clipboard in the app
/// ([`SystemClipboard`]), text given by hand in tests.
pub trait Clipboard: Send + Sync {
    /// The clipboard's text, or `None` (an error, no text, an image).
    fn text(&mut self) -> Option<String>;
}

/// The clipboard [`CommandLine`] pastes from, a resource; tests may
/// replace it.
#[derive(Resource)]
pub struct Pasting(pub Box<dyn Clipboard>);

/// How long a paste waits for the clipboard: past it, the paste inserts
/// nothing and the frame goes on.
pub const CLIPBOARD_TIMEOUT: Duration = Duration::from_millis(200);

/// One read of a clipboard: its text, `None` when it holds none, or the
/// error.
pub type ClipboardRead = Box<dyn FnMut() -> Result<Option<String>, String>>;

/// What one read answers.
type Answer = Result<Option<String>, String>;

/// Opens a clipboard on its own thread (so it needn't be `Send`).
pub type OpenClipboard = Box<dyn FnOnce() -> ClipboardRead + Send>;

/// The system's clipboard through `arboard`, read on a thread of its own
/// (arboard's reads are unbounded: Wayland reads to the end, X11 waits up
/// to 4 s), started at the first paste (so never headless unless pasted
/// to). A paste waits [`CLIPBOARD_TIMEOUT`] for the answer; past it, one
/// warning, and pastes are ignored until the read answers (that late
/// answer is dropped, never inserted). A failure is logged once; a
/// clipboard holding no text isn't one.
pub struct SystemClipboard(Mutex<Reader>);

struct Reader {
    /// Opens the clipboard, until the thread starts.
    open: Option<OpenClipboard>,
    thread: Option<(Sender<()>, Receiver<Answer>)>,
    /// A read timed out and hasn't answered yet.
    busy: bool,
    warned: bool,
    /// Warnings logged (for tests).
    warnings: usize,
}

impl Default for SystemClipboard {
    fn default() -> Self {
        Self::new(Box::new(|| {
            let mut clipboard = arboard::Clipboard::new();
            Box::new(move || {
                let clipboard = clipboard.as_mut().map_err(|error| error.to_string())?;
                match clipboard.get_text() {
                    Ok(text) => Ok(Some(text)),
                    Err(arboard::Error::ContentNotAvailable) => Ok(None),
                    Err(error) => Err(error.to_string()),
                }
            })
        }))
    }
}

impl SystemClipboard {
    /// A clipboard read through `open`'s reader on a thread of its own.
    pub fn new(open: OpenClipboard) -> Self {
        Self(Mutex::new(Reader {
            open: Some(open),
            thread: None,
            busy: false,
            warned: false,
            warnings: 0,
        }))
    }

    fn reader(&mut self) -> &mut Reader {
        self.0.get_mut().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Reader {
    fn warn(&mut self, message: String) {
        bevy_log::warn!("{message}");
        self.warnings += 1;
    }
}

impl Clipboard for SystemClipboard {
    fn text(&mut self) -> Option<String> {
        let reader = self.reader();
        if let Some(open) = reader.open.take() {
            let (ask, asked) = mpsc::channel::<()>();
            let (answer, answers) = mpsc::channel();
            let started = std::thread::Builder::new()
                .name("clipboard".into())
                .spawn(move || {
                    let mut read = open();
                    while asked.recv().is_ok() {
                        if answer.send(read()).is_err() {
                            break;
                        }
                    }
                });
            match started {
                Ok(_) => reader.thread = Some((ask, answers)),
                Err(error) => reader.warn(format!("can't read the clipboard: {error}")),
            }
        }
        let (ask, answers) = reader.thread.as_ref()?;
        if reader.busy {
            match answers.try_recv() {
                // The late answer: dropped.
                Ok(_) => reader.busy = false,
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return None,
            }
        }
        ask.send(()).ok()?;
        match answers.recv_timeout(CLIPBOARD_TIMEOUT) {
            Ok(Ok(text)) => text,
            Ok(Err(error)) => {
                if !std::mem::replace(&mut reader.warned, true) {
                    reader.warn(format!("can't read the clipboard: {error}"));
                }
                None
            }
            Err(RecvTimeoutError::Timeout) => {
                reader.busy = true;
                reader.warn(format!(
                    "the clipboard didn't answer within {} ms: pastes are ignored until it does",
                    CLIPBOARD_TIMEOUT.as_millis()
                ));
                None
            }
            Err(RecvTimeoutError::Disconnected) => None,
        }
    }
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

    /// Lets go of every modifier: the window lost focus, so their
    /// releases won't come.
    fn let_go(&mut self) {
        self.held = Held::default();
    }

    /// Follows the modifier keys: `key` pressed or let go.
    pub(crate) fn track(&mut self, key: &KeyboardInput) -> Held {
        let down = key.state == ButtonState::Pressed;
        match &key.logical_key {
            Key::Control => self.held.control = down,
            Key::Alt | Key::AltGraph => self.held.alt = down,
            Key::Shift => self.held.shift = down,
            Key::Super | Key::Meta => self.held.command = down,
            _ => {}
        }
        self.held
    }

    fn press(&mut self, key: &KeyboardInput, clipboard: &mut dyn Clipboard) -> Pressed {
        // `typing` is public: keep the cursor within it.
        if let Some(typing) = &self.typing {
            self.cursor = self.cursor.min(typing.chars().count());
        }
        let held = self.track(key);
        if key.state != ButtonState::Pressed {
            return Pressed::Nothing;
        }
        let Some(typing) = self.typing.as_mut() else {
            if !held.shortcuts() && !held.command && typed(key) == Some(":") {
                self.typing = Some(String::new());
                self.cursor = 0;
                self.browsing = None;
                return Pressed::Changed;
            }
            return Pressed::Nothing;
        };
        match &key.logical_key {
            Key::Enter => {
                let line = self.typing.take().unwrap_or_default();
                self.cursor = 0;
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
                self.cursor = 0;
                self.browsing = None;
                Pressed::Changed
            }
            Key::Backspace if typing.is_empty() => {
                self.typing = None;
                self.cursor = 0;
                self.browsing = None;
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
                let line = self.history[at].clone();
                self.cursor = line.chars().count();
                self.typing = Some(line);
                Pressed::Changed
            }
            Key::ArrowDown => {
                let Some((at, draft)) = &mut self.browsing else {
                    return Pressed::Nothing;
                };
                *at += 1;
                let line = match self.history.get(*at) {
                    Some(line) => line.clone(),
                    None => {
                        let draft = std::mem::take(draft);
                        self.browsing = None;
                        draft
                    }
                };
                self.cursor = line.chars().count();
                self.typing = Some(line);
                Pressed::Changed
            }
            _ if edit(typing, &mut self.cursor, key, held, clipboard, MAX_LINE) => Pressed::Changed,
            _ => Pressed::Nothing,
        }
    }
}

impl Held {
    /// Whether Ctrl makes shortcuts: not with Alt, which is AltGr on
    /// Windows, and types.
    fn shortcuts(&self) -> bool {
        self.control && !self.alt
    }
}

/// Edits one line of `text` with the key pressed, `cursor` a character
/// index within it: typing inserts at the cursor (within `max` bytes),
/// Left and Right move it a character, Home and End (Ctrl+A, Ctrl+E) to
/// either end, Backspace takes the character before it back, Delete the
/// one at it, Ctrl+V (Cmd+V on macOS, Shift+Insert) pastes the clipboard's
/// text there as one line ([`pasted`]). Whether it changed the text or the
/// cursor. Shared by the command line and the text fields
/// (`text_field.rs`), so both edit alike.
pub(crate) fn edit(
    text: &mut String,
    cursor: &mut usize,
    key: &KeyboardInput,
    held: Held,
    clipboard: &mut dyn Clipboard,
    max: usize,
) -> bool {
    let control = held.shortcuts();
    let shortcut = |letter: &str| {
        let Key::Character(c) = &key.logical_key else {
            return false;
        };
        let paste_key = cfg!(target_os = "macos") && held.command && letter == "v";
        (control || paste_key) && c.eq_ignore_ascii_case(letter)
    };
    let at = byte(text, *cursor);
    let length = text.chars().count();
    if shortcut("v") || (key.logical_key == Key::Insert && held.shift) {
        let Some(clip) = clipboard.text() else {
            return false;
        };
        let clip = pasted(&clip, max.saturating_sub(text.len()));
        if clip.is_empty() {
            return false;
        }
        text.insert_str(at, &clip);
        *cursor += clip.chars().count();
        return true;
    }
    if shortcut("a") {
        *cursor = 0;
        return true;
    }
    if shortcut("e") {
        *cursor = length;
        return true;
    }
    match &key.logical_key {
        Key::Backspace if *cursor > 0 => {
            *cursor -= 1;
            text.remove(byte(text, *cursor));
            true
        }
        Key::Delete if *cursor < length => {
            text.remove(at);
            true
        }
        Key::ArrowLeft if *cursor > 0 => {
            *cursor -= 1;
            true
        }
        Key::ArrowRight if *cursor < length => {
            *cursor += 1;
            true
        }
        Key::Home if *cursor > 0 => {
            *cursor = 0;
            true
        }
        Key::End if *cursor < length => {
            *cursor = length;
            true
        }
        Key::Enter
        | Key::Escape
        | Key::Backspace
        | Key::Delete
        | Key::ArrowLeft
        | Key::ArrowRight
        | Key::ArrowUp
        | Key::ArrowDown
        | Key::Home
        | Key::End => false,
        _ if control || held.command => false,
        _ => match typed(key) {
            Some(typed) if text.len() + typed.len() <= max => {
                text.insert_str(at, typed);
                *cursor += typed.chars().count();
                true
            }
            _ => false,
        },
    }
}

/// The byte where character `at` of `text` starts (its length past the
/// last).
pub(crate) fn byte(text: &str, at: usize) -> usize {
    text.char_indices().nth(at).map_or(text.len(), |(at, _)| at)
}

/// Characters a line drops: control characters, and the format characters
/// that would make the line shown differ from the line run (zero-width
/// ones, bidirectional marks, overrides and isolates, invisible operators,
/// line and paragraph separators, the byte order mark).
fn dropped(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
                | '\u{061C}'
                | '\u{2028}'
                | '\u{2029}'
        )
}

/// A paste's `text` as typed: each line break a space (`\r\n` one), other
/// control and format characters ([`dropped`]) dropped, cut at a character
/// within `room` bytes.
pub(crate) fn pasted(text: &str, room: usize) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let c = match c {
            '\r' if chars.peek() == Some(&'\n') => continue,
            '\r' | '\n' => ' ',
            c if dropped(c) => continue,
            c => c,
        };
        if out.len() + c.len_utf8() > room {
            break;
        }
        out.push(c);
    }
    out
}

/// The text a key types, if any: none for keys typing control characters
/// (Ctrl with a letter, Tab, Delete) or format characters ([`dropped`]).
fn typed(key: &KeyboardInput) -> Option<&str> {
    key.text
        .as_deref()
        .filter(|text| !text.is_empty() && !text.chars().any(dropped))
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<CommandLine>()
        // (Bevy's input adds it too, in a window.)
        .add_message::<KeyboardInput>()
        .add_message::<KeyboardFocusLost>()
        .insert_resource(Pasting(Box::new(SystemClipboard::default())))
        .add_systems(Update, keys);
}

/// Takes the keys pressed since the last frame, and runs a line on Enter.
pub(crate) fn keys(
    world: &mut World,
    mut cursor: Local<MessageCursor<KeyboardInput>>,
    mut focus: Local<MessageCursor<KeyboardFocusLost>>,
) {
    if focus
        .read(world.resource::<Messages<KeyboardFocusLost>>())
        .count()
        > 0
    {
        world.resource_mut::<CommandLine>().let_go();
    }
    // A focused field that went takes the focus with it.
    crate::text_field::keep(world);
    let keys: Vec<KeyboardInput> = cursor
        .read(world.resource::<Messages<KeyboardInput>>())
        .cloned()
        .collect();
    let mut changed = false;
    for key in &keys {
        // A focused text field takes the keys (`text_field.rs`), the
        // modifiers followed here still.
        crate::text_field::keep(world);
        if crate::text_field::focused(world).is_some() {
            let held = world.resource_mut::<CommandLine>().track(key);
            world.resource_scope(|world, mut pasting: Mut<Pasting>| {
                crate::text_field::key(world, key, held, &mut *pasting.0);
            });
            continue;
        }
        let pressed = world.resource_scope(|world, mut pasting: Mut<Pasting>| {
            world
                .resource_mut::<CommandLine>()
                .press(key, &mut *pasting.0)
        });
        match pressed {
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

/// Writes the command line's text and cursor as its state is: the text
/// before the cursor, the character at it (a space at the end), inverted,
/// and the rest.
fn show(world: &mut World) {
    let command_line = world.resource::<CommandLine>();
    let (text, block, rest) = match &command_line.typing {
        Some(typing) => {
            let at = byte(typing, command_line.cursor);
            let (before, after) = typing.split_at(at);
            let mut after = after.chars();
            let block = after.next().map_or(" ".to_owned(), String::from);
            (format!(":{before}"), block, after.as_str().to_owned())
        }
        None => (String::new(), String::new(), String::new()),
    };
    let frame = world.resource::<Frame>();
    let (line, cursor, after) = (frame.command_line, frame.cursor, frame.after_cursor);
    if let Some(mut node) = world.get_mut::<Text>(line) {
        node.0 = text;
    }
    for (span, text) in [(cursor, block), (after, rest)] {
        if let Some(mut span) = world.get_mut::<TextSpan>(span) {
            span.0 = text;
        }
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

    /// A clipboard holding `Some` text, or failing.
    struct Given(Option<String>);

    impl Clipboard for Given {
        fn text(&mut self) -> Option<String> {
            self.0.clone()
        }
    }

    trait Press {
        fn press_key(&mut self, key: &KeyboardInput) -> Pressed;
    }

    impl Press for CommandLine {
        fn press_key(&mut self, key: &KeyboardInput) -> Pressed {
            self.press(key, &mut Given(None))
        }
    }

    fn typing(line: &mut CommandLine, text: &str) {
        for c in text.chars() {
            let s = c.to_string();
            line.press_key(&key(Key::Character(s.as_str().into()), Some(&s)));
        }
    }

    fn up(logical_key: Key) -> KeyboardInput {
        KeyboardInput {
            state: ButtonState::Released,
            ..key(logical_key, None)
        }
    }

    /// Ctrl with `letter`, as a window sends it: the control character as
    /// text.
    fn control(line: &mut CommandLine, letter: &str, clipboard: &mut dyn Clipboard) -> Pressed {
        line.press(&key(Key::Control, None), clipboard);
        let text = char::from(letter.as_bytes()[0] - b'a' + 1).to_string();
        let pressed = line.press(&key(Key::Character(letter.into()), Some(&text)), clipboard);
        line.press(&up(Key::Control), clipboard);
        pressed
    }

    /// The line with `|` where the cursor is.
    fn shown(line: &CommandLine) -> String {
        let mut text = line.typing.clone().unwrap_or_default();
        text.insert(byte(&text, line.cursor), '|');
        text
    }

    #[test]
    fn the_cursor_moves_by_characters_and_edits_where_it_is() {
        let mut line = CommandLine::default();
        typing(&mut line, ":aé😀b");
        assert_eq!(shown(&line), "aé😀b|");
        line.press_key(&key(Key::ArrowLeft, None));
        line.press_key(&key(Key::ArrowLeft, None));
        assert_eq!(shown(&line), "aé|😀b");
        typing(&mut line, "ü");
        assert_eq!(shown(&line), "aéü|😀b");
        line.press_key(&key(Key::Delete, Some("\u{7f}")));
        assert_eq!(shown(&line), "aéü|b");
        line.press_key(&key(Key::Backspace, Some("\u{8}")));
        assert_eq!(shown(&line), "aé|b");
        line.press_key(&key(Key::Home, None));
        assert_eq!(shown(&line), "|aéb");
        assert_eq!(line.press_key(&key(Key::ArrowLeft, None)), Pressed::Nothing);
        // Backspace at the start of a line that isn't empty keeps it.
        assert_eq!(line.press_key(&key(Key::Backspace, None)), Pressed::Nothing);
        assert_eq!(shown(&line), "|aéb");
        line.press_key(&key(Key::ArrowRight, None));
        assert_eq!(shown(&line), "a|éb");
        line.press_key(&key(Key::End, None));
        assert_eq!(shown(&line), "aéb|");
        assert_eq!(
            line.press_key(&key(Key::ArrowRight, None)),
            Pressed::Nothing
        );
        assert_eq!(line.press_key(&key(Key::Delete, None)), Pressed::Nothing);
        // Ctrl+A and Ctrl+E as Home and End; Ctrl with other letters types
        // nothing.
        let mut none = Given(None);
        control(&mut line, "a", &mut none);
        assert_eq!(shown(&line), "|aéb");
        control(&mut line, "e", &mut none);
        assert_eq!(shown(&line), "aéb|");
        assert_eq!(control(&mut line, "x", &mut none), Pressed::Nothing);
        assert_eq!(shown(&line), "aéb|");
        // Released, Ctrl no longer makes `a` a shortcut.
        typing(&mut line, "a");
        assert_eq!(shown(&line), "aéba|");
        // Ctrl with Alt is AltGr (Windows), which types.
        line.press_key(&key(Key::Control, None));
        line.press_key(&key(Key::AltGraph, None));
        typing(&mut line, "@");
        assert_eq!(shown(&line), "aéba@|");
        // Focus lost, the releases never come.
        line.let_go();
        typing(&mut line, "e");
        assert_eq!(shown(&line), "aéba@e|");
        // Enter runs the whole line wherever the cursor is.
        line.press_key(&key(Key::Home, None));
        assert_eq!(
            line.press_key(&key(Key::Enter, None)),
            Pressed::Run("aéba@e".into())
        );
        typing(&mut line, ":");
        assert_eq!(shown(&line), "|");
    }

    #[test]
    fn the_history_puts_the_cursor_at_the_end() {
        let mut line = CommandLine::default();
        typing(&mut line, ":get #score");
        line.press_key(&key(Key::Enter, None));
        typing(&mut line, ":dräft");
        line.press_key(&key(Key::Home, None));
        line.press_key(&key(Key::ArrowUp, None));
        assert_eq!(shown(&line), "get #score|");
        line.press_key(&key(Key::Home, None));
        line.press_key(&key(Key::ArrowDown, None));
        assert_eq!(shown(&line), "dräft|");
        line.press_key(&key(Key::Escape, None));
        typing(&mut line, ":");
        assert_eq!(shown(&line), "|");
    }

    #[test]
    fn pasting_inserts_the_clipboards_text_as_one_line() {
        let mut line = CommandLine::default();
        typing(&mut line, ":get ");
        typing(&mut line, "!");
        line.press_key(&key(Key::ArrowLeft, None));
        let mut clipboard = Given(Some("#sc\r\nö\nre\t\u{1b}[2J".into()));
        assert_eq!(control(&mut line, "v", &mut clipboard), Pressed::Changed);
        assert_eq!(shown(&line), "get #sc ö re[2J|!");
        // Shift+Insert too.
        let mut clipboard = Given(Some("x".into()));
        line.press(&key(Key::Shift, None), &mut clipboard);
        line.press(&key(Key::Insert, None), &mut clipboard);
        line.press(&up(Key::Shift), &mut clipboard);
        assert_eq!(shown(&line), "get #sc ö re[2Jx|!");
        // Within the line's cap, cut at a character.
        let used = line.typing.as_ref().map_or(0, String::len);
        let mut clipboard = Given(Some("é".repeat(MAX_LINE)));
        control(&mut line, "v", &mut clipboard);
        let typed = line.typing.clone().unwrap_or_default();
        assert_eq!(typed.len(), MAX_LINE - (MAX_LINE - used) % 2);
        assert!(typed.ends_with("é!"), "{typed}");
        // Full: nothing more goes in.
        let mut clipboard = Given(Some("abc".into()));
        assert_eq!(control(&mut line, "v", &mut clipboard), Pressed::Nothing);
    }

    #[test]
    fn a_clipboard_without_text_pastes_nothing() {
        let mut line = CommandLine::default();
        typing(&mut line, ":ab");
        for text in [None, Some(String::new()), Some("\n".into())] {
            let changed = control(&mut line, "v", &mut Given(text.clone()));
            let want = if text.as_deref() == Some("\n") {
                Pressed::Changed
            } else {
                Pressed::Nothing
            };
            assert_eq!(changed, want, "{text:?}");
        }
        assert_eq!(shown(&line), "ab |");
        // Not typing, a paste doesn't start a line.
        line.press_key(&key(Key::Escape, None));
        control(&mut line, "v", &mut Given(Some("x".into())));
        assert_eq!(line.typing, None);
    }

    #[test]
    fn up_and_down_go_through_the_history_and_back_to_the_draft() {
        let mut line = CommandLine::default();
        for run in ["one", "two"] {
            typing(&mut line, ":");
            typing(&mut line, run);
            assert_eq!(
                line.press_key(&key(Key::Enter, None)),
                Pressed::Run(run.into())
            );
        }
        typing(&mut line, ":dr");
        let up = || key(Key::ArrowUp, None);
        let down = || key(Key::ArrowDown, None);
        line.press_key(&up());
        assert_eq!(line.typing.as_deref(), Some("two"));
        line.press_key(&up());
        assert_eq!(line.typing.as_deref(), Some("one"));
        assert_eq!(line.press_key(&up()), Pressed::Nothing);
        line.press_key(&down());
        assert_eq!(line.typing.as_deref(), Some("two"));
        line.press_key(&down());
        assert_eq!(line.typing.as_deref(), Some("dr"));
        assert_eq!(line.press_key(&down()), Pressed::Nothing);
        // A line run again in a row is remembered once.
        line.typing = Some("two".into());
        line.press_key(&key(Key::Enter, None));
        assert_eq!(line.history, ["one", "two"]);
    }

    #[test]
    fn control_characters_and_long_lines_arent_typed() {
        let mut line = CommandLine::default();
        typing(&mut line, ":");
        line.press_key(&key(Key::Character("c".into()), Some("\u{3}")));
        line.press_key(&key(Key::Tab, Some("\t")));
        assert_eq!(line.typing.as_deref(), Some(""));
        typing(&mut line, &"x".repeat(MAX_LINE + 1));
        assert_eq!(line.typing.as_ref().map(String::len), Some(MAX_LINE));
    }

    #[test]
    fn format_characters_arent_typed_or_pasted() {
        let mut line = CommandLine::default();
        typing(&mut line, ":a");
        for c in ["\u{202E}", "\u{200B}", "\u{061C}", "\u{2028}"] {
            assert_eq!(
                line.press_key(&key(Key::Character(c.into()), Some(c))),
                Pressed::Nothing
            );
        }
        let mut clipboard = Given(Some("b\u{202E}c\u{200B}d".into()));
        control(&mut line, "v", &mut clipboard);
        assert_eq!(shown(&line), "abcd|");
    }

    #[test]
    fn a_cursor_past_the_line_is_clamped() {
        let mut line = CommandLine::default();
        typing(&mut line, ":abc");
        line.typing = Some("x".into());
        assert_eq!(line.press_key(&key(Key::Backspace, None)), Pressed::Changed);
        assert_eq!(shown(&line), "|");
    }

    /// A clipboard on its thread whose first read waits for `release`,
    /// then reads `late`; later reads `next`.
    fn blocking(release: mpsc::Receiver<()>) -> SystemClipboard {
        SystemClipboard::new(Box::new(move || {
            let mut reads = 0;
            Box::new(move || {
                reads += 1;
                if reads == 1 {
                    release.recv().ok();
                    return Ok(Some("late".into()));
                }
                Ok(Some("next".into()))
            })
        }))
    }

    #[test]
    fn a_slow_clipboard_doesnt_hold_the_frame() {
        let (release, released) = mpsc::channel();
        let mut clipboard = blocking(released);
        let mut line = CommandLine::default();
        typing(&mut line, ":a");
        let start = std::time::Instant::now();
        assert_eq!(control(&mut line, "v", &mut clipboard), Pressed::Nothing);
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "{:?}",
            start.elapsed()
        );
        assert_eq!(clipboard.reader().warnings, 1);
        // Busy: ignored at once, no second warning.
        let start = std::time::Instant::now();
        assert_eq!(control(&mut line, "v", &mut clipboard), Pressed::Nothing);
        assert!(start.elapsed() < CLIPBOARD_TIMEOUT);
        assert_eq!(clipboard.reader().warnings, 1);
        release.send(()).unwrap();
        // Once it answers, the late text is dropped and a paste works.
        let mut pasted = false;
        for _ in 0..100 {
            if control(&mut line, "v", &mut clipboard) == Pressed::Changed {
                pasted = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(pasted);
        assert_eq!(shown(&line), "anext|");
    }

    #[test]
    fn a_failing_clipboard_warns_once() {
        let mut clipboard =
            SystemClipboard::new(Box::new(|| Box::new(|| Err("no clipboard".into()))));
        // A loaded machine may time the first read out (one more warning):
        // ask until the error has been seen, then the error never warns again.
        for _ in 0..50 {
            assert_eq!(clipboard.text(), None);
            if clipboard.reader().warned {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(clipboard.reader().warned);
        let warnings = clipboard.reader().warnings;
        assert_eq!(clipboard.text(), None);
        assert_eq!(clipboard.text(), None);
        assert_eq!(clipboard.reader().warnings, warnings);
    }
}
