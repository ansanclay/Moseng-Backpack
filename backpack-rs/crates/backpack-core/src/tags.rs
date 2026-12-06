//! Global tag registry (`BACKPACK/cache/.backpack_tags.json`) — port of
//! `backpack/core/tag_registry.py`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::patterns::tag_color_for_name;
use crate::preview::preview_path_for;
use crate::pyfs;
use crate::pyjson;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TagInfo {
    pub color: String,
    /// Path of the tag-head asset, relative to the BACKPACK root.
    pub head_path: String,
    /// Path of the head asset's preview cache, relative to the BACKPACK root.
    pub head_preview: String,
}

/// Tag name → info, in file order.
pub type TagRegistry = IndexMap<String, TagInfo>;

pub fn registry_path(backpack_root: &Path) -> PathBuf {
    crate::root::cache_dir(backpack_root).join(crate::root::TAGS_FILE)
}

pub fn load_tag_registry(backpack_root: &Path) -> TagRegistry {
    let mut out = TagRegistry::new();
    let Ok(text) = fs::read_to_string(registry_path(backpack_root)) else { return out };
    let Ok(data) = serde_json::from_str::<Value>(&text) else { return out };
    if let Some(tags) = data.get("tags").and_then(Value::as_object) {
        for (name, info) in tags {
            let field = |k: &str| info.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            out.insert(
                name.clone(),
                TagInfo { color: field("color"), head_path: field("head_path"), head_preview: field("head_preview") },
            );
        }
    }
    out
}

pub fn save_tag_registry(backpack_root: &Path, registry: &TagRegistry) -> io::Result<()> {
    #[derive(Serialize)]
    struct File<'a> {
        tags: &'a TagRegistry,
    }
    let path = registry_path(backpack_root);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    pyjson::write_text(&path, &pyjson::dumps(&File { tags: registry }, false))
}

fn set_head(backpack_root: &Path, info: &mut TagInfo, head: &Path, clear_missing_preview: bool) {
    info.head_path = pyfs::rel_str(head, backpack_root);
    let pp = preview_path_for(head);
    if pp.exists() {
        info.head_preview = pyfs::rel_str(&pp, backpack_root);
    } else if clear_missing_preview {
        info.head_preview.clear();
    }
}

/// Existing info, or a new entry with the deterministic colour. A head asset
/// is recorded if the tag has none yet. Returns true if the registry changed.
pub fn get_or_create_tag(
    backpack_root: &Path,
    registry: &mut TagRegistry,
    tag_name: &str,
    head_asset_path: Option<&Path>,
) -> bool {
    if let Some(info) = registry.get_mut(tag_name) {
        if info.head_path.is_empty()
            && let Some(head) = head_asset_path
        {
            set_head(backpack_root, info, head, false);
            return true;
        }
        return false;
    }
    let mut info = TagInfo { color: tag_color_for_name(tag_name), ..Default::default() };
    if let Some(head) = head_asset_path {
        set_head(backpack_root, &mut info, head, false);
    }
    registry.insert(tag_name.to_string(), info);
    true
}

/// Promote an asset to be the tag head.
pub fn set_tag_head(backpack_root: &Path, registry: &mut TagRegistry, tag_name: &str, head: &Path) {
    if let Some(info) = registry.get_mut(tag_name) {
        set_head(backpack_root, info, head, true);
    }
}
