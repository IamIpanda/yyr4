use enigo::{Direction, Enigo, Keyboard, Mouse, Settings};

use crate::config::{Binding, Config, Token};
use crate::protocol::{self, Event};

pub struct Input {
    cfg: Config,
    enigo: Enigo,
}

impl Input {
    pub fn new(cfg: &Config) -> Self {
        let enigo = Enigo::new(&Settings::default()).expect("failed to init enigo");
        Input {
            cfg: cfg.clone(),
            enigo,
        }
    }

    pub fn handle(&mut self, ev: Event) {
        match ev {
            Event::Wheel { wheel, dir } => {
                let name = protocol::WHEEL_NAMES[usize::from(wheel)];
                self.fire(&format!("{name}{}", if dir > 0 { '+' } else { '-' }));
            }
            Event::KeyDown { position } => self.fire(&position_name(position)),
            Event::KeyUp { position: _ } => {}
        }
    }

    fn fire(&mut self, name: &str) {
        if let Some(binding) = self.cfg.bindings.get(name) {
            trigger(&mut self.enigo, binding);
        }
    }
}

fn position_name(position: u8) -> String {
    if position < 12 {
        position.to_string()
    } else {
        protocol::WHEEL_NAMES[usize::from(position) - 12].to_string()
    }
}

fn trigger(enigo: &mut Enigo, binding: &Binding) {
    let Some((last, modifiers)) = binding.tokens.split_last() else {
        return;
    };

    for modifier in modifiers {
        stroke(enigo, *modifier, Direction::Press);
    }
    stroke(enigo, *last, Direction::Click);
    for modifier in modifiers.iter().rev() {
        stroke(enigo, *modifier, Direction::Release);
    }
}

fn stroke(enigo: &mut Enigo, token: Token, direction: Direction) {
    let _ = match token {
        Token::Key(key) => enigo.key(key, direction),
        Token::Button(button) => enigo.button(button, direction),
    };
}
