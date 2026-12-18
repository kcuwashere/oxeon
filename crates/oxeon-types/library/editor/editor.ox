//! The editor's API for its plugins ([docs/editor/API.md]): every call is
//! a JSON message, made with `editor::call`, and every level-0 call has a
//! typed function (`editor::log::list()`, `editor::world::get(..)`).
//! A call is made as the plugin, with the grants the user approved; one
//! that needs a grant the plugin hasn't is refused with `not_granted`.
//! Calls are made from a plugin's systems and observers; elsewhere (its
//! `plugin` function) they're refused with `unavailable`.

#[editor]
fn __editor_call(addr: usize, len: usize) -> u32;
#[editor]
fn __editor_response(addr: usize, len: usize) -> u32;

pub use json::Json;

/// A call's error: `code` is stable, for matching (`not_granted`,
/// `no_session`, ...); `message` is for people.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub code: String,
    pub message: String,
}

/// Makes the call `request` (`{ "call": "log.list" }`): the response's
/// value, or its error.
pub fn call(request: &Json) -> Result<Json, Error> {
    call_text(&request.to_text())
}

/// Makes the call whose JSON message is `request`, as text.
pub fn call_text(request: &str) -> Result<Json, Error> {
    let n = __editor_call(request.as_ptr() as usize, request.len()) as usize;
    let mut buf = vec![0u8; n];
    __editor_response(buf.as_mut_ptr() as usize, n);
    // (`str::from_utf8` checks the bytes in place: far less fuel than
    // `String::from_utf8`.)
    let text = match std::str::from_utf8(&buf) {
        Ok(text) => text,
        Err(_) => return Err(bad_response("isn't UTF-8")),
    };
    let response = match json::parse(text) {
        Ok(response) => response,
        Err(why) => return Err(bad_response(&why)),
    };
    // The value is taken, not cloned: a copy of a long list costs a
    // plugin as much fuel as reading it.
    let fields = match response {
        Json::Object(fields) => fields,
        _ => return Err(bad_response("has neither `ok` nor `error`")),
    };
    for (key, value) in fields {
        if key == "ok" {
            return Ok(value);
        }
        if key == "error" {
            return Err(Error {
                code: value.get("code").and_then(|c| c.as_str()).unwrap_or("").to_string(),
                message: value.get("message").and_then(|m| m.as_str()).unwrap_or("").to_string(),
            });
        }
    }
    Err(bad_response("has neither `ok` nor `error`"))
}

fn bad_response(why: &str) -> Error {
    Error {
        code: "bad_response".to_string(),
        message: format!("the editor's response {}", why),
    }
}

/// A page's fields: `offset` and `limit`.
fn paging(offset: u64, limit: u64) -> Vec<(String, Json)> {
    vec![
        ("offset".to_string(), Json::Number(offset.to_string())),
        ("limit".to_string(), Json::Number(limit.to_string())),
    ]
}

/// A call's message: `{ "call": name, ..fields }`.
fn message(name: &str, mut fields: Vec<(String, Json)>) -> Json {
    fields.insert(0, ("call".to_string(), Json::Str(name.to_string())));
    Json::Object(fields)
}

/// The edit log (API.md, "Editing the world: the edit log", "Replaying
/// the log, one edit at a time", "Keeping edits: the scene file").
pub mod log {
    use super::{Error, Json};

    /// `log.list`: the edit log's first page, `{ entries, truncated }`:
    /// at most 500 entries, oldest first; `truncated` counts the entries
    /// after them ([`list_page`] reads those). Needs `read`.
    pub fn list() -> Result<Json, Error> {
        super::call(&super::message("log.list", Vec::new()))
    }

    /// `log.list` from entry `offset` (from 0, oldest first), at most
    /// `limit` entries (at most 500): `{ entries, truncated }`, `truncated`
    /// counting the entries after them; 0 on the last page. A `limit` of 0
    /// gives no entries, and so the log's length past `offset`. Needs
    /// `read`.
    pub fn list_page(offset: u64, limit: u64) -> Result<Json, Error> {
        super::call(&super::message("log.list", super::paging(offset, limit)))
    }

    /// `log.revert`: writes entry `n`'s old value back; the entry, now
    /// `reverted`. Needs `edit`.
    pub fn revert(n: u32) -> Result<Json, Error> {
        super::call(&super::message("log.revert", vec![number("n", n)]))
    }

    /// `log.revert_all`: reverts every `applied` entry, newest first; the
    /// entries it changed. Needs `edit`.
    pub fn revert_all() -> Result<Json, Error> {
        super::call(&super::message("log.revert_all", Vec::new()))
    }

