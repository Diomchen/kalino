//! The agent's window, from its library beside the program (client/tauri, window::LIBRARY), loaded where this system
//! has what that library needs (WebKitGTK 4.1): the window then runs on a thread of its own, in this process. Without
//! it the agent goes on as it would in a terminal, and says once how to have the window.

use kalino_agent_core::lang;
use kalino_agent_core::window::{self, Do, Happened, Run};
use kalino_agent_core::wire::Json;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::OnceLock;

extern "C" {
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *mut c_char;
}

const RTLD_NOW: c_int = 2;

/// The library's two calls.
pub struct Shell {
    run: Run,
    act: Do,
}

static SHELL: OnceLock<Shell> = OnceLock::new();
static TOLD: OnceLock<Box<dyn Fn(Happened) + Send + Sync>> = OnceLock::new();

/// The window's library, loaded from beside the program at `program` (a link to it followed); why not where it could
/// not be: not there, or a library it needs missing from this system.
pub fn load(program: &Path) -> Result<&'static Shell, String> {
    if let Some(s) = SHELL.get() {
        return Ok(s);
    }
    let real = std::fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
    let file = real.parent().unwrap_or(Path::new("/")).join(window::LIBRARY);
    if !file.is_file() {
        return Err(format!("{} is not there", file.display()));
    }
    let path = CString::new(file.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let handle = unsafe { dlopen(path.as_ptr(), RTLD_NOW) };
    if handle.is_null() {
        return Err(said());
    }
    let call = |name: &str| {
        let name = CString::new(name).unwrap();
        let found = unsafe { dlsym(handle, name.as_ptr()) };
        if found.is_null() { Err(said()) } else { Ok(found) }
    };
    let (run, act) = (call(window::RUN)?, call(window::DO)?);
    Ok(SHELL.get_or_init(|| unsafe { Shell { run: std::mem::transmute::<*mut c_void, Run>(run),
                                             act: std::mem::transmute::<*mut c_void, Do>(act) } }))
}

/// What the loader said of the last thing it could not do.
fn said() -> String {
    let e = unsafe { dlerror() };
    if e.is_null() { String::new() } else { unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned() }
}

/// The line that says, once, how to have the window, with why it is not there.
pub fn missing(why: &str) -> String {
    #[rustfmt::skip]
    let line = lang::tr("Kalino's window needs WebKitGTK 4.1 ({why}). On Ubuntu or Debian: sudo apt install libwebkit2gtk-4.1-0, then start Kalino again. Until then it works without its window.", &[("why", why)]);
    line
}

impl Shell {
    /// The window made from `setup` (window::setup) and run on a thread of its own; what happens there goes to `told`,
    /// on that thread. Once only.
    pub fn run(&'static self, setup: &Json, told: impl Fn(Happened) + Send + Sync + 'static) {
        if TOLD.set(Box::new(told)).is_err() {
            return;
        }
        let text = serde_json::to_string(setup).unwrap_or_default();
        let _ = std::thread::Builder::new().name("kalino-window".into()).spawn(move || {
            if unsafe { (self.run)(text.as_ptr(), text.len(), told_here) } != 0 {
                eprintln!("{}", missing("it could not be made on this display"));
            }
        });
    }

    /// A command for the window (window::eval, show, hide, menu_now, quit), from any thread.
    pub fn act(&self, command: &Json) {
        let text = serde_json::to_string(command).unwrap_or_default();
        unsafe { (self.act)(text.as_ptr(), text.len()) }
    }
}

/// What the library tells, on the window's thread (window::Told).
extern "C" fn told_here(what: *const u8, len: usize) {
    let bytes = unsafe { std::slice::from_raw_parts(what, len) };
    if let (Some(told), Ok(text)) = (TOLD.get(), std::str::from_utf8(bytes)) {
        told(Happened::read(text));
    }
}
