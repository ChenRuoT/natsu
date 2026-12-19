//! First-launch onboarding (the desktop app's `firstLaunch.ts` and
//! `first_launch.rs`): whether a database still needs it, and the project
//! discovery and session import its last step offers.
mod history;

pub use history::{
    discover_projects, import_sessions, import_sessions_skipping, local_project, project_key,
    DiscoveredProject, HistoryHomes, ImportReport, Provider,
};

use crate::store::Store;

/// The native app's record that this database finished or skipped setup.
pub const COMPLETED_SETTING: &str = "onboarding-completed";
/// The desktop app's flag for the same thing, in its webview storage.
const DESKTOP_COMPLETED: &str = "natsu.firstLaunchCompleted";
/// loadRecents and loadArchivedProjects: the desktop app's project lists.
const DESKTOP_PROJECTS: [&str; 2] = ["natsu.recentProjects", "natsu.archivedProjects"];
/// MAX_RECENT_PROJECTS: how many folders one setup can open.
pub const MAX_PROJECTS: usize = 20;

/// needsFirstLaunch: only a database nobody has used yet gets the setup.
/// Any saved session or project (recent or archived, here or in the desktop
/// app) counts as use, and also records the setup as done, so it never
/// appears later for someone who started without it.
pub fn needed(store: &Store) -> bool {
    if completed(store) {
        return false;
    }
    let desktop = store.desktop_preferences();
    let desktop_done = desktop
        .and_then(|preferences| preferences.get(DESKTOP_COMPLETED))
        .is_some_and(|value| value.trim_matches('"') == "1");
    let desktop_projects = desktop.is_some_and(|preferences| {
        DESKTOP_PROJECTS
            .iter()
            .any(|key| preferences.get(key).is_some_and(non_empty_list))
    });
    let used = desktop_done
        || desktop_projects
        || store
            .sessions()
            .map_or(true, |sessions| !sessions.is_empty())
        || store
            .ui_state()
            .ok()
            .flatten()
            .is_some_and(|raw| has_projects(&raw));
    if used {
        let _ = finish(store);
    }
    !used
}

/// Whether this database has finished (or skipped) setup.
pub fn completed(store: &Store) -> bool {
    store
        .setting(COMPLETED_SETTING)
        .ok()
        .flatten()
        .is_some_and(|value| value == "1")
}

/// finishFirstLaunch: setup never shows again for this database.
pub fn finish(store: &Store) -> Result<(), String> {
    store.save_setting(COMPLETED_SETTING, "1")
}

fn has_projects(workspace: &str) -> bool {
    let Ok(workspace) = serde_json::from_str::<serde_json::Value>(workspace) else {
        return false;
    };
    ["projects", "archived_projects"].iter().any(|key| {
        workspace[key]
            .as_array()
            .is_some_and(|projects| !projects.is_empty())
    }) || DESKTOP_PROJECTS.iter().any(|key| {
        // The desktop app's raw strings, copied by the preference import.
        workspace["desktop_preferences_metadata"][key]
            .as_str()
            .is_some_and(non_empty_list)
    })
}

/// A desktop storage value holding a JSON list with at least one entry.
fn non_empty_list(raw: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(raw)
        .ok()
        .and_then(|value| value.as_array().map(|list| !list.is_empty()))
        .unwrap_or(false)
}

/// looksLikeProject: folders worth offering. A drive or file system root,
/// the home folder and app bundles are not projects.
pub fn looks_like_project(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    let normalized = normalized.trim_end_matches('/');
    if normalized.is_empty() || normalized == "~" {
        return false;
    }
    let bytes = normalized.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    if crate::accounts::home().is_some_and(|home| {
        project_key(
            home.to_string_lossy()
                .replace('\\', "/")
                .trim_end_matches('/'),
        ) == project_key(normalized)
    }) {
        return false;
    }
    !normalized.contains(".app/") && !normalized.ends_with(".app")
}

/// projectName: the folder's last part, or the drive itself.
pub fn project_name(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    trimmed
        .rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(trimmed)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn only_an_unused_database_needs_setup_and_finishing_is_remembered() {
        let store = Store::open_natsu(Path::new(":memory:")).unwrap();
        assert!(needed(&store));
        assert!(needed(&store), "asking again does not finish it");
        finish(&store).unwrap();
        assert!(completed(&store));
        assert!(!needed(&store));
    }

    #[test]
    fn existing_sessions_or_projects_skip_setup_for_good() {
        let store = Store::open_natsu(Path::new(":memory:")).unwrap();
        store.create("codex", "/work/app").unwrap();
        assert!(!needed(&store));
        assert!(completed(&store));

        let store = Store::open_natsu(Path::new(":memory:")).unwrap();
        store
            .save_ui_state(r#"{"projects":["/work/app"]}"#)
            .unwrap();
        assert!(!needed(&store));
        let store = Store::open_natsu(Path::new(":memory:")).unwrap();
        store.save_ui_state(r#"{"projects":[]}"#).unwrap();
        assert!(needed(&store));
    }

    #[test]
    fn desktop_archived_projects_count_as_use() {
        // Archived in the desktop app: the import keeps the raw list in
        // desktop_preferences_metadata, not in archived_projects.
        let store = Store::open_natsu(Path::new(":memory:")).unwrap();
        store
            .save_ui_state(
                r#"{"projects":[],"desktop_preferences_metadata":{"natsu.archivedProjects":"[{\"path\":\"/work/old\"}]"}}"#,
            )
            .unwrap();
        assert!(!needed(&store));

        let store = Store::open_natsu(Path::new(":memory:")).unwrap();
        store
            .save_ui_state(r#"{"desktop_preferences_metadata":{"natsu.archivedProjects":"[]"}}"#)
            .unwrap();
        assert!(needed(&store));

        let preferences = crate::desktop_preferences::DesktopPreferences::from_values(&[(
            "natsu.archivedProjects",
            serde_json::json!([{"path": "/work/old"}]),
        )]);
        let store =
            Store::open_natsu_with_preferences_for_test(Path::new(":memory:"), preferences.into())
                .unwrap();
        assert!(!needed(&store));
    }

    #[test]
    fn roots_home_and_bundles_are_not_projects() {
        for path in ["", "/", "~", "C:", "C:/", "C:\\", "/Applications/Natsu.app"] {
            assert!(!looks_like_project(path), "{path}");
        }
        if let Some(home) = crate::accounts::home() {
            assert!(!looks_like_project(&home.to_string_lossy()));
        }
        assert!(looks_like_project("/work/app"));
        assert!(looks_like_project("D:/code/natsu"));
        assert_eq!(project_name("D:/code/natsu/"), "natsu");
        assert_eq!(project_name("C:\\code\\app"), "app");
        assert_eq!(project_name("C:"), "C:");
    }
}
