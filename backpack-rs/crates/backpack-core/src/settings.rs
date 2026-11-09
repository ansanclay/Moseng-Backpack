//! App settings (`~/.moseng_backpack/settings.json`) — port of
//! `backpack/core/settings.py`. The file is shared with the Python app, so
//! the schema is identical and keys this build doesn't know are preserved.

use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::pyjson;

pub const DEFAULT_PROJECT_TEMPLATE: &[&str] = &[
    "01_Assets",
    "01_Assets/Models",
    "01_Assets/Textures",
    "02_Scenes",
    "03_Caches",
    "04_Renders",
    "05_References",
    "06_Exports",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub drive_letter: String,
    pub accent_color: String,
    pub secondary_color: String,
    pub bg_color: String,
    pub font_family: String,
    pub font_size: i64,
    pub grid_card_size: i64,
    pub last_type_filter: String,
    pub window_width: i64,
    pub window_height: i64,
    pub quixel_enabled: bool,
    pub last_folder_path: String,
    pub debug_mode: bool,
    pub debug_overlay_color: String,
    pub debug_line_width: f64,
    pub dock_state: String,
    pub keep_panels: bool,
    pub panel_objects: Vec<Value>,
    pub node_edges: Vec<Value>,
    pub project_root: String,
    pub project_template: Vec<String>,
    /// Keys written by other builds (kept verbatim on save).
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            drive_letter: String::new(),
            accent_color: "#F2EEDC".into(),
            secondary_color: "#FFFFFF".into(),
            bg_color: "#171E1B".into(),
            font_family: "Segoe UI".into(),
            font_size: 10,
            grid_card_size: 200,
            last_type_filter: String::new(),
            window_width: 1400,
            window_height: 850,
            quixel_enabled: false,
            last_folder_path: String::new(),
            debug_mode: false,
            debug_overlay_color: "#FF4040".into(),
            debug_line_width: 1.0,
            dock_state: String::new(),
            keep_panels: true,
            panel_objects: Vec::new(),
            node_edges: Vec::new(),
            project_root: String::new(),
            project_template: DEFAULT_PROJECT_TEMPLATE.iter().map(|s| s.to_string()).collect(),
            extra: Map::new(),
        }
    }
}

pub fn settings_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".moseng_backpack")
}

pub fn settings_file() -> PathBuf {
    settings_dir().join("settings.json")
}

impl AppSettings {
    /// Lenient merge: each known key is taken only if it has a usable type
    /// (Python's dataclass would accept anything; a bad value must not reset
    /// every other setting).
    pub fn from_value(v: &Value) -> Self {
        let Some(user) = v.as_object() else { return Self::default() };
        let defaults = serde_json::to_value(Self::default()).unwrap_or(Value::Null);
        let Value::Object(mut merged) = defaults.clone() else { return Self::default() };
        for (k, val) in user {
            if merged.contains_key(k) {
                let mut probe = defaults.clone();
                probe[k] = val.clone();
                if serde_json::from_value::<Self>(probe).is_ok() {
                    merged.insert(k.clone(), val.clone());
                }
            } else {
                merged.insert(k.clone(), val.clone());
            }
        }
        serde_json::from_value(Value::Object(merged)).unwrap_or_default()
    }

    pub fn load() -> Self {
        fs::read_to_string(settings_file())
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .map(|v| Self::from_value(&v))
            .unwrap_or_default()
    }

    /// `json.dumps(asdict(s), indent=2)` — note Python's default
    /// `ensure_ascii=True` for this file.
    pub fn save(&self) -> io::Result<()> {
        fs::create_dir_all(settings_dir())?;
        pyjson::write_text(&settings_file(), &pyjson::dumps(self, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bad_value_keeps_default_and_unknown_keys_survive() {
        let s = AppSettings::from_value(&json!({
            "drive_letter": "D", "font_size": "big", "future_key": [1, 2]
        }));
        assert_eq!(s.drive_letter, "D");
        assert_eq!(s.font_size, 10);
        assert_eq!(s.extra.get("future_key"), Some(&json!([1, 2])));
        let out = pyjson::dumps(&s, true);
        assert!(out.starts_with("{\n  \"drive_letter\": \"D\",\n  \"accent_color\": \"#F2EEDC\""));
        assert!(out.contains("\"debug_line_width\": 1.0"));
        assert!(out.contains("\"future_key\": [\n    1,\n    2\n  ]"));
    }
}
