//! The extension interface: every panel around the Explorer is an
//! `Extension`, registered at compile time in [`builtin`].
//!
//! An extension draws itself into a dock tab, reads/writes the shared
//! [`Host`] state, and reacts to [`Event`]s. Adding a panel means adding one
//! type here — the Explorer and the other extensions don't change.

use crate::event::Event;
use crate::ext;
use crate::host::Host;

/// Where a panel goes in the default layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Left,
    LeftBottom,
    Right,
    RightBottom,
    /// Below the Explorer.
    Bottom,
}

pub trait Extension {
    /// Stable identifier (layout persistence, View menu).
    fn id(&self) -> &'static str;

    /// Tab title.
    fn title(&self, host: &Host) -> String;

    fn default_slot(&self) -> Slot;

    fn ui(&mut self, ui: &mut egui::Ui, host: &mut Host);

    fn on_event(&mut self, _event: &Event, _host: &mut Host) {}
}

/// The compile-time extension registry.
pub fn builtin() -> Vec<Box<dyn Extension>> {
    vec![
        Box::new(ext::library::Library::default()),
        Box::new(ext::projects::Projects::default()),
        Box::new(ext::filter::Filter::default()),
        Box::new(ext::inspector::Inspector::default()),
        Box::new(ext::importer::Importer::default()),
        Box::new(ext::viewer3d::Viewer3D::default()),
        Box::new(ext::houdini::Houdini::default()),
        Box::new(ext::collection::Collection::default()),
        Box::new(ext::synapse::Synapse::default()),
    ]
}
