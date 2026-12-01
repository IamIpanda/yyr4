use serialport::{DataBits, FlowControl, Parity, SerialPort, StopBits};
use std::io;
use std::time::Duration;

#[derive(Debug)]
pub enum DeviceError {
    NotFound,
    Io(io::Error),
}

impl std::fmt::Display for DeviceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DeviceError::NotFound => write!(f, "device not found"),
            DeviceError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl From<io::Error> for DeviceError {
    fn from(e: io::Error) -> Self {
        DeviceError::Io(e)
    }
}

/// Find a port whose USB VID/PID matches, then open it.
/// Returns NotFound if the device isn't plugged in right now.
pub fn open_device(vid: u16, pid: u16, baud: u32) -> Result<Box<dyn SerialPort>, DeviceError> {
    for p in serialport::available_ports().map_err(serial_to_io)? {
        if let serialport::SerialPortType::UsbPort(usb) = &p.port_type {
            if usb.vid == vid && usb.pid == pid {
                return open(&p.port_name, baud).map_err(serial_to_io);
            }
        }
    }
    Err(DeviceError::NotFound)
}

fn serial_to_io(e: serialport::Error) -> DeviceError {
    DeviceError::Io(io::Error::other(e))
}

pub fn open(name: &str, baud: u32) -> Result<Box<dyn SerialPort>, serialport::Error> {
    serialport::new(name, baud)
        .data_bits(DataBits::Eight)
        .stop_bits(StopBits::One)
        .parity(Parity::None)
        .flow_control(FlowControl::None)
        .timeout(Duration::from_millis(200))
        .open()
}

/// Read one chunk of raw bytes from the port.
/// Ok(None) = timeout, no data.
pub fn read_frame(port: &mut Box<dyn SerialPort>) -> io::Result<Option<Vec<u8>>> {
    let mut buf = [0u8; 256];
    match port.read(&mut buf) {
        Ok(n) if n > 0 => Ok(Some(buf[..n].to_vec())),
        Ok(_) => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok(None),
        Err(e) => Err(e),
    }
}
