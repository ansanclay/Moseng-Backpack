//! `backpack-core` — the headless library layer of Moseng's Backpack.
//!
//! A data-compatible port of the Python `backpack/core` package: the same
//! on-disk layout (`BACKPACK/ASSETS|JSON|PREVIEWS`), sidecar format, preview
//! cache and SQLite index, so the Rust and Python apps can share a library.
//! No UI code lives here.

pub mod deadline;
pub mod downscale;
pub mod filter;
pub mod folder_model;
pub mod geo;
pub mod graph;
pub mod houdini;
pub mod import;
pub mod index;
pub mod map_detector;
pub mod meta;
pub mod patterns;
pub mod pipeline;
pub mod plant;
pub mod preview;
pub mod pyfs;
pub mod pyjson;
pub mod resolution;
pub mod root;
pub mod scanner;
pub mod seqname;
pub mod settings;
pub mod tags;
pub mod update;
