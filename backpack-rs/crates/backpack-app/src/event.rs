//! Events broadcast from the host to every panel instance.
//!
//! Anything may `Host::emit` an event while drawing; the app dispatches the
//! queue once per frame, after all panels have been drawn. Explorer events
//! carry the key of the Explorer instance they concern — a panel reacts
//! when that Explorer is the one wired into it.

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The library root (drive) was (re)initialised; trees were rebuilt.
    LibraryLoaded,
    /// A folder was opened in an Explorer (scan started).
    FolderOpened(String),
    /// An Explorer's scan finished (or it was emptied).
    ScanFinished(String),
    /// An Explorer's filter / search / sort changed and its view was recomputed.
    ViewChanged(String),
    /// An Explorer's selection changed.
    SelectionChanged(String),
    /// Sidecar metadata of an item (asset file or material folder) was edited.
    MetadataEdited(PathBuf),
    /// A project folder was opened or closed.
    ProjectChanged,
    /// Paths were dropped on the window / chosen for import.
    ImportRequested(Vec<PathBuf>),
    /// Library content changed on disk (import, refresh) — trees reloaded.
    LibraryChanged,
    /// Bring a panel kind's (first) tab to the front, opening it if closed.
    FocusExtension(&'static str),
    /// The tag registry changed (tag deleted, tag head set).
    TagsChanged,
    /// Panel wiring changed: edges added / removed, an instance closed.
    WiringChanged,
    /// The open project's pipeline was (re)scanned (`host.pipe.scan`).
    PipelineScanned,
    /// A Project Browser picked something to play (`host.pipe.picks[key]`).
    MediaPicked(String),
}
