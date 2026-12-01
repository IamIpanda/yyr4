/// Device event frames.
///
/// Every event is exactly 5 bytes, sent back-to-back with no inter-frame gap:
///
///   00  ST   A   B   00
///
///   byte 1 (ST): 0x01 = down/press, 0x00 = up/release
///   byte 2 (A):  button row, or the wheel's row coordinate
///   byte 3 (B):  button column; for wheels it selects the action
///
/// Device layout (confirmed by capture: 12 buttons pressed, then wheels
/// A/B/C/D pushed, then each wheel turned clockwise then counter-clockwise):
///
///   12 buttons at rows 0..2, columns 0..3:
///     (0,0) (0,1) (0,2) (0,3)
///     (1,0) (1,1) (1,2) (1,3)
///     (2,0) (2,1) (2,2) (2,3)
///
///   4 wheels at rows 3..6, each also a push button at column 1:
///     wheel A -> row 3, wheel B -> row 4, wheel C -> row 5, wheel D -> row 6
///     B = 0x02: turned clockwise            (+1)
///     B = 0x00: turned counter-clockwise    (-1)
///     B = 0x01: wheel pushed down (a key, position 12..15)
///
/// A wheel step is a down/up pulse pair; each down pulse is one step. The
/// clockwise = +1 assignment matches the capture; swap the two match arms in
/// parse_frame if clockwise ends up scrolling the "wrong" way.

pub enum Event {
    /// A key went down. `position` is the physical index (0..15 in config).
    KeyDown { position: u8 },
    /// A key went up. `position` is the physical index (0..15 in config).
    KeyUp { position: u8 },
    /// One wheel step. `wheel` is the wheel index (0..3), `dir` = +1/-1.
    Wheel { wheel: u8, dir: i8 },
}

const FRAME_LEN: usize = 5;

/// The 12 buttons in scan order. `BUTTON_MAP[i]` = (A, B); `i` is the position
/// number used by config.toml. Wheel pushes follow at positions 12..15.
pub const BUTTON_MAP: [(u8, u8); 12] = [
    (0, 0),
    (0, 1),
    (0, 2),
    (0, 3),
    (1, 0),
    (1, 1),
    (1, 2),
    (1, 3),
    (2, 0),
    (2, 1),
    (2, 2),
    (2, 3),
];

/// Row coordinate of each wheel; index in this table = wheel index
/// (0 = A, 1 = B, 2 = C, 3 = D).
const WHEEL_ROWS: [u8; 4] = [3, 4, 5, 6];

/// Wheel names, used as keys in config.toml's `[wheels]` table.
pub const WHEEL_NAMES: [&str; 4] = ["A", "B", "C", "D"];

fn button_position(a: u8, b: u8) -> Option<u8> {
    BUTTON_MAP
        .iter()
        .position(|&(r, c)| r == a && c == b)
        .map(|i| i as u8)
}

fn wheel_index(a: u8) -> Option<u8> {
    WHEEL_ROWS.iter().position(|&r| r == a).map(|i| i as u8)
}

/// Position number of a wheel's push button: 12 + wheel index
/// (A=12, B=13, C=14, D=15).
fn push_position(wheel: u8) -> u8 {
    12 + wheel
}

/// Stateful parser: buffers partial frames across reads.
pub struct Parser {
    buf: Vec<u8>,
}

impl Default for Parser {
    fn default() -> Self {
        Self::new()
    }
}

impl Parser {
    pub fn new() -> Self {
        Parser { buf: Vec::new() }
    }

