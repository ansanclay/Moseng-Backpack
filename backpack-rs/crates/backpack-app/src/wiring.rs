//! Panel wiring — port of the Python app's instance graph (`LibrarySession`
//! edges + `node_overlay._SRC_TO_TARGET`).
//!
//! Every panel instance has a key: its kind for the first instance
//! (`"explorer"`, `"inspector"`, …) and `kind#n` for duplicates. An edge
//! `(source, target, port)` makes data flow from one instance to another:
//!
//! * Library / Projects  → Explorer `address` (which folder it shows)
//! * Filter              → Explorer `filter`  (tag / resolution filter)
//! * Explorer → Inspector, 3D View, Houdini, Blender `select`, Synapse `items`,
//!   Collection `collect`, Importer and Sequence Namer `target` (the
//!   folder they offer), Media Player `select` (an image sequence)
//! * Project Browser     → Media Player `media` (the render picked)

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Port {
    Address,
    Filter,
    Select,
    Items,
    Collect,
    Target,
    Media,
}

impl Port {
    pub fn label(self) -> &'static str {
        match self {
            Port::Address => "address",
            Port::Filter => "filter",
            Port::Select => "select",
            Port::Items => "items",
            Port::Collect => "collect",
            Port::Target => "target",
            Port::Media => "media",
        }
    }
}

/// (source instance, target instance, target port)
pub type Edge = (String, String, Port);

/// Which kinds connect, through which input port of the target.
pub const LINKS: &[(&str, &str, Port)] = &[
    ("library", "explorer", Port::Address),
    ("projects", "explorer", Port::Address),
    ("filter", "explorer", Port::Filter),
    ("explorer", "inspector", Port::Select),
    ("explorer", "viewer3d", Port::Select),
    ("explorer", "houdini", Port::Select),
    ("explorer", "blender", Port::Select),
    ("explorer", "synapse", Port::Items),
    ("explorer", "collection", Port::Collect),
    ("explorer", "importer", Port::Target),
    ("explorer", "seqnamer", Port::Target),
    ("explorer", "player", Port::Select),
    ("pipeline", "player", Port::Media),
];

/// `"explorer#2"` → `"explorer"`.
pub fn kind_of(key: &str) -> &str {
    key.split('#').next().unwrap_or(key)
}

/// `"explorer#2"` → 2, first instances → 1.
pub fn instance_no(key: &str) -> usize {
    key.split_once('#').and_then(|(_, n)| n.parse().ok()).unwrap_or(1)
}

/// Input ports of a kind, in drawing order (left → right).
pub fn inputs(kind: &str) -> Vec<Port> {
    let mut out: Vec<Port> = LINKS.iter().filter(|(_, t, _)| *t == kind).map(|(_, _, p)| *p).collect();
    out.dedup();
    out
}

pub fn has_output(kind: &str) -> bool {
    LINKS.iter().any(|(s, _, _)| *s == kind)
}

/// The port through which `source` may feed `target`, if any.
pub fn link_port(source: &str, target: &str) -> Option<Port> {
    let (sk, tk) = (kind_of(source), kind_of(target));
    LINKS.iter().find(|(s, t, _)| *s == sk && *t == tk).map(|(_, _, p)| *p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_ports() {
        assert_eq!(kind_of("explorer#3"), "explorer");
        assert_eq!(instance_no("explorer#3"), 3);
        assert_eq!(instance_no("inspector"), 1);
        assert_eq!(inputs("explorer"), vec![Port::Address, Port::Filter]);
        assert_eq!(inputs("synapse"), vec![Port::Items]);
        assert!(inputs("library").is_empty());
        assert!(has_output("filter") && has_output("explorer") && !has_output("inspector"));
        assert_eq!(link_port("projects", "explorer#2"), Some(Port::Address));
        assert_eq!(link_port("explorer#2", "importer"), Some(Port::Target));
        assert_eq!(link_port("library", "inspector"), None);
    }
}
