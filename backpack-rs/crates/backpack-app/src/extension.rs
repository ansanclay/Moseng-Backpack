//! The extension interface: every panel — the Explorer included — is an
//! `Extension`, created by kind in [`create`].
//!
//! A panel kind can be opened any number of times. Each instance has a key
//! (`"inspector"` for the first, `"inspector#2"` … for duplicates) that is
//! passed to every call as `me`; the host's wiring tells an instance which
//! other instances feed it (see `wiring.rs`). Adding a panel means adding
//! one type here — nothing else changes.

use crate::event::Event;
use crate::explorer::Explorer;
use crate::ext;
use crate::host::Host;
use crate::icons::Icon;

/// Where a panel goes in the default layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// Beside the first Explorer (the dock's centre).
    Center,
    Left,
    LeftBottom,
    Right,
    RightBottom,
    /// Below the Explorer.
    Bottom,
}

pub trait Extension {
    /// Panel kind — the key of the first instance (layout persistence, Window
    /// menu) and the prefix of duplicates' keys.
    fn kind(&self) -> &'static str;

    /// Tab title (the shell appends " 2", " 3" … for duplicates).
    fn title(&self, host: &Host, me: &str) -> String;

    fn default_slot(&self) -> Slot;

    fn ui(&mut self, ui: &mut egui::Ui, host: &mut Host, me: &str);

    fn on_event(&mut self, _event: &Event, _host: &mut Host, _me: &str) {}

    /// The Explorer's card size, remembered in the settings.
    fn card_size(&self) -> Option<f32> {
        None
    }
}

/// Every panel kind, in Window-menu order.
pub const KINDS: &[&str] = &[
    "explorer",
    "library",
    "projects",
    "filter",
    "inspector",
    "importer",
    "viewer3d",
    "houdini",
    "blender",
    "collection",
    "synapse",
    "seqnamer",
    "pipeline",
    "player",
];

/// A new instance of `kind`.
pub fn create(kind: &str, host: &Host) -> Option<Box<dyn Extension>> {
    let ext: Box<dyn Extension> = match kind {
        "explorer" => Box::new(Explorer::new(host)),
        "library" => Box::new(ext::library::Library::default()),
        "projects" => Box::new(ext::projects::Projects::default()),
        "filter" => Box::new(ext::filter::Filter::default()),
        "inspector" => Box::new(ext::inspector::Inspector::default()),
        "importer" => Box::new(ext::importer::Importer::default()),
        "viewer3d" => Box::new(ext::viewer3d::Viewer3D::default()),
        "houdini" => Box::new(ext::houdini::Houdini::default()),
        "blender" => Box::new(ext::houdini::Houdini::new(crate::hou::Dcc::Blender)),
        "collection" => Box::new(ext::collection::Collection::default()),
        "synapse" => Box::new(ext::synapse::Synapse::default()),
        "seqnamer" => Box::new(ext::seqnamer::SeqNamer::default()),
        "pipeline" => Box::new(ext::pipeline::ProjectBrowser::default()),
        "player" => Box::new(ext::player::Player::default()),
        _ => return None,
    };
    debug_assert_eq!(ext.kind(), kind, "registry entry and extension disagree");
    Some(ext)
}

/// Menu name of a kind.
pub fn kind_title(kind: &str) -> &'static str {
    match kind {
        "explorer" => "Explorer",
        "library" => "Library",
        "projects" => "Projects",
        "filter" => "Filter",
        "inspector" => "Inspector",
        "importer" => "Importer",
        "viewer3d" => "3D View",
        "houdini" => "Houdini",
        "blender" => "Blender",
        "collection" => "Collection",
        "synapse" => "Synapse",
        "seqnamer" => "Sequence Namer",
        "pipeline" => "Project Browser",
        "player" => "Media Player",
        _ => "Panel",
    }
}

/// Menu icon of a kind.
pub fn kind_icon(kind: &str) -> Icon {
    match kind {
        "explorer" => Icon::Grid,
        "library" => Icon::Archive,
        "projects" => Icon::Folder,
        "filter" => Icon::Sliders,
        "inspector" => Icon::Info,
        "importer" => Icon::Download,
        "viewer3d" => Icon::Cube,
        "houdini" | "blender" => Icon::Send,
        "collection" => Icon::Inbox,
        "synapse" => Icon::Graph,
        "seqnamer" => Icon::Layers,
        "pipeline" => Icon::Film,
        "player" => Icon::Play,
        _ => Icon::Panel,
    }
}
