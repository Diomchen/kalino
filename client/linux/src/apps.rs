//! The applications this desktop's menus show (.desktop files): what people call each, the dock's, and opening one by
//! its name.
use crate::backend::Backend;
use kalino_agent_core::{
    app_name::{pick, AppName},
    lang,
    wire::{unable, Error},
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread::sleep,
    time::Duration,
};

const LOOKS: u32 = 80; // for the window of an app just started, 0.1 s apart
const TRANSLATIONS: [&str; 2] = ["/usr/share/locale-langpack", "/usr/share/locale"]; // Ubuntu's language packs first
const WRAPPERS: [&str; 5] = ["env", "sh", "bash", "flatpak", "python3"]; // what an entry may start its program with

/// An application a menu shows.
struct App {
    file: PathBuf,
    /// In each language the file or the menus' translations have, then its own, then its brand.
    names: Vec<String>,
    /// What its windows may call themselves (WM_CLASS), in lower case.
    windows: Vec<String>,
}

/// Where menus find applications, the folder that wins first.
fn menus() -> Vec<PathBuf> {
    let var = |name| env::var(name).ok().filter(|v| !v.is_empty());
    let home = kalino_agent_core::folder::user_home();
    let mine = var("XDG_DATA_HOME").map_or(home.join(".local/share"), PathBuf::from);
    let shared = var("XDG_DATA_DIRS").unwrap_or("/usr/local/share:/usr/share".into());
    let more = ["/var/lib/flatpak/exports/share", "/var/lib/snapd/desktop"];
    let mut seen = HashSet::new();
    [mine]
        .into_iter()
        .chain(shared.split(':').chain(more).map(PathBuf::from))
        .map(|d| d.join("applications"))
        .filter(|d| seen.insert(d.clone()))
        .collect()
}

/// The [Desktop Entry] group of a .desktop file (its actions' groups left out).
fn entry(file: &Path) -> HashMap<String, String> {
    let text = fs::read(file).unwrap_or_default();
    let mut inside = false;
    let mut out = HashMap::new();
    for line in String::from_utf8_lossy(&text).lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[Desktop Entry]";
        } else if let (true, Some((key, value))) = (inside && !line.starts_with('#'), line.split_once('=')) {
            out.entry(key.trim().to_string()).or_insert(value.trim().to_string());
        }
    }
    out
}

/// A line's translation in a compiled message file (gettext's .mo): some systems keep the names their menus show there.
fn translated(file: &Path, line: &str) -> Option<String> {
    let data = fs::read(file).ok()?;
    let word = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize);
    if word(0)? != 0x9504_12de {
        return None;
    }
    let (count, from, to) = (word(8)?, word(12)?, word(16)?);
    let string = |table: usize, i: usize| {
        let (length, at) = (word(table + 8 * i)?, word(table + 8 * i + 4)?);
        data.get(at..at + length)
    };
    let i = (0..count).find(|&i| string(from, i) == Some(line.as_bytes()))?;
    Some(String::from_utf8_lossy(string(to, i)?).into_owned()).filter(|s| !s.is_empty())
}

/// What the menus of a system set to `locale` call an application whose own name is `own`.
fn shown(locale: &str, domain: &str, own: &str) -> Option<String> {
    let language = locale.split('_').next().unwrap_or(locale);
    TRANSLATIONS.iter().flat_map(|root| [locale, language].map(|l| Path::new(root).join(l))).find_map(|folder| {
        translated(&folder.join("LC_MESSAGES").join(format!("{domain}.mo")), own)
    })
}

/// "Firefox" of a name that is a brand in Latin letters and then its kind in another script.
fn brand(name: &str) -> Option<String> {
    let (first, rest) = name.split_once(' ')?;
    let latin = first.is_ascii() && first.starts_with(|c: char| c.is_ascii_alphabetic());
    (latin && rest.trim_start().starts_with(|c: char| !c.is_ascii())).then(|| first.to_string())
}

fn read(file: &Path) -> Option<App> {
    let e = entry(file);
    let given = |key: &str| e.get(key).map(String::as_str).filter(|v| !v.is_empty());
    let hidden = ["NoDisplay", "Hidden"].iter().any(|k| given(k) == Some("true"));
    if hidden || given("Type").unwrap_or("Application") != "Application" {
        return None;
    }
    let own = given("Name")?;
    let domain = given("X-GNOME-Gettext-Domain").or(given("X-Ubuntu-Gettext-Domain"));
    let mut names: Vec<String> = lang::locales()
        .into_iter()
        .filter_map(|l| given(&format!("Name[{l}]")).map(str::to_string).or_else(|| shown(l, domain?, own)))
        .collect();
    names.push(own.to_string());
    names.extend(brand(&names[0]));
    let stem = file.file_stem()?.to_string_lossy().to_lowercase();
    let program = given("Exec").and_then(|x| x.split_whitespace().next()).map(|p| p.trim_matches('"'));
    let program = program.and_then(|p| Path::new(p).file_name()).map(|p| p.to_string_lossy().to_lowercase());
    let mut windows: Vec<String> = given("StartupWMClass").map(str::to_lowercase).into_iter().collect();
    windows.extend(stem.rsplit('.').next().map(str::to_string));
    windows.extend(program.filter(|p| !WRAPPERS.contains(&p.as_str())));
    windows.push(stem);
    Some(App { file: file.to_path_buf(), names, windows })
}