    /// `log.keep`: writes entry `n` into its session's scene file; the
    /// entry, with `kept: true`. Needs `read` and `scene`.
    pub fn keep(n: u32) -> Result<Json, Error> {
        super::call(&super::message("log.keep", vec![number("n", n)]))
    }

    /// `log.replay`: starts replaying the log's live entries into the game
    /// attached as `session`, all reverted first: the `Replay`, at 0.
    /// Needs `edit`.
    pub fn replay(session: u32) -> Result<Json, Error> {
        super::call(&super::message("log.replay", vec![number("session", session)]))
    }

    /// `log.step`: the replay applies its next edit; the `Replay`. Needs
    /// `edit`.
    pub fn step() -> Result<Json, Error> {
        super::call(&super::message("log.step", Vec::new()))
    }

    /// `log.back`: the replay reverts its current edit; the `Replay`.
    /// Needs `edit`.
    pub fn back() -> Result<Json, Error> {
        super::call(&super::message("log.back", Vec::new()))
    }

    /// `log.replay_state`: the `Replay` running, or `Json::Null` when none
    /// runs. Needs `read`.
    pub fn replay_state() -> Result<Json, Error> {
        super::call(&super::message("log.replay_state", Vec::new()))
    }

    /// `log.replay_end`: ends the replay, leaving the game as it is; the
    /// `Replay` as it ended. Needs `edit`.
    pub fn replay_end() -> Result<Json, Error> {
        super::call(&super::message("log.replay_end", Vec::new()))
    }

    fn number(name: &str, n: u32) -> (String, Json) {
        (name.to_string(), Json::Number(n.to_string()))
    }
}

/// The attached games (API.md, "Sessions").
pub mod session {
    use super::{Error, Json};

    /// `session.list`: every session, oldest first, the lost ones too
    /// (`state` is `"attached"` or `"lost"`). Needs `read`.
    pub fn list() -> Result<Json, Error> {
        super::call(&super::message("session.list", Vec::new()))
    }

    /// `session.attach`: attaches the game whose companion listens on
    /// `address` (`127.0.0.1:15703`), with its editor `token`: the new
    /// `Session`. Needs `sessions`.
    pub fn attach(address: &str, token: &str) -> Result<Json, Error> {
        super::call(&super::message(
            "session.attach",
            vec![
                ("address".to_string(), Json::Str(address.to_string())),
                ("token".to_string(), Json::Str(token.to_string())),
            ],
        ))
    }

    /// `session.detach`: detaches the game attached as `session`. Needs
    /// `sessions`.
    pub fn detach(session: u32) -> Result<(), Error> {
        super::call(&super::message(
            "session.detach",
            vec![("session".to_string(), Json::Number(session.to_string()))],
        ))?;
        Ok(())
    }

    /// `session.scene`: names `path` (a `.scn.ron` or `.scn` file) the
    /// scene file of the game attached as `session`, where `log.keep` and
    /// `scene.move` write: the `Session`. Needs `scene`.
    pub fn scene(session: u32, path: &str) -> Result<Json, Error> {
        super::call(&super::message(
            "session.scene",
            vec![
                ("session".to_string(), Json::Number(session.to_string())),
                ("path".to_string(), Json::Str(path.to_string())),
            ],
        ))
    }

    /// `session.timing`: the game's time per frame, `{ frames, frame_us,
    /// remote_us, frame_total_us, remote_total_us }`. Needs `read`.
    pub fn timing(session: u32) -> Result<Json, Error> {
        super::call(&super::message(
            "session.timing",
            vec![("session".to_string(), Json::Number(session.to_string()))],
        ))
    }
}

/// The attached games' worlds (API.md, "Reading an entity", "Listing
/// entities").
pub mod world {
    use super::{Error, Json};

    /// `world.entities`: the first page of the entities of the game
    /// attached as `session`, `{ rows, truncated }`: `rows` by index, each
    /// with its `entity`, `display` and, when it has them, its stable
    /// `id`, `name` and `parent`, at most 500 of them; `truncated` counts
    /// the entities after them ([`entities_page`] reads those). Needs
    /// `read`.
    pub fn entities(session: u32) -> Result<Json, Error> {
        super::call(&super::message(
            "world.entities",
            vec![("session".to_string(), Json::Number(session.to_string()))],
        ))
    }

