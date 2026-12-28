//! How one of Kalino's programs asks the Windows agent for something besides its HTTP: a message to its tray window,
//! found by the window's class, registered by the message's name. kalino stop and the core that started the agent have
//! it quit (QUIT), as its menu's Quit does: its tray icon taken away, where ending it outright would leave the icon in
//! the tray until the pointer went over it.

/// The class of the agent's tray window.
pub const TRAY_CLASS: &str = "KalinoTray";

/// Quit Kalino.
pub const QUIT: &str = "Kalino: quit";

/// The agent that runs on this desktop asked for `message` (QUIT), and let bring a window of its own to the front: the
/// one of process `pid`, or any where None. The agent's process id, where one was asked (None also where the message
/// could not be registered).
#[cfg(windows)]
pub fn ask(message: &str, pid: Option<u32>) -> Option<u32> {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn FindWindowExW(parent: *mut c_void, after: *mut c_void, class: *const u16, title: *const u16) -> *mut c_void;
        fn GetWindowThreadProcessId(window: *mut c_void, pid: *mut u32) -> u32;
        fn AllowSetForegroundWindow(pid: u32) -> i32;
        fn RegisterWindowMessageW(name: *const u16) -> u32;
        fn PostMessageW(window: *mut c_void, message: u32, w: usize, l: isize) -> i32;
    }
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (class, name) = (wide(TRAY_CLASS), wide(message));
    let id = unsafe { RegisterWindowMessageW(name.as_ptr()) };
    if id == 0 {
        return None;
    }
    let mut after = std::ptr::null_mut();
    loop {
        let found = unsafe { FindWindowExW(std::ptr::null_mut(), after, class.as_ptr(), std::ptr::null()) };
        if found.is_null() {
            return None;
        }
        let mut theirs = 0u32;
        unsafe { GetWindowThreadProcessId(found, &mut theirs) };
        if pid.is_none_or(|p| p == theirs) {
            let posted = unsafe {
                AllowSetForegroundWindow(theirs);
                PostMessageW(found, id, 0, 0)
            };
            return (posted != 0).then_some(theirs);
        }
        after = found;
    }
}

/// None elsewhere: an agent there is reached by signals (kalino stop).
#[cfg(not(windows))]
pub fn ask(_message: &str, _pid: Option<u32>) -> Option<u32> {
    None
}
