// Result, Option and `?`. A panic traps the mod; the game keeps running.

#[derive(Debug)]
pub enum ConfigError {
    Missing(String),
    Invalid { key: String, value: String },
}

impl core::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ConfigError::Missing(key) => write!(f, "missing key `{key}`"),
            ConfigError::Invalid { key, value } => write!(f, "bad value `{value}` for `{key}`"),
        }
    }
}

fn parse_speed(raw: Option<&str>) -> Result<f32, ConfigError> {
    let raw = raw.ok_or_else(|| ConfigError::Missing("speed".into()))?;
    raw.parse::<f32>().map_err(|_| ConfigError::Invalid {
        key: "speed".into(),
        value: raw.into(),
    })
}

fn double_speed(raw: Option<&str>) -> Result<f32, ConfigError> {
    let speed = parse_speed(raw)?; // early-returns the error
    Ok(speed * 2.0)
}

fn options(values: &[i32]) -> Option<i32> {
    let first = values.first()?;
    let doubled = values.get(1).map(|v| v * 2).unwrap_or(0);
    Some(first + doubled)
}

fn invariant(index: usize, len: usize) {
    if index >= len {
        panic!("index {index} out of bounds for length {len}");
    }
    assert!(len > 0, "empty collection");
}
