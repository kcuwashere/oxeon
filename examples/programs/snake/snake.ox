//! Snake, in a terminal: the arrow keys (or WASD) turn it, `q` quits. It
//! grows when it eats, and the game ends when it hits a wall or itself.
//!
//! In a terminal, keys arrive as they're pressed (raw mode) and the snake
//! moves on its own each tick. With its input from a file or a pipe, each
//! byte is one tick: a key, or `.` to let it go on (how the tests play it).

use std::collections::VecDeque;
use std::io::{self, IsTerminal, Read, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

const WIDTH: i32 = 20;
const HEIGHT: i32 = 10;
const TICK: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Dir {
    Up,
    Down,
    Left,
    Right,
}

impl Dir {
    fn step(self, (x, y): (i32, i32)) -> (i32, i32) {
        match self {
            Dir::Up => (x, y - 1),
            Dir::Down => (x, y + 1),
            Dir::Left => (x - 1, y),
            Dir::Right => (x + 1, y),
        }
    }

    fn opposite(self) -> Dir {
        match self {
            Dir::Up => Dir::Down,
            Dir::Down => Dir::Up,
            Dir::Left => Dir::Right,
            Dir::Right => Dir::Left,
        }
    }
}

/// What a key asks for.
enum Key {
    Turn(Dir),
    Quit,
    Other,
}

/// Reads keys from bytes: letters, and arrows (`ESC [ A` and so on).
struct Keys {
    pending: Vec<u8>,
}

impl Keys {
    fn push(&mut self, byte: u8) -> Option<Key> {
        self.pending.push(byte);
        let key = match self.pending.as_slice() {
            [0x1b] | [0x1b, b'['] => return None,
            [0x1b, b'[', b'A'] | [b'w'] => Key::Turn(Dir::Up),
            [0x1b, b'[', b'B'] | [b's'] => Key::Turn(Dir::Down),
            [0x1b, b'[', b'D'] | [b'a'] => Key::Turn(Dir::Left),
            [0x1b, b'[', b'C'] | [b'd'] => Key::Turn(Dir::Right),
            [b'q'] | [3] => Key::Quit,
            _ => Key::Other,
        };
        self.pending.clear();
        Some(key)
    }
}

struct Game {
    snake: VecDeque<(i32, i32)>,
    dir: Dir,
    food: (i32, i32),
    seed: u32,
    score: u32,
    over: bool,
}

impl Game {
    fn new() -> Game {
        let mut snake = VecDeque::new();
        for x in (3..6).rev() {
            snake.push_back((x, HEIGHT / 2));
        }
        let mut game = Game {
            snake,
            dir: Dir::Right,
            food: (0, 0),
            seed: 7,
            score: 0,
            over: false,
        };
        game.place_food();
        game
    }

    /// The next free square, from a small generator (the same every game,
    /// so a recorded game plays the same).
    fn place_food(&mut self) {
        loop {
            self.seed = self.seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let at = (
                (self.seed >> 8) as i32 % WIDTH,
                (self.seed >> 20) as i32 % HEIGHT,
            );
            if !self.snake.contains(&at) {
                self.food = at;
                return;
            }
        }
    }

    fn turn(&mut self, dir: Dir) {
        if dir != self.dir.opposite() {
            self.dir = dir;
        }
    }

    fn tick(&mut self) {
        let head = self.dir.step(self.snake[0]);
        let (x, y) = head;
        if x < 0 || y < 0 || x >= WIDTH || y >= HEIGHT || self.snake.contains(&head) {
            self.over = true;
            return;
        }
        self.snake.push_front(head);
        if head == self.food {
            self.score += 1;
            self.place_food();
        } else {
            self.snake.pop_back();
        }
    }

    /// The board, a line per row, each ending with `end`.
    fn draw(&self, end: &str) -> String {
        let mut out = format!("score {}{end}", self.score);
        let border = format!("+{}+{end}", "-".repeat(WIDTH as usize));
        out.push_str(&border);
        for y in 0..HEIGHT {
            out.push('|');
            for x in 0..WIDTH {
                let cell = if self.snake[0] == (x, y) {
                    '@'
                } else if self.snake.contains(&(x, y)) {
                    'o'
                } else if self.food == (x, y) {
                    '*'
                } else {
                    ' '
                };
                out.push(cell);
            }
            out.push('|');
            out.push_str(end);
        }
        out.push_str(&border);
        out
    }
}

/// Puts the terminal in raw mode, so keys arrive as they're pressed.
/// (Oxeon has `crossterm` built in; a Rust build reads lines instead.)
#[cfg(oxeon)]
fn raw_mode(on: bool) {
    let _ = if on {
        crossterm::terminal::enable_raw_mode()
    } else {
        crossterm::terminal::disable_raw_mode()
    };
}

#[cfg(not(oxeon))]
fn raw_mode(_on: bool) {}

/// Plays in the terminal: a thread reads keys, and the snake moves each
/// tick whether one came or not.
fn play_live(game: &mut Game) -> io::Result<()> {
    let (keys_in, keys) = mpsc::channel();
    thread::spawn(move || {
        let mut byte = [0u8; 1];
        while let Ok(1) = io::stdin().read(&mut byte) {
            if keys_in.send(byte[0]).is_err() {
                break;
            }
        }
    });
    raw_mode(true);
    let mut out = io::stdout();
    // Hide the cursor and clear the screen.
    write!(out, "\x1b[?25l\x1b[2J")?;
    let mut parser = Keys {
        pending: Vec::new(),
    };
    let mut next = Instant::now() + TICK;
    let mut quit = false;
    while !game.over && !quit {
        write!(out, "\x1b[H{}\r\n", game.draw("\r\n"))?;
        out.flush()?;
        // Keys until the tick is due.
        loop {
            let left = next.saturating_duration_since(Instant::now());
            match keys.recv_timeout(left) {
                Ok(byte) => match parser.push(byte) {
                    Some(Key::Turn(dir)) => game.turn(dir),
                    Some(Key::Quit) => {
                        quit = true;
                        break;
                    }
                    _ => {}
                },
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    quit = true;
                    break;
                }
            }
        }
        game.tick();
        next += TICK;
    }
    write!(out, "\x1b[H{}\r\n\x1b[?25h", game.draw("\r\n"))?;
    out.flush()?;
    raw_mode(false);
    Ok(())
}

/// Plays a recorded game: each byte of `input` is one tick.
fn play_recorded(game: &mut Game, input: &[u8]) {
    let mut parser = Keys {
        pending: Vec::new(),
    };
    let mut ticks = 0;
    for &byte in input {
        match parser.push(byte) {
            None => continue,
            Some(Key::Quit) => break,
            Some(Key::Turn(dir)) => game.turn(dir),
            Some(Key::Other) => {}
        }
        game.tick();
        ticks += 1;
        if game.over {
            break;
        }
    }
    print!("{}", game.draw("\n"));
    println!("{ticks} ticks, length {}", game.snake.len());
}

fn main() -> io::Result<()> {
    let mut game = Game::new();
    if io::stdin().is_terminal() {
        play_live(&mut game)?;
    } else {
        let mut input = Vec::new();
        io::stdin().read_to_end(&mut input)?;
        play_recorded(&mut game, &input);
    }
    if game.over {
        println!("game over: score {}", game.score);
    } else {
        println!("bye: score {}", game.score);
    }
    Ok(())
}