    /// `world.entities` from row `offset` (from 0, by index), at most
    /// `limit` rows (at most 500): `{ rows, truncated }`, `truncated`
    /// counting the entities after them; 0 on the last page. The editor
    /// reads at most 10,000 of a game's entities; those past them are
    /// only counted. Needs `read`.
    pub fn entities_page(session: u32, offset: u64, limit: u64) -> Result<Json, Error> {
        let mut fields = vec![("session".to_string(), Json::Number(session.to_string()))];
        fields.extend(super::paging(offset, limit));
        super::call(&super::message("world.entities", fields))
    }

    /// `world.get`: every component of `entity` (`Entity::to_bits`, as
    /// BRP gives it) in the game attached as `session`: `{ entity,
    /// display, id?, components, skipped }`, `components` by full type
    /// path, `skipped` those that couldn't be read, with why. Needs `read`.
    pub fn get(session: u32, entity: u64) -> Result<Json, Error> {
        let entity = Json::Object(vec![("entity".to_string(), Json::Number(entity.to_string()))]);
        super::call(&super::message(
            "world.get",
            vec![
                ("session".to_string(), Json::Number(session.to_string())),
                ("entity".to_string(), entity),
            ],
        ))
    }

    /// `world.set`: writes `value` into `component` (a full type path) of
    /// `entity` in the game attached as `session`, the whole value or its
    /// `field` (`translation.1`), and records it in the edit log, where
    /// `log.revert` undoes it: the log's entry. Needs `edit`.
    pub fn set(
        session: u32,
        entity: u64,
        component: &str,
        field: Option<&str>,
        value: Json,
    ) -> Result<Json, Error> {
        let entity = Json::Object(vec![("entity".to_string(), Json::Number(entity.to_string()))]);
        let mut fields = vec![
            ("session".to_string(), Json::Number(session.to_string())),
            ("entity".to_string(), entity),
            ("component".to_string(), Json::Str(component.to_string())),
        ];
        if let Some(field) = field {
            fields.push(("field".to_string(), Json::Str(field.to_string())));
        }
        fields.push(("value".to_string(), value));
        super::call(&super::message("world.set", fields))
    }

    /// `world.spawn`: spawns an entity in the game attached as `session`
    /// with `components`, an object of full type paths to values in the
    /// JSON `world.get` reads them in, and records the spawn in the edit
    /// log, where `log.revert` despawns it: the entity, as
    /// `Entity::to_bits` (an entity of the game's, not the editor's).
    /// Refused (`bad_argument`, nothing spawned): no components, a stable
    /// id, `Children`, or a component the game can't make. Needs `edit`.
    pub fn spawn(session: u32, components: Json) -> Result<u64, Error> {
        let entry = super::call(&super::message(
            "world.spawn",
            vec![
                ("session".to_string(), Json::Number(session.to_string())),
                ("components".to_string(), components),
            ],
        ))?;
        Ok(entry.get("entity").and_then(|e| e.as_u64()).unwrap_or(0))
    }

    /// `world.get_resource`: the resource `resource` (a full type path) of
    /// the game attached as `session`, `{ resource, value }`. Needs `read`.
    pub fn get_resource(session: u32, resource: &str) -> Result<Json, Error> {
        super::call(&super::message(
            "world.get_resource",
            vec![
                ("session".to_string(), Json::Number(session.to_string())),
                ("resource".to_string(), Json::Str(resource.to_string())),
            ],
        ))
    }

    /// `world.set` of a resource: writes `value` into `resource` (a full
    /// type path) of the game attached as `session`, the whole value or
    /// its `field`, and records it in the edit log: the log's entry.
    /// Needs `edit`.
    pub fn set_resource(
        session: u32,
        resource: &str,
        field: Option<&str>,
        value: Json,
    ) -> Result<Json, Error> {
        let mut fields = vec![
            ("session".to_string(), Json::Number(session.to_string())),
            ("resource".to_string(), Json::Str(resource.to_string())),
        ];
        if let Some(field) = field {
            fields.push(("field".to_string(), Json::Str(field.to_string())));
        }
        fields.push(("value".to_string(), value));
        super::call(&super::message("world.set", fields))
    }
}

/// The scene file (API.md, "Moving an entity into the scene file").
pub mod scene {
    use super::{Error, Json};

    /// `scene.move`: writes `entity` (`Entity::to_bits`) of the game
    /// attached as `session` into its scene file, under the stable `id`
    /// (or the one the game gave it): `{ session, entity, id, number,
    /// components, left }`. Needs `edit` and `scene`. (`move` is Rust's
    /// keyword, hence the name.)
    pub fn move_entity(session: u32, entity: u64, id: Option<&str>) -> Result<Json, Error> {
        let entity = Json::Object(vec![("entity".to_string(), Json::Number(entity.to_string()))]);
        let mut fields = vec![
            ("session".to_string(), Json::Number(session.to_string())),
            ("entity".to_string(), entity),
        ];
        if let Some(id) = id {
            fields.push(("id".to_string(), Json::Str(id.to_string())));
        }
        super::call(&super::message("scene.move", fields))
    }
}