/// Each application the menus show, by desktop id: a file in an earlier folder stands for one in a later.
fn installed(menus: &[PathBuf]) -> Vec<(String, App)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for folder in menus {
        let mut files: Vec<PathBuf> = fs::read_dir(folder).into_iter().flatten().flatten().map(|f| f.path()).collect();
        files.sort();
        for file in files.iter().filter(|f| f.extension().is_some_and(|x| x == "desktop")) {
            let id = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if seen.insert(id.clone()) {
                out.extend(read(file).map(|app| (id, app)));
            }
        }
    }
    out
}

/// What the apps in the dock are called (GNOME's favorites); none where the desktop keeps no such list.
pub fn dock() -> Vec<String> {
    let kept = Command::new("gsettings")
        .args(["get", "org.gnome.shell", "favorite-apps"])
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    named(&installed(&menus()), &kept.unwrap_or_default())
}

/// The names of the applications whose ids a list of the desktop's holds ("['firefox.desktop', …]"), each once.
fn named(installed: &[(String, App)], kept: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    kept.split('\'')
        .filter_map(|id| installed.iter().find(|(known, _)| known == id))
        .flat_map(|(_, app)| app.names.clone())
        .filter(|name| seen.insert(name.clone()))
        .collect()
}

/// The frontmost window that goes by one of these classes.
fn window<'a>(windows: &'a [Value], classes: &[String]) -> Option<&'a str> {
    let class = |w: &Value| w["app"].as_str().unwrap_or_default().to_lowercase();
    windows.iter().find(|w| classes.contains(&class(w))).and_then(|w| w["id"].as_str())
}

/// Bring the application of this name in front, started when it has no window. A window's own class, title or id
/// names it too when the backend provides global window geometry (X11). On backends without global window stacking
/// (Wayland), launches/activates the matching `.desktop` entry directly via `gio launch` / `gtk-launch`.
pub fn open(name: &str, backend: &dyn Backend) -> Result<(), Error> {
    open_with(name, backend, &installed(&menus()), start, LOOKS, Duration::from_millis(100))
}

fn open_with(
    name: &str,
    backend: &dyn Backend,
    all: &[(String, App)],
    launcher: impl Fn(&Path) -> Result<(), Error>,
    looks: u32,
    poll_interval: Duration,
) -> Result<(), Error> {
    let has_geometry = backend.has_window_geometry();
    if has_geometry && backend.activate(name).is_ok() {
        return Ok(());
    }
    let names: Vec<Vec<String>> = all.iter().map(|(_, app)| app.names.clone()).collect();
    let found = match pick(name, &names) {
        AppName::None => pick(lang::english(name.trim()).unwrap_or(name), &names),
        found => found,
    };
    let app = match found {
        AppName::One(i) => &all[i].1,
        AppName::Several(fits) => {
            let which: Vec<&str> = fits.iter().map(|&i| all[i].1.names[0].as_str()).collect();
            return unable(format!("{name} may be any of these applications: {}", which.join(", ")));
        }
        AppName::None => return unable(format!("no application named {name} is installed")),
    };
    if !has_geometry {
        // Wayland fallback: no _NET_ACTIVE_WINDOW or global window list; gio launch / gtk-launch
        // starts the application or raises an existing single-instance window via D-Bus activation.
        return launcher(&app.file);
    }
    if let Some(id) = window(&backend.windows(), &app.windows) {
        return backend.activate(id);
    }
    launcher(&app.file)?;
    for _ in 0..looks {
        sleep(poll_interval);
        if let Some(id) = window(&backend.windows(), &app.windows) {
            return backend.activate(id);
        }
    }
    Ok(()) // started: its window goes by a name of its own, or is still to come
}

