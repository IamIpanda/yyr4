#![cfg_attr(windows, windows_subsystem = "windows")]

pub mod config;
pub mod input;
pub mod protocol;
pub mod serial;
pub mod watcher;

use log::{error, info};
use std::time::Duration;

const VID: u16 = 0x1A86;
const PID: u16 = 0x7523;
const BAUD: u32 = 115200;

fn main() {
    #[cfg(windows)]
    env_logger::Builder::from_default_env().target(
        env_logger::Target::Pipe(Box::new(std::fs::File::create(std::env::current_exe().unwrap().with_file_name("YYR4.log")).unwrap()))
    ).init();
    #[cfg(not(windows))]
    env_logger::init();
    let cfg = match config::Config::load() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    info!("loaded config with {} bindings", cfg.bindings.len());

    let mut input = input::Input::new(&cfg);

    loop {
        match watcher::wait_until_available(VID, PID, BAUD) {
            Ok(port) => {
                info!("device connected on {}", port.name().unwrap_or_default());
                run_session(port, &mut input);
                info!("device disconnected");
            }
            Err(e) => {
                error!("device error: {e}");
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

fn run_session(mut port: Box<dyn serialport::SerialPort>, input: &mut input::Input) {
    if let Err(e) = protocol::handshake(&mut port) {
        error!("handshake failed: {e}");
        return;
    }
    info!("device verified");
    let mut parser = protocol::Parser::new();
    loop {
        match serial::read_frame(&mut port) {
            Ok(Some(bytes)) => {
                log::debug!("raw {bytes:02X?}");
                for ev in parser.push(&bytes) {
                    input.handle(ev);
                }
            }
            Ok(None) => {}
            Err(e) => {
                error!("read error: {e}, waiting for device");
                break;
            }
        }
    }
}