/// The selection (API.md, "The selection"): entities of one session the
/// user works on, which panels follow; `SelectionChanged` says it changed.
pub mod selection {
    use super::{Error, Json};

    /// `selection.get`: `{ session, entities, truncated }`, `entities` as
    /// `Entity::to_bits`, the first being the one a panel showing one
    /// entity shows, at most 500 of them; `truncated` counts the selected
    /// entities after them ([`get_page`] reads those); `{ entities: [],
    /// truncated: 0 }` when nothing is selected. Needs `read`.
    pub fn get() -> Result<Json, Error> {
        super::call(&super::message("selection.get", Vec::new()))
    }

    /// `selection.get` from entity `offset` (from 0), at most `limit` of
    /// them (at most 500), `truncated` counting those after them. Needs
    /// `read`.
    pub fn get_page(offset: u64, limit: u64) -> Result<Json, Error> {
        super::call(&super::message("selection.get", super::paging(offset, limit)))
    }

    /// `selection.set`: `entities` (as `world.entities`' rows give them)
    /// of the game attached as `session` become the selection; none
    /// selects nothing; the answer is `selection.get`'s. Needs `read`; refused in an observer of the
    /// editor's events (`in_event`) when it would change the selection.
    pub fn set(session: u32, entities: Vec<u64>) -> Result<Json, Error> {
        let mut list = Vec::new();
        for entity in entities {
            list.push(Json::Number(entity.to_string()));
        }
        super::call(&super::message(
            "selection.set",
            vec![
                ("session".to_string(), Json::Number(session.to_string())),
                ("entities".to_string(), Json::Array(list)),
            ],
        ))
    }
}

/// Commands (API.md, "Commands and the command line"): a plugin's own,
/// registered with a handler, a public function of the plugin taking
/// nothing and returning nothing, which reads its arguments with `args`
/// and gives its value with `reply` (or `fail`). It runs as the plugin,
/// from the command line and from other plugins' `run`.
pub mod command {
    use super::{Error, Json};

    /// A command's argument: its name and kind (`"string"`, `"integer"`,
    /// `"entity"` or `"session"`).
    #[derive(Debug, Clone, PartialEq)]
    pub struct Arg {
        pub name: String,
        pub kind: String,
        pub optional: bool,
        pub many: bool,
    }

    impl Arg {
        pub fn new(name: &str, kind: &str) -> Arg {
            Arg {
                name: name.to_string(),
                kind: kind.to_string(),
                optional: false,
                many: false,
            }
        }

        /// It may be left out (optional ones come last).
        pub fn optional(self) -> Arg {
            Arg {
                optional: true,
                ..self
            }
        }

        /// It takes the rest of the line (only the last one).
        pub fn many(self) -> Arg {
            Arg { many: true, ..self }
        }

        fn to_json(&self) -> Json {
            Json::Object(vec![
                ("name".to_string(), Json::Str(self.name.clone())),
                ("kind".to_string(), Json::Str(self.kind.clone())),
                ("optional".to_string(), Json::Bool(self.optional)),
                ("many".to_string(), Json::Bool(self.many)),
            ])
        }
    }

    /// `command.register`: the command `name` (in the plugin's namespace:
    /// `greet` is `<package>.greet`), run by the plugin's function named
    /// `handler`. A name the plugin registered already is replaced.
    pub fn register(name: &str, summary: &str, args: Vec<Arg>, handler: &str) -> Result<(), Error> {
        let mut specs = Vec::new();
        for arg in args.iter() {
            specs.push(arg.to_json());
        }
        let spec = Json::Object(vec![
            ("name".to_string(), Json::Str(name.to_string())),
            ("summary".to_string(), Json::Str(summary.to_string())),
            ("args".to_string(), Json::Array(specs)),
        ]);
        super::call(&super::message(
            "command.register",
            vec![
                ("spec".to_string(), spec),
                ("handler".to_string(), Json::Str(handler.to_string())),
            ],
        ))?;
        Ok(())
    }

    /// `command.args`: in a handler, its command's arguments, an array
    /// (an optional one left out isn't there; a `many` one is an array).
    pub fn args() -> Result<Json, Error> {
        super::call(&super::message("command.args", Vec::new()))
    }

    /// `command.reply`: in a handler, its command's value (the last one
    /// given; `null` without one).
    pub fn reply(value: Json) -> Result<(), Error> {
        super::call(&super::message(
            "command.reply",
            vec![("value".to_string(), value)],
        ))?;
        Ok(())
    }

