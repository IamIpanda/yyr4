use enigo::{Button, Key};
use serde::de::value::{Error, StrDeserializer};
use serde::{Deserialize, Deserializer};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Deserialize)]
#[serde(transparent)]
pub struct Config {
    pub bindings: HashMap<String, Binding>,
}

#[derive(Debug, Clone)]
pub struct Binding {
    pub tokens: Vec<Token>,
}

#[derive(Debug, Clone, Copy)]
pub enum Token {
    Key(Key),
    Button(Button),
}

impl<'de> Deserialize<'de> for Binding {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let tokens = text.split('>').map(parse_token).collect::<Result<Vec<_>, _>>().map_err(serde::de::Error::custom)?;
        Ok(Binding { tokens })
    }
}

fn parse_token(token: &str) -> Result<Token, String> {
    let mut characters = token.chars();
    if let (Some(single), None) = (characters.next(), characters.next()) {
        return Ok(Token::Key(Key::Unicode(single)));
    }
    if let Ok(key) = Key::deserialize(StrDeserializer::<Error>::new(token)) {
        return Ok(Token::Key(key));
    }
    if let Ok(button) = Button::deserialize(StrDeserializer::<Error>::new(token)) {
        return Ok(Token::Button(button));
    }
    Err(format!("unknown key \"{token}\""))
}

impl Config {
    pub fn load() -> Result<Self, String> {
        let path = Path::new("config.toml");
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }
}
