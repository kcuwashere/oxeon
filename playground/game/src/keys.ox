/// A key, for `Keyboard::pressed` and friends.
#[derive(Clone, Copy)]
pub enum Key { A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z, Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Left, Right, Up, Down, Space, Enter, Escape, Shift, Control, Tab, Backspace }

impl Key {
    /// Its bit in `Keyboard`'s fields.
    pub fn bit(self) -> u64 { 1u64 << match self { Key::A => 0, Key::B => 1, Key::C => 2, Key::D => 3, Key::E => 4, Key::F => 5, Key::G => 6, Key::H => 7, Key::I => 8, Key::J => 9, Key::K => 10, Key::L => 11, Key::M => 12, Key::N => 13, Key::O => 14, Key::P => 15, Key::Q => 16, Key::R => 17, Key::S => 18, Key::T => 19, Key::U => 20, Key::V => 21, Key::W => 22, Key::X => 23, Key::Y => 24, Key::Z => 25, Key::Digit0 => 26, Key::Digit1 => 27, Key::Digit2 => 28, Key::Digit3 => 29, Key::Digit4 => 30, Key::Digit5 => 31, Key::Digit6 => 32, Key::Digit7 => 33, Key::Digit8 => 34, Key::Digit9 => 35, Key::Left => 36, Key::Right => 37, Key::Up => 38, Key::Down => 39, Key::Space => 40, Key::Enter => 41, Key::Escape => 42, Key::Shift => 43, Key::Control => 44, Key::Tab => 45, Key::Backspace => 46 } }
}