    /// `command.reply` with an error: in a handler, its command fails with
    /// `code` and `message`.
    pub fn fail(code: &str, message: &str) -> Result<(), Error> {
        let error = Json::Object(vec![
            ("code".to_string(), Json::Str(code.to_string())),
            ("message".to_string(), Json::Str(message.to_string())),
        ]);
        super::call(&super::message(
            "command.reply",
            vec![("error".to_string(), error)],
        ))?;
        Ok(())
    }

    /// `command.run`: runs a command line (`"get 12v0 Transform"`), as the
    /// command line would, with this plugin's grants.
    pub fn run(line: &str) -> Result<Json, Error> {
        super::call(&super::message(
            "command.run",
            vec![("line".to_string(), Json::Str(line.to_string()))],
        ))
    }

    /// `command.list`: every command's spec, sorted by name.
    pub fn list() -> Result<Json, Error> {
        super::call(&super::message("command.list", Vec::new()))
    }
}

/// The editor's UI (API.md, "UI"): a panel is a node the editor keeps in
/// a dock for the plugin; the plugin builds its own UI under it, with Bevy
/// UI (`commands.entity(panel.entity).with_children(..)`, or `ChildOf`).
/// The editor's own nodes, and other plugins' panels, are out of reach.
pub mod ui {
    use super::{Error, Json};
    use bevy::prelude::Entity;

    /// A panel: `entity` is the node to put the plugin's own under.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Panel {
        pub name: String,
        pub title: String,
        /// `left`, `right` or `bottom`.
        pub dock: String,
        pub entity: Entity,
        pub shown: bool,
    }

    fn panel_of(value: &Json) -> Panel {
        let text = |name: &str| value.get(name).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let bits = value.get("entity").and_then(|v| v.as_u64()).unwrap_or(0);
        Panel {
            name: text("name"),
            title: text("title"),
            dock: text("dock"),
            entity: Entity::try_from_bits(bits).unwrap_or(Entity::PLACEHOLDER),
            shown: value.get("shown").and_then(|v| v.as_bool()).unwrap_or(false),
        }
    }

    /// `ui.panel`: a panel named `name` (in the plugin's namespace:
    /// `log` is `<package>.log`) with `title`, in `dock` (`left`, `right`
    /// or `bottom`). One the plugin made already is made again, empty.
    pub fn panel(name: &str, title: &str, dock: &str) -> Result<Panel, Error> {
        let value = super::call(&super::message(
            "ui.panel",
            vec![
                ("name".to_string(), Json::Str(name.to_string())),
                ("title".to_string(), Json::Str(title.to_string())),
                ("dock".to_string(), Json::Str(dock.to_string())),
            ],
        ))?;
        Ok(panel_of(&value))
    }

    /// `ui.close`: the plugin's panel `name` goes, with what's in it.
    pub fn close(name: &str) -> Result<(), Error> {
        super::call(&super::message(
            "ui.close",
            vec![("name".to_string(), Json::Str(name.to_string()))],
        ))?;
        Ok(())
    }

    /// `ui.panels`: every panel, by name.
    pub fn panels() -> Result<Vec<Panel>, Error> {
        let value = super::call(&super::message("ui.panels", Vec::new()))?;
        let mut panels = Vec::new();
        let mut i = 0;
        while i < value.len() {
            if let Some(p) = value.at(i) {
                panels.push(panel_of(p));
            }
            i += 1;
        }
        Ok(panels)
    }
}

/// Themes. A plugin reads the current one as `Res<editor::Theme>`; these
/// define and choose them.
pub mod theme {
    use super::{Error, Json};

    /// `theme.define`: the theme `name` (in the plugin's namespace: `dark`
    /// is `<package>.dark`) with `tokens`, an object of every token
    /// (`surface`: `"#rrggbb"`, ..., `space`: four sizes, ...). Refused
    /// with `low_contrast` if a checked pair is under 4.5:1. One the plugin
    /// defined already is replaced.
    pub fn define(name: &str, tokens: Json) -> Result<(), Error> {
        super::call(&super::message(
            "theme.define",
            vec![
                ("name".to_string(), Json::Str(name.to_string())),
                ("tokens".to_string(), tokens),
            ],
        ))?;
        Ok(())
    }

    /// `theme.set`: `name` becomes the current theme.
    pub fn set(name: &str) -> Result<(), Error> {
        super::call(&super::message(
            "theme.set",
            vec![("name".to_string(), Json::Str(name.to_string()))],
        ))?;
        Ok(())
    }