/// Start an application as the menus do.
fn start(file: &Path) -> Result<(), Error> {
    let id = file.file_name().unwrap_or_default();
    for (program, args) in [("gio", vec!["launch".as_ref(), file.as_os_str()]), ("gtk-launch", vec![id])] {
        let quiet = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if quiet.is_ok_and(|s| s.success()) {
            return Ok(());
        }
    }
    unable(format!("{} could not be started (with gio or gtk-launch)", id.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BackendHealth;
    use kalino_agent_core::{action::Action, frame::Frame};
    use serde_json::json;
    use std::sync::Mutex;

    struct FakeBackend {
        has_geometry: bool,
        windows: Mutex<Vec<Value>>,
        activated: Mutex<Vec<String>>,
        activate_direct_ok: bool,
    }

    impl FakeBackend {
        fn new(has_geometry: bool, windows: Vec<Value>) -> Self {
            Self {
                has_geometry,
                windows: Mutex::new(windows),
                activated: Mutex::new(Vec::new()),
                activate_direct_ok: false,
            }
        }
    }

    impl Backend for FakeBackend {
        fn screen_size(&self) -> (f64, f64, f64) { (1280.0, 720.0, 1.0) }
        fn grab(&self) -> Result<Frame, Error> { Frame::new(1, 1, vec![0; 4]).map_err(Error::Unable) }
        fn compose(&self, frame: &Frame, _width: usize) -> Result<Frame, Error> { Ok(frame.clone()) }
        fn perform(&self, _action: &Action) -> Result<(), Error> { Ok(()) }
        fn has_window_geometry(&self) -> bool { self.has_geometry }
        fn windows(&self) -> Vec<Value> { self.windows.lock().unwrap().clone() }
        fn activate(&self, target: &str) -> Result<(), Error> {
            self.activated.lock().unwrap().push(target.to_string());
            if self.activate_direct_ok || target.starts_with("0x") {
                Ok(())
            } else {
                unable("window not found")
            }
        }
        fn health(&self) -> BackendHealth {
            BackendHealth { input: "test", screen: true, input_ready: true, missing: vec![] }
        }
    }

    fn sample_apps() -> Vec<(String, App)> {
        vec![
            (
                "firefox.desktop".into(),
                App {
                    file: PathBuf::from("/usr/share/applications/firefox.desktop"),
                    names: vec!["Firefox".into()],
                    windows: vec!["firefox".into()],
                },
            ),
            (
                "org.gnome.Terminal.desktop".into(),
                App {
                    file: PathBuf::from("/usr/share/applications/org.gnome.Terminal.desktop"),
                    names: vec!["Terminal".into()],
                    windows: vec!["gnome-terminal".into(), "terminal".into()],
                },
            ),
        ]
    }

    #[test]
    fn wayland_fallback_launches_directly_without_activate_or_polling() {
        let backend = FakeBackend::new(false, vec![]);
        let launched = Mutex::new(Vec::new());
        let res = open_with(
            "Firefox",
            &backend,
            &sample_apps(),
            |path| {
                launched.lock().unwrap().push(path.to_path_buf());
                Ok(())
            },
            LOOKS,
            Duration::from_secs(60), // would hang if polling happened
        );
        assert!(res.is_ok());
        assert_eq!(
            *launched.lock().unwrap(),
            vec![PathBuf::from("/usr/share/applications/firefox.desktop")]
        );
        assert!(backend.activated.lock().unwrap().is_empty());
    }

    #[test]
    fn x11_activates_existing_window_by_class_without_launching() {
        let backend = FakeBackend::new(
            true,
            vec![json!({"id": "0x00000042", "app": "Firefox", "title": "Home"})],
        );
        let launched = Mutex::new(Vec::new());
        let res = open_with(
            "Firefox",
            &backend,
            &sample_apps(),
            |path| {
                launched.lock().unwrap().push(path.to_path_buf());
                Ok(())
            },
            2,
            Duration::from_millis(1),
        );
        assert!(res.is_ok());
        assert!(launched.lock().unwrap().is_empty());
        assert_eq!(*backend.activated.lock().unwrap(), vec!["Firefox", "0x00000042"]);
    }

    #[test]
    fn x11_launches_and_activates_once_window_appears() {
        let backend = FakeBackend::new(true, vec![]);
        let launched = Mutex::new(Vec::new());
        let res = open_with(
            "Firefox",
            &backend,
            &sample_apps(),
            |path| {
                launched.lock().unwrap().push(path.to_path_buf());
                backend
                    .windows
                    .lock()
                    .unwrap()
                    .push(json!({"id": "0x00000099", "app": "firefox", "title": "New Tab"}));
                Ok(())
            },
            3,
            Duration::from_millis(1),
        );
        assert!(res.is_ok());
        assert_eq!(launched.lock().unwrap().len(), 1);
        assert_eq!(*backend.activated.lock().unwrap(), vec!["Firefox", "0x00000099"]);
    }

    #[test]
    fn unknown_app_returns_unable_on_wayland() {
        let backend = FakeBackend::new(false, vec![]);
        let res = open_with("NonexistentApp", &backend, &sample_apps(), |_| Ok(()), 1, Duration::from_millis(1));
        assert!(res.is_err());
    }
}
