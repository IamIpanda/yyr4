use crate::serial;
use crate::serial::DeviceError;

#[cfg(not(any(windows, target_os = "macos")))]
compile_error!("YYR4 only supports Windows and macOS; this platform is not implemented yet.");

/// Block until the device (VID/PID) is available and open it.
#[cfg(windows)]
pub use windows_impl::wait_until_available;

/// Block until the device (VID/PID) is available and open it.
#[cfg(target_os = "macos")]
pub use macos_impl::wait_until_available;

/// Windows implementation using RegisterDeviceNotification (DBT_DEVICEARRIVAL).
/// Event-driven via WM_DEVICECHANGE, no polling.
#[cfg(windows)]
mod windows_impl {
    use super::*;
    use std::time::Duration;
    use windows::Win32::Foundation::{
        CloseHandle, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM,
    };
    use windows::Win32::System::Ioctl::GUID_DEVINTERFACE_COMPORT;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
    use windows::Win32::UI::WindowsAndMessaging::*;

    extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == WM_DEVICECHANGE {
            let event = wparam.0 as u32;
            if event == DBT_DEVICEARRIVAL || event == DBT_DEVICEREMOVECOMPLETE {
                unsafe {
                    if let Ok(ev) = CreateEventW(
                        None,
                        false,
                        false,
                        windows::core::w!("YYR4DeviceArrivalEvent"),
                    ) {
                        let _ = SetEvent(ev);
                        let _ = CloseHandle(ev);
                    }
                }
            }
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub fn wait_until_available(
        vid: u16,
        pid: u16,
        baud: u32,
    ) -> Result<Box<dyn serialport::SerialPort>, DeviceError> {
        // Already connected? Take it immediately.
        match serial::open_device(vid, pid, baud) {
            Ok(p) => return Ok(p),
            Err(DeviceError::NotFound) => {}
            Err(e) => return Err(e),
        }

        unsafe {
            let event = CreateEventW(
                None,
                false,
                false,
                windows::core::w!("YYR4DeviceArrivalEvent"),
            )
            .expect("failed to create event");

            let class = WNDCLASSW {
                hInstance: GetModuleHandleW(None).unwrap().into(),
                lpszClassName: windows::core::w!("YYR4DeviceWatcher"),
                lpfnWndProc: Some(wnd_proc),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                let _ = CloseHandle(event);
                return Err(DeviceError::Io(std::io::Error::other(
                    "RegisterClassW failed",
                )));
            }

            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                windows::core::w!("YYR4DeviceWatcher"),
                windows::core::w!(""),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                None,
                None,
                class.hInstance,
                None,
            )
            .expect("failed to create window");

            let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
                dbcc_size: std::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
                dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
                dbcc_classguid: GUID_DEVINTERFACE_COMPORT,
                ..Default::default()
            };

            let hdev = match RegisterDeviceNotificationW(
                HANDLE(hwnd.0),
                &filter as *const _ as *const _,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            ) {
                Ok(h) => h,
                Err(e) => {
                    let _ = DestroyWindow(hwnd);
                    let _ =
                        UnregisterClassW(windows::core::w!("YYR4DeviceWatcher"), class.hInstance);
                    let _ = CloseHandle(event);
                    return Err(DeviceError::Io(std::io::Error::other(format!(
                        "RegisterDeviceNotificationW: {e}"
                    ))));
                }
            };

            log::info!("waiting for device {vid:04X}:{pid:04X}...");

            loop {
                // WM_DEVICECHANGE is delivered to the thread message queue and
                // only reaches wnd_proc while we pump messages, so we must not
                // block in WaitForSingleObject. MsgWaitForMultipleObjectsEx
                // wakes us for either the arrival event OR pending messages.
                let handles = [event];
                let rc =
                    MsgWaitForMultipleObjectsEx(Some(&handles), INFINITE, QS_ALLINPUT, MWMO_NONE);

                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        break;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                if rc != WAIT_OBJECT_0 {
                    // Message-pump wake only; loop back and keep waiting.
                    continue;
                }

                // Arrival event signaled. The COM port may not be fully
                // enumerated yet, so retry briefly before giving up and
                // waiting for the next notification.
                for _ in 0..10 {
                    match serial::open_device(vid, pid, baud) {
                        Ok(p) => {
                            cleanup(hdev, hwnd, class.hInstance, event);
                            return Ok(p);
                        }
                        Err(DeviceError::NotFound) => {
                            std::thread::sleep(Duration::from_millis(200));
                        }
                        Err(e) => {
                            cleanup(hdev, hwnd, class.hInstance, event);
                            return Err(e);
                        }
                    }
                }
            }
        }
    }

    fn cleanup(hdev: HDEVNOTIFY, hwnd: HWND, hinstance: HINSTANCE, event: HANDLE) {
        unsafe {
            let _ = UnregisterDeviceNotification(hdev);
            let _ = DestroyWindow(hwnd);
            let _ = UnregisterClassW(windows::core::w!("YYR4DeviceWatcher"), hinstance);
            let _ = CloseHandle(event);
        }
    }
}