    /// `theme.get`: the current theme, `{ name, tokens }`.
    pub fn get() -> Result<Json, Error> {
        super::call(&super::message("theme.get", Vec::new()))
    }

    /// `theme.list`: the themes' names, sorted.
    pub fn list() -> Result<Vec<String>, Error> {
        let value = super::call(&super::message("theme.list", Vec::new()))?;
        let mut names = Vec::new();
        let mut i = 0;
        while i < value.len() {
            if let Some(name) = value.at(i).and_then(|v| v.as_str()) {
                names.push(name.to_string());
            }
            i += 1;
        }
        Ok(names)
    }
}

/// JSON values, as the editor's messages carry them: a number keeps its
/// text, so an entity's 64 bits or a value from the game reads back as
/// written.
pub mod json {
    #[derive(Debug, Clone, PartialEq)]
    pub enum Json {
        Null,
        Bool(bool),
        /// A number as written (`42`, `-1.5e3`).
        Number(String),
        Str(String),
        Array(Vec<Json>),
        /// Fields in order.
        Object(Vec<(String, Json)>),
    }

    impl Json {
        /// An object's field `name`.
        pub fn get(&self, name: &str) -> Option<&Json> {
            match self {
                Json::Object(fields) => {
                    for (key, value) in fields {
                        if key == name {
                            return Some(value);
                        }
                    }
                    None
                }
                _ => None,
            }
        }

        /// An array's element `i`.
        pub fn at(&self, i: usize) -> Option<&Json> {
            match self {
                Json::Array(items) => items.get(i),
                _ => None,
            }
        }

        /// An array's length, an object's field count; 0 for the rest.
        pub fn len(&self) -> usize {
            match self {
                Json::Array(items) => items.len(),
                Json::Object(fields) => fields.len(),
                _ => 0,
            }
        }

        pub fn is_null(&self) -> bool {
            match self {
                Json::Null => true,
                _ => false,
            }
        }

        pub fn as_str(&self) -> Option<&str> {
            match self {
                Json::Str(s) => Some(s.as_str()),
                _ => None,
            }
        }

        pub fn as_bool(&self) -> Option<bool> {
            match self {
                Json::Bool(b) => Some(*b),
                _ => None,
            }
        }

        pub fn as_u64(&self) -> Option<u64> {
            match self {
                Json::Number(n) => n.parse::<u64>().ok(),
                _ => None,
            }
        }

        pub fn as_i64(&self) -> Option<i64> {
            match self {
                Json::Number(n) => n.parse::<i64>().ok(),
                _ => None,
            }
        }

        pub fn as_f64(&self) -> Option<f64> {
            match self {
                Json::Number(n) => n.parse::<f64>().ok(),
                _ => None,
            }
        }

        /// The value as JSON text, without spaces.
        pub fn to_text(&self) -> String {
            let mut out = String::new();
            write(self, &mut out);
            out
        }
    }

    fn write(value: &Json, out: &mut String) {
        match value {
            Json::Null => out.push_str("null"),
            Json::Bool(true) => out.push_str("true"),
            Json::Bool(false) => out.push_str("false"),
            Json::Number(n) => out.push_str(n),
            Json::Str(s) => write_str(s, out),
            Json::Array(items) => {
                out.push('[');
                let mut first = true;
                for item in items {
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    write(item, out);
                }
                out.push(']');
            }
            Json::Object(fields) => {
                out.push('{');
                let mut first = true;
                for (key, item) in fields {
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    write_str(key, out);
                    out.push(':');
                    write(item, out);
                }
                out.push('}');
            }
        }
    }

    fn write_str(s: &str, out: &mut String) {
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
    }

    /// How deep arrays and objects may nest in text `parse` reads.
    pub const MAX_DEPTH: usize = 128;

    /// The JSON value `text` holds, or why it doesn't.
    pub fn parse(text: &str) -> Result<Json, String> {
        let mut p = Parser { text, bytes: text.as_bytes(), len: text.len(), at: 0 };
        let value = p.value(0)?;
        p.space();
        if p.at != p.len {
            return Err(p.error("text after the value"));
        }
        Ok(value)
    }