    /// Feed raw bytes read from the port, get back any complete events.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<Event> {
        self.buf.extend_from_slice(chunk);
        let mut events = Vec::new();
        while self.buf.len() >= FRAME_LEN {
            let frame: [u8; FRAME_LEN] = self.buf[..FRAME_LEN].try_into().unwrap();
            if let Some(ev) = self.parse_frame(&frame) {
                events.push(ev);
            }
            self.buf.drain(..FRAME_LEN);
        }
        events
    }

    fn parse_frame(&mut self, f: &[u8]) -> Option<Event> {
        if f[0] != 0x00 || f[4] != 0x00 {
            log::debug!("bad frame: {f:02X?}");
            return None;
        }
        let state = f[1];
        let a = f[2];
        let b = f[3];

        match state {
            0x01 => {
                if let Some(p) = button_position(a, b) {
                    Some(Event::KeyDown { position: p })
                } else if let Some(w) = wheel_index(a) {
                    match b {
                        0x02 => Some(Event::Wheel { wheel: w, dir: 1 }),
                        0x00 => Some(Event::Wheel { wheel: w, dir: -1 }),
                        0x01 => Some(Event::KeyDown {
                            position: push_position(w),
                        }),
                        _ => {
                            log::debug!("unmapped wheel action ({a:02X}, {b:02X})");
                            None
                        }
                    }
                } else {
                    log::debug!("unmapped down at ({a:02X}, {b:02X})");
                    None
                }
            }
            0x00 => {
                if let Some(p) = button_position(a, b) {
                    Some(Event::KeyUp { position: p })
                } else if let Some(w) = wheel_index(a) {
                    if b == 0x01 {
                        Some(Event::KeyUp {
                            position: push_position(w),
                        })
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            other => {
                log::debug!("unknown state {other:02X}");
                None
            }
        }
    }
}

// Authentication: the device stays silent until this challenge/response
// completes, and it runs again on every open of the port.
//
//   seed     = [0x01, rand, rand, rand, rand]
//   seed_str = decimal bytes concatenated  ([1,23,4,5,6] -> "123456")
//   password = sha256(seed_str)[:5]
//
//   write seed -> reply must equal password -> read seed2
//   -> write sha256(decimal(seed2))[:5]
//
// The reply and seed2 may arrive in one chunk; keep leftover bytes.
use sha2::Digest;
use std::io;
use std::time::Duration;

const SEED_LEN: usize = 5;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(1000);

pub fn handshake(port: &mut Box<dyn serialport::SerialPort>) -> io::Result<()> {
    let seed = [
        1u8,
        rand::random(),
        rand::random(),
        rand::random(),
        rand::random(),
    ];
    let expected = password(&seed);
    log::debug!("handshake seed {seed:02X?} expected {expected:02X?}");
    port.write_all(&seed)?;
    let mut buffer = Vec::new();
    let reply = read_exact_within(port, &mut buffer, SEED_LEN, HANDSHAKE_TIMEOUT)?;
    log::debug!("handshake reply {reply:02X?}");
    if reply.as_slice() != expected {
        return Err(io::Error::other("verify code mismatch"));
    }
    let device_seed = read_exact_within(port, &mut buffer, SEED_LEN, HANDSHAKE_TIMEOUT)?;
    log::debug!("handshake device seed {device_seed:02X?}");
    port.write_all(&password(&device_seed))?;
    Ok(())
}

fn password(seed: &[u8]) -> [u8; SEED_LEN] {
    let text: String = seed.iter().map(|byte| byte.to_string()).collect();
    let digest = sha2::Sha256::digest(text.as_bytes());
    let mut password = [0u8; SEED_LEN];
    password.copy_from_slice(&digest[..SEED_LEN]);
    password
}

fn read_exact_within(
    port: &mut Box<dyn serialport::SerialPort>,
    buffer: &mut Vec<u8>,
    len: usize,
    timeout: Duration,
) -> io::Result<Vec<u8>> {
    let deadline = std::time::Instant::now() + timeout;
    let mut buf = [0u8; 64];
    while buffer.len() < len {
        if std::time::Instant::now() >= deadline {
            return Err(io::Error::other(format!(
                "timed out after {} of {len} bytes: {buffer:02X?}",
                buffer.len()
            )));
        }
        match port.read(&mut buf) {
            Ok(n) if n > 0 => buffer.extend_from_slice(&buf[..n]),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
            Err(e) => return Err(e),
        }
    }
    Ok(buffer.drain(..len).collect())
}
