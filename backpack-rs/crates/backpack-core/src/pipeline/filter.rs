//! What the Project Browser shows (set in the Filter panel in Project
//! mode): scene versions by who made them and when, scenes by department,
//! caches and renders by when they changed.

use std::collections::{BTreeMap, BTreeSet};

use super::{Output, ProjectScan, SceneGroup, SceneVersion};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PipeFilter {
    /// Changed within this many days (None: any time).
    pub within_days: Option<u32>,
    /// Versions made by these users (empty: anyone's).
    pub users: BTreeSet<String>,
    /// Scenes of these departments (empty: any).
    pub departments: BTreeSet<String>,
}

/// When a version was made: its recorded time, else the file's.
pub fn version_time(v: &SceneVersion) -> f64 {
    v.info.as_ref().map(|i| i.time).filter(|t| *t > 0.0).unwrap_or(v.modified)
}

impl PipeFilter {
    /// How many conditions are set.
    pub fn active(&self) -> usize {
        usize::from(self.within_days.is_some()) + self.users.len() + self.departments.len()
    }

    /// Whether the filter says anything about scenes only (users and
    /// departments don't apply to caches and renders).
    pub fn scenes_only(&self) -> bool {
        !self.users.is_empty() || !self.departments.is_empty()
    }

    fn recent(&self, time: f64, now: f64) -> bool {
        self.within_days.is_none_or(|d| time >= now - f64::from(d) * 86400.0)
    }

    /// `now`: seconds since 1970, as the versions' times.
    pub fn version(&self, v: &SceneVersion, now: f64) -> bool {
        let by = |i: &super::VersionInfo| self.users.contains(&i.user);
        (self.users.is_empty() || v.info.as_ref().is_some_and(by)) && self.recent(version_time(v), now)
    }

    /// A scene of a listed department with a version that passes.
    pub fn group(&self, g: &SceneGroup, now: f64) -> bool {
        (self.departments.is_empty() || self.departments.contains(&g.department))
            && g.versions.iter().any(|v| self.version(v, now))
    }

    /// A cache or render with a version that changed recently enough.
    pub fn output(&self, o: &Output, now: f64) -> bool {
        o.versions.iter().any(|v| self.recent(v.modified, now))
    }
}

/// Names with how many things have them.
pub type Counts = Vec<(String, usize)>;

/// The users (with their number of versions) and departments (with their
/// number of scenes) in a project, by name.
pub fn choices(scan: &ProjectScan) -> (Counts, Counts) {
    let (mut users, mut departments) = (BTreeMap::new(), BTreeMap::new());
    for g in &scan.scenes {
        if !g.department.is_empty() {
            *departments.entry(g.department.clone()).or_insert(0) += 1;
        }
        for v in &g.versions {
            if let Some(i) = v.info.as_ref().filter(|i| !i.user.is_empty()) {
                *users.entry(i.user.clone()).or_insert(0) += 1;
            }
        }
    }
    (users.into_iter().collect(), departments.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::pipeline::{EntityKind, OutputKind, OutputVersion, VersionInfo};

    const DAY: f64 = 86400.0;
    const NOW: f64 = 1_000.0 * DAY;

    fn version(label: &str, user: Option<&str>, time: f64, modified: f64) -> SceneVersion {
        SceneVersion {
            label: label.into(),
            key: (0, 0),
            files: vec![PathBuf::from(format!("{label}.hip"))],
            modified,
            size: 1,
            info: user.map(|u| VersionInfo { user: u.into(), time, ..Default::default() }),
        }
    }

    fn group(department: &str, versions: Vec<SceneVersion>) -> SceneGroup {
        SceneGroup {
            kind: EntityKind::Shot,
            entity: "SH010".into(),
            task: String::new(),
            department: department.into(),
            dcc: "houdini",
            dir: PathBuf::from("work/SH010"),
            group: format!("{department}_{{v}}"),
            versions,
        }
    }

    #[test]
    fn versions_by_user_and_time() {
        let mine = version("v002", Some("mo"), NOW - 2.0 * DAY, NOW - 9.0 * DAY);
        let theirs = version("v001", Some("kim"), 0.0, NOW - 20.0 * DAY);
        let unknown = version("v000", None, 0.0, NOW - 0.5 * DAY);
        let none = PipeFilter::default();
        assert!([&mine, &theirs, &unknown].iter().all(|v| none.version(v, NOW)));
        assert_eq!(none.active(), 0);

        let week = PipeFilter { within_days: Some(7), ..Default::default() };
        // The recorded time counts, not the file's; without one, the file's.
        assert!(week.version(&mine, NOW) && !week.version(&theirs, NOW) && week.version(&unknown, NOW));

        let mo = PipeFilter { users: ["mo".to_string()].into(), ..Default::default() };
        assert!(mo.version(&mine, NOW) && !mo.version(&theirs, NOW) && !mo.version(&unknown, NOW));
        assert!(mo.scenes_only() && !week.scenes_only());
    }

    #[test]
    fn scenes_by_department_and_outputs_by_time() {
        let fx = group("fx", vec![version("v002", Some("mo"), NOW - DAY, 0.0), version("v001", Some("kim"), 1.0, 0.0)]);
        let lgt = group("lighting", vec![version("v001", Some("kim"), NOW - DAY, 0.0)]);
        let only_fx = PipeFilter { departments: ["fx".to_string()].into(), ..Default::default() };
        assert!(only_fx.group(&fx, NOW) && !only_fx.group(&lgt, NOW));
        let kim_this_week =
            PipeFilter { within_days: Some(7), users: ["kim".to_string()].into(), ..Default::default() };
        // fx has a version by kim and one from this week, but not one that is both.
        assert!(!kim_this_week.group(&fx, NOW) && kim_this_week.group(&lgt, NOW));
        assert_eq!(kim_this_week.active(), 2);

        let output = |modified: f64| Output {
            kind: OutputKind::Product,
            name: "sim".into(),
            location: "SH010".into(),
            versions: vec![OutputVersion {
                label: "v001".into(),
                key: 1,
                layers: Vec::new(),
                modified,
                size: 1,
                wedge: None,
            }],
        };
        let day = PipeFilter { within_days: Some(1), ..Default::default() };
        assert!(day.output(&output(NOW - 3600.0), NOW) && !day.output(&output(NOW - 3.0 * DAY), NOW));

        let scan = ProjectScan { scenes: vec![fx, lgt], ..Default::default() };
        let (users, departments) = choices(&scan);
        assert_eq!(users, vec![("kim".to_string(), 2), ("mo".to_string(), 1)]);
        assert_eq!(departments, vec![("fx".to_string(), 1), ("lighting".to_string(), 1)]);
    }
}