    // The parser is written for fuel: a plugin pays for each instruction,
    // so the loops over bytes index `bytes` in place (no `Option` per
    // byte), text between quotes and escapes is copied as one slice of
    // `text` (always on a character boundary: quotes and backslashes are
    // ASCII), and numbers are checked against JSON's grammar by hand.
    struct Parser<'a> {
        text: &'a str,
        bytes: &'a [u8],
        len: usize,
        at: usize,
    }

    impl<'a> Parser<'a> {
        fn error(&self, what: &str) -> String {
            format!("{} at byte {}", what, self.at)
        }

        /// The byte at `at`, or 0 at the end (no JSON value or separator
        /// starts with 0, and strings check the end themselves).
        fn byte(&self) -> u8 {
            if self.at < self.len {
                self.bytes[self.at]
            } else {
                0
            }
        }

        fn space(&mut self) {
            self.next();
        }

        /// Skips spaces; the byte after them (not skipped), or 0 at the
        /// end. (One call where `space` then `byte` would be two.)
        fn next(&mut self) -> u8 {
            let bytes = self.bytes;
            let mut at = self.at;
            while at < self.len {
                let b = bytes[at];
                if b != b' ' && b != b'\n' && b != b'\r' && b != b'\t' {
                    self.at = at;
                    return b;
                }
                at += 1;
            }
            self.at = at;
            0
        }

        fn word(&mut self, word: &str, value: Json) -> Result<Json, String> {
            let end = self.at + word.len();
            if end <= self.len && &self.bytes[self.at..end] == word.as_bytes() {
                self.at = end;
                Ok(value)
            } else {
                Err(self.error("not a JSON value"))
            }
        }

        fn value(&mut self, depth: usize) -> Result<Json, String> {
            if depth > MAX_DEPTH {
                return Err(self.error("arrays and objects nested too deep"));
            }
            let b = self.next();
            if b == b'"' {
                return Ok(Json::Str(self.string()?));
            }
            if b == b'-' || (b >= b'0' && b <= b'9') {
                return self.number();
            }
            if b == b'{' {
                return self.object(depth);
            }
            if b == b'[' {
                return self.array(depth);
            }
            if b == b'n' {
                return self.word("null", Json::Null);
            }
            if b == b't' {
                return self.word("true", Json::Bool(true));
            }
            if b == b'f' {
                return self.word("false", Json::Bool(false));
            }
            if self.at >= self.len {
                return Err(self.error("the text ends before a value"));
            }
            Err(self.error("not a JSON value"))
        }

        fn array(&mut self, depth: usize) -> Result<Json, String> {
            // (At `[`.)
            self.at += 1;
            let mut items = Vec::new();
            if self.next() == b']' {
                self.at += 1;
                return Ok(Json::Array(items));
            }
            loop {
                items.push(self.value(depth + 1)?);
                let b = self.next();
                self.at += 1;
                if b == b']' {
                    return Ok(Json::Array(items));
                }
                if b != b',' {
                    self.at -= 1;
                    return Err(self.error("expected `,` or `]`"));
                }
            }
        }

        fn object(&mut self, depth: usize) -> Result<Json, String> {
            // (At `{`.)
            self.at += 1;
            let mut fields = Vec::new();
            if self.next() == b'}' {
                self.at += 1;
                return Ok(Json::Object(fields));
            }
            loop {
                if self.next() != b'"' {
                    return Err(self.error("expected a field's name"));
                }
                let key = self.string()?;
                if self.next() != b':' {
                    return Err(self.error("expected `:`"));
                }
                self.at += 1;
                let value = self.value(depth + 1)?;
                fields.push((key, value));
                let b = self.next();
                self.at += 1;
                if b == b'}' {
                    return Ok(Json::Object(fields));
                }
                if b != b',' {
                    self.at -= 1;
                    return Err(self.error("expected `,` or `}`"));
                }
            }
        }

        /// The digits from `at` on: where they end.
        fn digits(&self, mut at: usize) -> usize {
            let bytes = self.bytes;
            while at < self.len {
                let b = bytes[at];
                if b < b'0' || b > b'9' {
                    break;
                }
                at += 1;
            }
            at
        }

        fn number(&mut self) -> Result<Json, String> {
            // JSON's grammar: `-`, then `0` or digits not starting with
            // `0`, then `.` and digits, then `e` or `E`, a sign and digits.
            let bytes = self.bytes;
            let start = self.at;
            let mut at = start;
            if bytes[at] == b'-' {
                at += 1;
            }
            let int = at;
            at = self.digits(at);
            let mut ok = at > int && (bytes[int] != b'0' || at == int + 1);
            if ok && at < self.len && bytes[at] == b'.' {
                let frac = at + 1;
                at = self.digits(frac);
                ok = at > frac;
            }
            if ok && at < self.len && (bytes[at] == b'e' || bytes[at] == b'E') {
                at += 1;
                if at < self.len && (bytes[at] == b'+' || bytes[at] == b'-') {
                    at += 1;
                }
                let exp = at;
                at = self.digits(exp);
                ok = at > exp;
            }
            self.at = at;
            if !ok {
                return Err(self.error("not a number"));
            }
            Ok(Json::Number(String::from(&self.text[start..at])))
        }

        fn hex4(&mut self) -> Result<u32, String> {
            let mut n: u32 = 0;
            for _ in 0..4 {
                if self.at >= self.len {
                    return Err(self.error("a `\\u` escape cut short"));
                }
                let b = self.bytes[self.at];
                let d = if b >= b'0' && b <= b'9' {
                    b - b'0'
                } else if b >= b'a' && b <= b'f' {
                    b - b'a' + 10
                } else if b >= b'A' && b <= b'F' {
                    b - b'A' + 10
                } else {
                    return Err(self.error("a `\\u` escape with a digit that isn't hex"));
                };
                n = n * 16 + d as u32;
                self.at += 1;
            }
            Ok(n)
        }

        fn string(&mut self) -> Result<String, String> {
            // (At the opening quote.) The text up to the next quote or
            // backslash is copied as one slice.
            let bytes = self.bytes;
            let mut at = self.at + 1;
            let mut run = at;
            let mut out = String::new();
            loop {
                while at < self.len {
                    let b = bytes[at];
                    if b == b'"' || b == b'\\' {
                        break;
                    }
                    at += 1;
                }
                if at >= self.len {
                    self.at = at;
                    return Err(self.error("a string without its closing quote"));
                }
                let piece = &self.text[run..at];
                if bytes[at] == b'"' {
                    self.at = at + 1;
                    if out.is_empty() {
                        return Ok(String::from(piece));
                    }
                    out.push_str(piece);
                    return Ok(out);
                }
                out.push_str(piece);
                self.at = at + 1;
                out.push(self.escape()?);
                at = self.at;
                run = at;
            }
        }

        /// The character an escape stands for (after its backslash).
        fn escape(&mut self) -> Result<char, String> {
            if self.at >= self.len {
                return Err(self.error("an escape cut short"));
            }
            let e = self.bytes[self.at];
            self.at += 1;
            let c = match e {
                b'"' => '"',
                b'\\' => '\\',
                b'/' => '/',
                b'b' => '\u{8}',
                b'f' => '\u{c}',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                b'u' => {
                    let mut n = self.hex4()?;
                    // A surrogate pair: two escapes for one character.
                    if n >= 0xd800 && n < 0xdc00 && self.byte() == b'\\' {
                        self.at += 1;
                        if self.byte() != b'u' {
                            return Err(self.error("half a surrogate pair"));
                        }
                        self.at += 1;
                        let low = self.hex4()?;
                        if low < 0xdc00 || low >= 0xe000 {
                            return Err(self.error("half a surrogate pair"));
                        }
                        n = 0x10000 + ((n - 0xd800) << 10) + (low - 0xdc00);
                    }
                    match char::from_u32(n) {
                        Some(c) => c,
                        None => return Err(self.error("a `\\u` escape that isn't a character")),
                    }
                }
                _ => return Err(self.error("an unknown escape")),
            };
            Ok(c)
        }
    }
}