/// macOS implementation using IOKit matching notifications on the current run loop.
/// Event-driven via IOServiceFirstMatch, no polling.
#[cfg(target_os = "macos")]
mod macos_impl {
    use super::*;
    use std::ffi::{c_char, c_void};
    use std::ptr::null_mut;
    use std::time::Duration;

    const KERN_SUCCESS: i32 = 0;
    const EVENT_WAIT: f64 = 1.0;
    const HANDLED_SOURCE: i32 = 4;
    const OPEN_RETRY_WINDOW: Duration = Duration::from_secs(3);
    const OPEN_RETRY_INTERVAL: Duration = Duration::from_millis(100);
    const FIRST_MATCH: &[u8] = b"IOServiceFirstMatch\0";
    const SERIAL_BSD_CLIENT: &[u8] = b"IOSerialBSDClient\0";

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IONotificationPortCreate(main_port: u32) -> *mut c_void;
        fn IONotificationPortGetRunLoopSource(notify: *mut c_void) -> *mut c_void;
        fn IONotificationPortDestroy(notify: *mut c_void);
        fn IOServiceMatching(name: *const c_char) -> *mut c_void;
        fn IOServiceAddMatchingNotification(
            notify: *mut c_void,
            notification_type: *const c_char,
            matching: *mut c_void,
            callback: Option<unsafe extern "C" fn(*mut c_void, u32)>,
            ref_con: *mut c_void,
            notification: *mut u32,
        ) -> i32;
        fn IOIteratorNext(iterator: u32) -> u32;
        fn IOObjectRelease(object: u32) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRunLoopGetCurrent() -> *mut c_void;
        fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
        fn CFRunLoopRemoveSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
        fn CFRunLoopRunInMode(
            mode: *const c_void,
            seconds: f64,
            return_after_source_handled: u8,
        ) -> i32;
        static kCFRunLoopDefaultMode: *const c_void;
    }

    struct DeviceNotification {
        port: *mut c_void,
        source: *mut c_void,
        run_loop: *mut c_void,
        iterator: u32,
    }

    impl Drop for DeviceNotification {
        fn drop(&mut self) {
            unsafe {
                CFRunLoopRemoveSource(self.run_loop, self.source, kCFRunLoopDefaultMode);
                IONotificationPortDestroy(self.port);
                IOObjectRelease(self.iterator);
            }
        }
    }

    unsafe extern "C" fn drain_iterator(_ref_con: *mut c_void, iterator: u32) {
        unsafe {
            loop {
                let object = IOIteratorNext(iterator);
                if object == 0 {
                    break;
                }
                IOObjectRelease(object);
            }
        }
    }

    pub fn wait_until_available(
        vid: u16,
        pid: u16,
        baud: u32,
    ) -> Result<Box<dyn serialport::SerialPort>, DeviceError> {
        let _notification = subscribe()?;

        match serial::open_device(vid, pid, baud) {
            Ok(port) => return Ok(port),
            Err(DeviceError::NotFound) => {}
            Err(e) => return Err(e),
        }

        log::info!("waiting for device {vid:04X}:{pid:04X}...");

        loop {
            let reason = unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, EVENT_WAIT, 1) };
            let deadline = if reason == HANDLED_SOURCE {
                log::debug!("device notification received");
                std::time::Instant::now() + OPEN_RETRY_WINDOW
            } else {
                std::time::Instant::now()
            };
            loop {
                match serial::open_device(vid, pid, baud) {
                    Ok(port) => return Ok(port),
                    Err(DeviceError::NotFound) => {
                        if std::time::Instant::now() >= deadline {
                            break;
                        }
                        std::thread::sleep(OPEN_RETRY_INTERVAL);
                    }
                    Err(e) => return Err(e),
                }
            }
        }
    }

    fn subscribe() -> Result<DeviceNotification, DeviceError> {
        unsafe {
            let port = IONotificationPortCreate(0);
            if port.is_null() {
                return Err(io_error("IONotificationPortCreate failed".to_string()));
            }

            let source = IONotificationPortGetRunLoopSource(port);
            let run_loop = CFRunLoopGetCurrent();
            CFRunLoopAddSource(run_loop, source, kCFRunLoopDefaultMode);

            let matching = IOServiceMatching(SERIAL_BSD_CLIENT.as_ptr().cast());
            let mut iterator = 0u32;
            let result = if matching.is_null() {
                -1
            } else {
                IOServiceAddMatchingNotification(
                    port,
                    FIRST_MATCH.as_ptr().cast(),
                    matching,
                    Some(drain_iterator),
                    null_mut(),
                    &mut iterator,
                )
            };

            if result != KERN_SUCCESS {
                CFRunLoopRemoveSource(run_loop, source, kCFRunLoopDefaultMode);
                IONotificationPortDestroy(port);
                return Err(io_error(format!(
                    "IOServiceAddMatchingNotification returned {result}"
                )));
            }

            drain_iterator(null_mut(), iterator);
            log::debug!("subscribed to serial device notifications");

            Ok(DeviceNotification {
                port,
                source,
                run_loop,
                iterator,
            })
        }
    }

    fn io_error(message: String) -> DeviceError {
        DeviceError::Io(std::io::Error::other(message))
    }
}
