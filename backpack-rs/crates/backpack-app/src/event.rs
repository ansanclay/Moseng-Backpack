//! Events broadcast from the host to the Explorer and every extension.
//!
//! Anything may `Host::emit` an event while drawing; the app dispatches the
//! queue once per frame, after all panels have been drawn.

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The library root (drive) was (re)initialised; trees were rebuilt.
    LibraryLoaded,
    /// A folder was opened in the Explorer (scan started).
    FolderOpened,
    /// The scan of the current folder finished (`Host::materials/assets` replaced).
    ScanFinished,
    /// Filter / search / sort changed and `Host::view` was recomputed.
    ViewChanged,
    /// The Explorer selection changed.
    SelectionChanged,
    /// Sidecar metadata of an item (asset file or material folder) was edited.
    MetadataEdited(PathBuf),
    /// A project folder was opened or closed.
    ProjectChanged,
    /// Paths were dropped on the window / chosen for import.
    ImportRequested(Vec<PathBuf>),
    /// Library content changed on disk (import, refresh) — trees reloaded.
    LibraryChanged,
    /// Bring an extension's tab to the front (opening it if closed).
    FocusExtension(&'static str),
    /// Add the Explorer selection to the Collection tray.
    CollectSelection,
    /// The tag registry changed (tag deleted, tag head set).
    TagsChanged,
}