// The editor app's own names, which its bindings declare (the app's
// resources and events, `bindings.gen.ox` for `oxeon check` and the
// language server), re-exported here as `editor::`.

/// The current theme, a resource of the editor's world: a plugin's system
/// takes `Res<editor::Theme>` and styles its nodes with its tokens
/// (`BackgroundColor(theme.surface)`), never colours or sizes of its own.
pub use Theme;

/// The core's events, for a plugin's observers (`fn on_edit(e:
/// On<editor::EditApplied>)`): ids only, read with a call. Observing one
/// needs `read`, but `ThemeChanged` (read `Res<editor::Theme>`) none.
/// (They're the editor's, given as a game gives its events.)
pub use {EditApplied, EditReverted, EventsDropped, SelectionChanged, SessionAttached, SessionDetached, SessionLost, ThemeChanged};

/// A text field, a component for a node of the plugin's panel: the user
/// clicks it and types, the editor edits it (the keys never reach the
/// plugin), and Enter writes `value` and triggers `TextSubmitted` for the
/// field's entity; Escape drops what was typed. `focused` is the editor's
/// to set: whether the keys go to the field now.
pub use TextField;

impl TextField {
    /// A field holding `value`.
    pub fn new(value: &str) -> TextField {
        TextField { value: value.to_string(), focused: false }
    }
}

/// Enter in a `TextField`: `entity` is the field, whose `value` holds what
/// was typed (read it with the plugin's own query). Needs no grant.
pub use TextSubmitted;
