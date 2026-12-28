//! What the user has set that the agent keeps itself, in a file from one start to the next: whether the conversation
//! panel shows, and where they put it. The key they tap to be heard and whether they are heard all the time are the
//! core's to keep (its config message): what an older agent's file holds of those two is handed to the core once
//! (older), then left out of the file.

use crate::hand::RIGHT_CTRL;
use crate::wire::Json;
use serde_json::{json, Value};
use std::path::Path;

/// A left, a top, a width and a height, in logical units.
pub type Place = [f64; 4];

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The keys tapped to be heard, as the core last said (right Ctrl until it does).
    pub trigger: Vec<u16>,
    /// Heard all the time or not, as the core last said; None until it has (all the time meanwhile).
    pub always: Option<bool>,
    pub panel: bool,
    /// Where the user put the panel and how big they made it; None until they have.
    pub place: Option<Place>,
    /// What an older agent's file kept of the core's two, by the core's names (listen_key, always_listen), until the
    /// core has them.
    pub older: Json,
}

impl Settings {
    /// The settings a file holds; what it lacks is as at the first start.
    pub fn of(v: &Value) -> Settings {
        let trigger: Vec<u16> = v["trigger"].as_array().map_or(vec![], |a| {
            a.iter().filter_map(|k| k.as_u64()).filter_map(|k| u16::try_from(k).ok()).collect()
        });
        let place: Vec<f64> = v["place"].as_array().map_or(vec![], |a| a.iter().filter_map(Value::as_f64).collect());
        let mut older = Json::new();
        if !trigger.is_empty() && trigger != [RIGHT_CTRL] {
            older.insert("listen_key".into(), json!(trigger));
        }
        if let Some(always) = v["always_listen"].as_bool() {
            older.insert("always_listen".into(), json!(always));
        }
        Settings { trigger: vec![RIGHT_CTRL], always: None, panel: v["panel"].as_bool().unwrap_or(true),
                   place: Place::try_from(place).ok(), older }
    }

    /// The settings as the file holds them: the panel and its place, and what an older file kept for the core while
    /// the core does not have it yet (under the names that file gave them).
    pub fn json(&self) -> Value {
        let mut out = Json::new();
        out.insert("panel".into(), json!(self.panel));
        if let Some(place) = self.place {
            out.insert("place".into(), json!(place));
        }
        if let Some(keys) = self.older.get("listen_key") {
            out.insert("trigger".into(), keys.clone());
        }
        if let Some(always) = self.older.get("always_listen") {
            out.insert("always_listen".into(), always.clone());
        }
        Value::Object(out)
    }

    /// Heard all the time, unless the user has turned it off: an agent just started is one to speak to.
    pub fn hears_always(&self) -> bool {
        self.always.unwrap_or(true)
    }

    pub fn load(file: &Path) -> Settings {
        let held = std::fs::read(file).ok();
        Settings::of(&held.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null))
    }

    pub fn save(&self, file: &Path) {
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let _ = std::fs::write(file, serde_json::to_vec_pretty(&self.json()).unwrap_or_default());
    }
}
