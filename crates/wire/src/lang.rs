//! The user's language and the agent's own words in it. The code is written in English; every word in another
//! language is in the core's languages file (crates/languages.json), under that language and keyed by its
//! English, built into the agent.
//! The language is KALINO_LANG when the file has it (the core names its own for each agent it starts), else "lang" in
//! the settings file, else the first of the system's languages the file has, else English: the core's rule, but for
//! the command line it reads first (base's lang), so that an agent that starts the core itself (Linux's window opened
//! from the applications) speaks as that core does. The core's lines (its status, the conversation) come already in
//! the user's language; only the agent's own are put through here. The Mac agent keeps its own copy
//! (client/mac/Sources/KalinoCore/Lang.swift).
use serde_json::Value;
use std::sync::OnceLock;

/// The language the code is written in, the file's keys.
pub const SOURCE: &str = "en";

/// The languages file as it is written (crates/languages.json), the one copy every crate reads.
pub const TEXT: &str = include_str!("../../languages.json");

fn file() -> &'static Value {
    static FILE: OnceLock<Value> = OnceLock::new();
    FILE.get_or_init(|| serde_json::from_str(TEXT).unwrap_or_default())
}

/// The user's language, decided once.
pub fn code() -> &'static str {
    static CODE: OnceLock<&'static str> = OnceLock::new();
    CODE.get_or_init(|| {
        let (set, kept, system) = (std::env::var("KALINO_LANG").unwrap_or_default(), kept(), system());
        let settings: Vec<&str> = [set.as_str(), kept.as_str()].into_iter().chain(system.iter().map(String::as_str))
            .collect();
        pick(&settings)
    })
}

/// The language the settings file keeps; none when it has none, or was written by hand, and wrongly.
pub fn kept() -> String {
    let text = std::fs::read(crate::folder::kalino().join(crate::folder::SETTINGS)).unwrap_or_default();
    match serde_json::from_slice::<Value>(&text) {
        Ok(Value::Object(m)) => match m.get("lang") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        },
        _ => String::new(),
    }
}

/// The languages the system is set to show, the user's first choice first ("zh-Hans-CN", "en-US").
pub fn system() -> Vec<String> {
    sys_locale::get_locales().collect()
}

/// The language of the first setting that names one the file has ("zh" of "zh-CN" or "zh_CN.UTF-8"), else English.
pub fn pick(settings: &[&str]) -> &'static str {
    settings.iter().find_map(|s| known(s.to_lowercase().split(['_', '.', '-', '@']).next().unwrap_or(""))).unwrap_or(SOURCE)
}

fn known(code: &str) -> Option<&'static str> {
    if code == SOURCE {
        return Some(SOURCE);
    }
    file().as_object()?.keys().find(|k| *k == code).map(String::as_str)
}

/// A line in the user's language, its {names} filled in.
pub fn tr(line: &str, values: &[(&str, &str)]) -> String {
    tr_in(code(), line, values)
}

/// Parts one after another, each after a colon, as the user's language writes it ("Mail: Send").
pub fn joined<S: AsRef<str>>(parts: &[S]) -> String {
    parts.iter().map(AsRef::as_ref).collect::<Vec<_>>().join(&tr(": ", &[]))
}

/// A line in the language `code` names, its {names} filled in.
pub fn tr_in(code: &str, line: &str, values: &[(&str, &str)]) -> String {
    let mut out = file()[code]["lines"][line].as_str().unwrap_or(line).to_string();
    for (name, value) in values {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// Every line of the language `code` names, keyed by its English: what the page's texts are (window.kalino.texts).
pub fn texts(code: &str) -> serde_json::Map<String, Value> {
    file()[code]["lines"].as_object().cloned().unwrap_or_default()
}

/// The locales of the languages the file has, as a menu names an app in each (Name[zh_CN]).
pub fn locales() -> Vec<&'static str> {
    file().as_object().into_iter().flat_map(|all| all.values()).filter_map(|by| by["locale"].as_str()).collect()
}

/// The English of a name said in another language (an app's, a folder's), when the file has it.
pub fn english(said: &str) -> Option<&'static str> {
    let called = |names: &Value| names.as_array().into_iter().flatten().any(|n| n.as_str() == Some(said));
    file().as_object()?.values().find_map(|by| by["names"].as_object()?.iter().find(|(_, names)| called(names)))
        .map(|(english, _)| english.as_str())
}
