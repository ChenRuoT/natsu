//! Each Mono keeps its files in the app's data folder, never in a repo: it
//! works in repos with full file access, so a soul kept there could be
//! rewritten outside the app's controlled CLI or by a pull request.
//!
//! ```text
//! <app data>/monos/
//! ├── index.json            from when each project had its own Mono:
//! │                         folder id → the project keys it answered for
//! └── <mono id>/
//!     ├── SOUL.md           who it is; edited by the user or at their request
//!     ├── MEMORY.md         what it has learned; loads into every turn
//!     ├── habits.json       what it does on its own, on a schedule
//!     ├── heartbeat.json    when it last checked in and what it raised
//!     └── memory/           topic notes read on demand, and archive.md
//! ```
//!
//! A Mono is not tied to a project, so its folder is named by its own id. One
//! that was a project's Mono passes that project along until its old folder
//! has moved under its id.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Where Monos lived before they had their name; moved on first use.
const LEGACY_DIR: &str = "agents";
const INDEX_FILE: &str = "index.json";
const SOUL_FILE: &str = "SOUL.md";
const MEMORY_FILE: &str = "MEMORY.md";
const MEMORY_DIR: &str = "memory";
const HABITS_FILE: &str = "habits.json";
const HEARTBEAT_FILE: &str = "heartbeat.json";
/// Larger than anything that would load: the soul and memory both have far
/// smaller prompt budgets, this only stops a runaway write.
const FILE_MAX: usize = 256 * 1024;
pub const CONFLICT: &str = "conflict";

/// Serializes index updates, so two Monos opening at once cannot both read
/// the old index and drop each other's entry.
static INDEX_LOCK: Mutex<()> = Mutex::new(());

/// All windows share this store. Keep initialization and hash-checked writes
/// serialized so only one caller can save over a version of a file.
static FILES_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Default, Serialize, Deserialize)]
struct AgentIndex {
    #[serde(default)]
    agents: Vec<AgentEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct AgentEntry {
    id: String,
    /// Project keys (normalized paths) its project's Mono answered for.
    projects: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentFile {
    /// Absent when the file does not exist yet.
    pub text: Option<String>,
    /// Hash of the text, or of "" for a missing file.
    pub hash: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentFiles {
    pub id: String,
    pub dir: String,
    /// Absent until the app seeds it; the seed needs the user's old settings.
    pub soul: Option<String>,
    pub soul_hash: String,
    pub memory: String,
    pub memory_hash: String,
    pub memory_path: String,
    /// Topic notes under memory/, by name without `.md`; not the archive.
    pub topics: Vec<String>,
}

/// One portable filename stem, shared by the tool, save and list paths.
/// The character limit must count Unicode characters; reserve room for .md.tmp
/// in a 255-byte directory entry on Unix.
pub(super) fn valid_topic_stem(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            });
    !name.is_empty()
        && name.len() <= 248
        && name.chars().count() <= 80
        && !name.starts_with('.')
        && !name.trim().is_empty()
        && !device
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_'))
}

/// The files the app reads and writes for an agent, relative to its folder:
/// SOUL.md, MEMORY.md, habits.json, heartbeat.json, or one `memory/<name>.md`. Nothing nested, nothing
/// hidden, so a path from the agent's CLI can never leave the folder.
fn resolve_file(dir: &Path, relative: &str) -> Result<PathBuf, String> {
    if [SOUL_FILE, MEMORY_FILE, HABITS_FILE, HEARTBEAT_FILE].contains(&relative) {
        return Ok(dir.join(relative));
    }
    let name = relative
        .strip_prefix("memory/")
        .and_then(|rest| rest.strip_suffix(".md"))
        .ok_or_else(|| format!("Not an agent file: {relative}"))?;
    if !valid_topic_stem(name) {
        return Err(format!("Not an agent file: {relative}"));
    }
    Ok(dir.join(MEMORY_DIR).join(format!("{name}.md")))
}

fn topics(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join(MEMORY_DIR))
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().is_file())
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let topic = name.strip_suffix(".md")?.to_string();
                    (!topic.eq_ignore_ascii_case("archive") && valid_topic_stem(&topic))
                        .then_some(topic)
                })
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

pub fn content_hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Write beside the target and rename over it, so a crash mid-write leaves
/// the old file whole. Owner-only, since memory can hold personal details.
fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;

    let temp = path.with_extension("md.tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temp)
        .map_err(|e| format!("{}: {e}", temp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // A temporary file left by an older version may have wider permissions.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("{}: {e}", temp.display()))?;
    }
    file.write_all(text.as_bytes())
        .map_err(|e| format!("{}: {e}", temp.display()))?;
    // Rename alone can publish a file whose contents are still in the OS cache.
    file.sync_all()
        .map_err(|e| format!("Cannot sync {}: {e}", temp.display()))?;
    drop(file);
    std::fs::rename(&temp, path).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn read_index(root: &Path) -> AgentIndex {
    std::fs::read_to_string(root.join(INDEX_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Outcome of checking whether a legacy per-project folder should be adopted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adoption {
    /// No index mapping matched this project (already migrated or never legacy).
    NotFound,
    /// Legacy folder was verified in place or moved into `dir`, and retired from the index.
    Adopted,
    /// The index still names a folder that is missing on disk; mapping left intact.
    MissingLegacy,
}

fn legacy_root(root: &Path) -> Option<PathBuf> {
    if root.file_name().and_then(|name| name.to_str()) != Some("monos") {
        return None;
    }
    let legacy = root.parent()?.join(LEGACY_DIR);
    (legacy != root).then_some(legacy)
}

fn is_empty_dir(path: &Path) -> bool {
    let Ok(mut entries) = std::fs::read_dir(path) else {
        return false;
    };
    entries.next().is_none()
}

/// Rename `<app data>/agents` to `<app data>/monos` when no real `monos`
/// directory exists yet, matching the Tauri backend's first-use migration.
fn ensure_root_locked(root: &Path) -> Result<(), String> {
    let Some(legacy) = legacy_root(root) else {
        return Ok(());
    };
    if !legacy.join(INDEX_FILE).is_file() {
        return Ok(());
    }
    if !root.exists() {
        return std::fs::rename(&legacy, root).map_err(|e| format!("{}: {e}", root.display()));
    }
    if root.is_dir() && is_empty_dir(root) {
        let backup = root.with_file_name(format!(".monos-empty-{}", crate::mono::new_id()));
        std::fs::rename(root, &backup).map_err(|e| format!("{}: {e}", root.display()))?;
        if let Err(err) = std::fs::rename(&legacy, root) {
            let _ = std::fs::rename(&backup, root);
            return Err(format!("{}: {err}", root.display()));
        }
        let _ = std::fs::remove_dir(&backup);
    }
    Ok(())
}

pub fn ensure_root(root: &Path) -> Result<(), String> {
    let _files_guard = FILES_LOCK.lock().map_err(|e| e.to_string())?;
    let _index_guard = INDEX_LOCK.lock().map_err(|e| e.to_string())?;
    ensure_root_locked(root)
}

fn project_matches(key: &str, project: &str) -> bool {
    key == project || crate::files::path_key(key) == crate::files::path_key(project)
}

fn is_empty_habits_json(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    serde_json::from_str::<serde_json::Value>(trimmed)
        .ok()
        .and_then(|value| value.as_array().map(|items| items.is_empty()))
        .unwrap_or(false)
}

/// True only when `dir` holds nothing beyond untouched auto-initialized files
/// (empty `MEMORY.md`, empty `memory/`, empty `habits.json`, or unmodified
/// default `SOUL.md`). Any other file or user edit returns false so we never
/// discard user data.
fn is_empty_mono_scaffold(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            return false;
        };
        let Ok(file_type) = entry.file_type() else {
            return false;
        };
        if file_type.is_symlink() {
            return false;
        }
        match name.as_str() {
            MEMORY_DIR => {
                if !file_type.is_dir() || !is_empty_dir(&path) {
                    return false;
                }
            }
            MEMORY_FILE => {
                let Ok(text) = std::fs::read_to_string(&path) else {
                    return false;
                };
                if !file_type.is_file() || !text.trim().is_empty() {
                    return false;
                }
            }
            SOUL_FILE => {
                let Ok(text) = std::fs::read_to_string(&path) else {
                    return false;
                };
                let trimmed = text.trim();
                if !file_type.is_file()
                    || (!trimmed.is_empty() && trimmed != crate::mono::DEFAULT_SOUL.trim())
                {
                    return false;
                }
            }
            HABITS_FILE => {
                let Ok(text) = std::fs::read_to_string(&path) else {
                    return false;
                };
                if !file_type.is_file() || !is_empty_habits_json(&text) {
                    return false;
                }
            }
            HEARTBEAT_FILE => {
                let Ok(text) = std::fs::read_to_string(&path) else {
                    return false;
                };
                if !file_type.is_file() || !text.trim().is_empty() {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

fn write_index(root: &Path, index: &AgentIndex) -> Result<(), String> {
    let text = serde_json::to_string_pretty(index).map_err(|e| e.to_string())?;
    let path = root.join(INDEX_FILE);
    let temp = root.join("index.json.tmp");
    std::fs::write(&temp, text).map_err(|e| format!("{}: {e}", temp.display()))?;
    std::fs::rename(&temp, &path).map_err(|e| format!("{}: {e}", path.display()))
}

/// The Mono's folder, created with an empty memory on first use. A Mono that
/// was a project's own takes over that project's folder the first time.
fn agent_dir(root: &Path, mono: &str, legacy_project: Option<&str>) -> Result<PathBuf, String> {
    if !valid_id(mono) {
        return Err("Not a Mono id".into());
    }
    let dir = root.join(mono);
    {
        let _index_guard = INDEX_LOCK.lock().map_err(|e| e.to_string())?;
        ensure_root_locked(root)?;
        if let Some(project) = legacy_project.filter(|project| !project.trim().is_empty()) {
            adopt_legacy_folder_locked(root, &dir, project)?;
        }
    }
    std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    std::fs::create_dir_all(dir.join(MEMORY_DIR)).map_err(|e| format!("{}: {e}", dir.display()))?;
    let memory = dir.join(MEMORY_FILE);
    if !memory.exists() {
        write_atomic(&memory, "")?;
    }
    Ok(dir)
}

/// Adopt a legacy per-project folder into `root/<mono>` before normal reads or
/// background scans run. Does not create an empty folder if no legacy entry exists.
pub fn adopt_legacy(root: &Path, mono: &str, project: &str) -> Result<Adoption, String> {
    if !valid_id(mono) {
        return Err("Not a Mono id".into());
    }
    let project = project.trim();
    if project.is_empty() {
        return Ok(Adoption::NotFound);
    }
    let _files_guard = FILES_LOCK.lock().map_err(|e| e.to_string())?;
    let _index_guard = INDEX_LOCK.lock().map_err(|e| e.to_string())?;
    ensure_root_locked(root)?;
    adopt_legacy_folder_locked(root, &root.join(mono), project)
}

/// Moves the folder the project's Mono had to `dir`, once, and retires its
/// index entry only after verified adoption. If both folders have user edits,
/// both are preserved and an error is returned.
fn adopt_legacy_folder_locked(root: &Path, dir: &Path, project: &str) -> Result<Adoption, String> {
    let mut roots = vec![root.to_path_buf()];
    if let Some(legacy) = legacy_root(root) {
        if legacy.join(INDEX_FILE).is_file() {
            roots.push(legacy);
        }
    }
    for index_root in roots {
        let mut index = read_index(&index_root);
        let Some(position) = index.agents.iter().position(|entry| {
            valid_id(&entry.id)
                && entry
                    .projects
                    .iter()
                    .any(|key| project_matches(key, project))
        }) else {
            continue;
        };
        let legacy = index_root.join(&index.agents[position].id);
        if legacy == dir {
            index.agents.remove(position);
            write_index(&index_root, &index)?;
            return Ok(Adoption::Adopted);
        }
        if !legacy.is_dir() {
            return Ok(Adoption::MissingLegacy);
        }
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        if !dir.exists() {
            std::fs::rename(&legacy, dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        } else if dir.is_dir() && is_empty_mono_scaffold(dir) {
            let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("mono");
            let backup = root.join(format!(".{name}-scaffold-{}", crate::mono::new_id()));
            std::fs::rename(dir, &backup).map_err(|e| format!("{}: {e}", dir.display()))?;
            if let Err(err) = std::fs::rename(&legacy, dir) {
                let _ = std::fs::rename(&backup, dir);
                return Err(format!("{}: {err}", dir.display()));
            }
            let _ = std::fs::remove_dir_all(&backup);
        } else {
            return Err(format!(
                "Legacy Mono files for {project} exist in both {} and {}; kept both folders without overwriting",
                legacy.display(),
                dir.display()
            ));
        }
        if !dir.is_dir() {
            return Err(format!(
                "Failed to verify migrated Mono folder at {}",
                dir.display()
            ));
        }
        index.agents.remove(position);
        write_index(&index_root, &index)?;
        return Ok(Adoption::Adopted);
    }
    Ok(Adoption::NotFound)
}

pub fn load(root: &Path, mono: &str, legacy_project: Option<&str>) -> Result<AgentFiles, String> {
    let _guard = FILES_LOCK.lock().map_err(|e| e.to_string())?;
    let dir = agent_dir(root, mono, legacy_project)?;
    let soul = read_optional(&dir.join(SOUL_FILE))?;
    let memory_path = dir.join(MEMORY_FILE);
    let memory = read_optional(&memory_path)?.unwrap_or_default();
    Ok(AgentFiles {
        id: mono.to_string(),
        soul_hash: content_hash(soul.as_deref().unwrap_or("")),
        soul,
        memory_hash: content_hash(&memory),
        memory,
        memory_path: memory_path.to_string_lossy().into_owned(),
        topics: topics(&dir),
        dir: dir.to_string_lossy().into_owned(),
    })
}

pub fn read(
    root: &Path,
    mono: &str,
    legacy_project: Option<&str>,
    relative: &str,
) -> Result<AgentFile, String> {
    let _guard = FILES_LOCK.lock().map_err(|e| e.to_string())?;
    if !valid_id(mono) {
        return Err("Not a Mono id".into());
    }
    let dir = root.join(mono);
    {
        let _index_guard = INDEX_LOCK.lock().map_err(|e| e.to_string())?;
        ensure_root_locked(root)?;
        if let Some(project) = legacy_project.filter(|project| !project.trim().is_empty()) {
            adopt_legacy_folder_locked(root, &dir, project)?;
        }
    }
    let path = resolve_file(&dir, relative)?;
    let text = if dir.is_dir() {
        read_optional(&path)?
    } else {
        None
    };
    Ok(AgentFile {
        hash: content_hash(text.as_deref().unwrap_or("")),
        text,
    })
}

/// Saves only over the text the editor opened, so the user never overwrites
/// what the agent wrote while they were typing. No hash means overwrite.
pub fn save(
    root: &Path,
    mono: &str,
    legacy_project: Option<&str>,
    relative: &str,
    text: &str,
    expected_hash: Option<&str>,
) -> Result<String, String> {
    if text.len() > FILE_MAX {
        return Err(format!("{relative} is too large"));
    }
    let _guard = FILES_LOCK.lock().map_err(|e| e.to_string())?;
    let dir = agent_dir(root, mono, legacy_project)?;
    let path = resolve_file(&dir, relative)?;
    if let Some(expected) = expected_hash {
        let current = read_optional(&path)?.unwrap_or_default();
        if content_hash(&current) != expected {
            return Err(CONFLICT.into());
        }
    }
    write_atomic(&path, text)?;
    Ok(content_hash(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root() -> PathBuf {
        let root = std::env::temp_dir().join(format!("mono-{}", crate::mono::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn creates_one_folder_per_mono_with_empty_memory() {
        let root = temp_root();
        let first = load(&root, "mono-a", None).unwrap();
        let again = load(&root, "mono-a", None).unwrap();
        let other = load(&root, "mono-b", None).unwrap();
        assert_eq!(first.id, "mono-a");
        assert_eq!(first.dir, again.dir);
        assert_ne!(first.dir, other.dir);
        assert_eq!(first.soul, None);
        assert_eq!(first.memory, "");
        assert!(Path::new(&first.dir).join("memory").is_dir());
        assert!(load(&root, "../x", None).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn takes_over_the_folder_its_project_had_once() {
        let root = temp_root();
        let old = root.join("old-id");
        std::fs::create_dir_all(old.join("memory")).unwrap();
        std::fs::write(old.join(MEMORY_FILE), "- kept").unwrap();
        std::fs::write(
            root.join(INDEX_FILE),
            r#"{"agents":[{"id":"old-id","projects":["/code/app"]}]}"#,
        )
        .unwrap();
        let adopted = load(&root, "mono-a", Some("/code/app")).unwrap();
        assert_eq!(adopted.memory, "- kept");
        assert!(!old.exists());
        // Another Mono naming the same project starts fresh.
        let other = load(&root, "mono-b", Some("/code/app")).unwrap();
        assert_eq!(other.memory, "");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn refuses_to_overwrite_a_changed_file() {
        let root = temp_root();
        let files = load(&root, "m", None).unwrap();
        let hash = save(
            &root,
            "m",
            None,
            MEMORY_FILE,
            "- a",
            Some(&files.memory_hash),
        )
        .unwrap();
        assert_eq!(
            save(
                &root,
                "m",
                None,
                MEMORY_FILE,
                "- b",
                Some(&files.memory_hash)
            ),
            Err(CONFLICT.into())
        );
        save(&root, "m", None, MEMORY_FILE, "- c", Some(&hash)).unwrap();
        save(&root, "m", None, SOUL_FILE, "soul", None).unwrap();
        let loaded = load(&root, "m", None).unwrap();
        assert_eq!(loaded.memory, "- c");
        assert_eq!(loaded.soul.as_deref(), Some("soul"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn writes_private_files_even_with_a_leftover_public_temp_file() {
        use std::os::unix::fs::PermissionsExt;

        let root = temp_root();
        let path = root.join(MEMORY_FILE);
        write_atomic(&path, "private memory").unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let temp = path.with_extension("md.tmp");
        std::fs::write(&temp, "leftover").unwrap();
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_atomic(&path, "new private memory").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "new private memory"
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!temp.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_habit_claims_only_save_over_a_version_once() {
        use std::sync::{Arc, Barrier};

        let root = temp_root();
        let hash = save(&root, "m", None, HABITS_FILE, "[]", None).unwrap();
        let barrier = Arc::new(Barrier::new(8));
        let claims: Vec<_> = (0..8)
            .map(|index| {
                let root = root.clone();
                let hash = hash.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let text = format!("[{{\"claimedBy\":{index}}}]");
                    barrier.wait();
                    let result = save(&root, "m", None, HABITS_FILE, &text, Some(&hash));
                    (text, result)
                })
            })
            .collect();
        let results: Vec<_> = claims
            .into_iter()
            .map(|claim| claim.join().unwrap())
            .collect();
        let winners: Vec<_> = results
            .iter()
            .filter(|(_, result)| result.is_ok())
            .collect();
        assert_eq!(winners.len(), 1);
        for (_, result) in results.iter().filter(|(_, result)| result.is_err()) {
            assert_eq!(result.as_ref().unwrap_err(), CONFLICT);
        }
        let saved = read(&root, "m", None, HABITS_FILE).unwrap();
        assert_eq!(saved.text.as_ref(), Some(&winners[0].0));
        assert_eq!(saved.hash, content_hash(&winners[0].0));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn chinese_topics_round_trip_through_memory_and_keep_path_checks() {
        use crate::mono::memory;
        let dir = tempfile::tempdir().unwrap();
        let topic = "中文项目".repeat(20);
        memory::edit(dir.path(), "m", Some(&topic), |_| Ok("记忆内容".to_owned())).unwrap();
        assert_eq!(
            load(dir.path(), "m", None).unwrap().topics,
            std::slice::from_ref(&topic)
        );
        assert_eq!(
            memory::read(dir.path(), "m", Some(&topic))
                .unwrap()
                .text
                .as_deref(),
            Some("记忆内容")
        );
        assert!(memory::topic(&format!("{topic}字")).is_err());
        for name in [
            "../越界",
            "中/文",
            "中\\文",
            "中文:附加",
            ".隐藏",
            "CON",
            "LPT¹",
            "NUL.x",
        ] {
            assert!(memory::topic(name).is_err(), "{name}");
            assert!(resolve_file(dir.path(), &format!("memory/{name}.md")).is_err());
        }
        assert!(memory::topic("archive").is_err());
    }

    #[test]
    fn reads_and_writes_topics_inside_the_folder_only() {
        let root = temp_root();
        save(&root, "m", None, "memory/releases.md", "# Releases", None).unwrap();
        save(&root, "m", None, "memory/archive.md", "- old", None).unwrap();
        let loaded = load(&root, "m", None).unwrap();
        assert_eq!(loaded.topics, vec!["releases".to_string()]);
        let topic = read(&root, "m", None, "memory/releases.md").unwrap();
        assert_eq!(topic.text.as_deref(), Some("# Releases"));
        assert_eq!(read(&root, "m", None, "memory/none.md").unwrap().text, None);
        save(&root, "m", None, "habits.json", "[]", None).unwrap();
        for path in [
            "../x.md",
            "memory/../SOUL.md",
            "memory/a/b.md",
            "memory/.hidden.md",
            "notes.md",
        ] {
            assert!(save(&root, "m", None, path, "x", None).is_err(), "{path}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn idle_habit_scan_does_not_block_later_legacy_adoption() {
        let root = temp_root();
        let old = root.join("old-id");
        std::fs::create_dir_all(old.join("memory")).unwrap();
        std::fs::write(old.join(MEMORY_FILE), "- remembered before upgrade\n").unwrap();
        std::fs::write(
            old.join(HABITS_FILE),
            r#"[{"id":"h1","name":"Daily","instructions":"Check CI","schedule":{"kind":"daily"}}]"#,
        )
        .unwrap();
        std::fs::write(
            root.join(INDEX_FILE),
            r#"{"agents":[{"id":"old-id","projects":["C:\\Code\\App"]}]}"#,
        )
        .unwrap();

        // A no-op habit scan before the Mono opens must not create an empty destination folder.
        crate::mono::habits::update(&root, "mono-a", |_| Ok(())).unwrap();
        assert!(!root.join("mono-a").exists());

        // Project-aware load adopts the folder once (matching Windows path normalization too).
        let adopted = load(&root, "mono-a", Some("c:/code/app/")).unwrap();
        assert_eq!(adopted.memory, "- remembered before upgrade\n");
        assert!(!old.exists());
        let habits = crate::mono::habits::load(&root, "mono-a").unwrap();
        assert_eq!(habits.len(), 1);
        assert_eq!(habits[0].name, "Daily");
        assert!(read_index(&root).agents.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn adopts_from_older_agents_directory_and_empty_scaffold_destinations() {
        let base = tempfile::tempdir().unwrap();
        let legacy_root = base.path().join("agents");
        let root = base.path().join("monos");
        let old = legacy_root.join("old-id");
        std::fs::create_dir_all(old.join("memory")).unwrap();
        std::fs::write(old.join(MEMORY_FILE), "- from agents dir\n").unwrap();
        std::fs::write(
            old.join(HABITS_FILE),
            r#"[{"id":"h1","name":"Morning","instructions":"Review PRs","schedule":{"kind":"daily"}}]"#,
        )
        .unwrap();
        std::fs::write(
            legacy_root.join(INDEX_FILE),
            r#"{"agents":[{"id":"old-id","projects":["/code/app"]}]}"#,
        )
        .unwrap();

        assert_eq!(
            adopt_legacy(&root, "mono-a", "/code/app").unwrap(),
            Adoption::Adopted
        );
        assert!(!legacy_root.exists());
        assert_eq!(
            load(&root, "mono-a", None).unwrap().memory,
            "- from agents dir\n"
        );
        assert_eq!(crate::mono::habits::load(&root, "mono-a").unwrap().len(), 1);

        // Also recover when an earlier build already created an empty scaffold at the destination.
        let scaffold = root.join("mono-b");
        std::fs::create_dir_all(scaffold.join("memory")).unwrap();
        std::fs::write(scaffold.join(MEMORY_FILE), "").unwrap();
        std::fs::write(scaffold.join(HABITS_FILE), "[]\n").unwrap();
        let old_b = root.join("old-b");
        std::fs::create_dir_all(old_b.join("memory")).unwrap();
        std::fs::write(old_b.join(MEMORY_FILE), "- recovered over scaffold\n").unwrap();
        std::fs::write(
            root.join(INDEX_FILE),
            r#"{"agents":[{"id":"old-b","projects":["/code/second"]}]}"#,
        )
        .unwrap();

        assert_eq!(
            adopt_legacy(&root, "mono-b", "/code/second").unwrap(),
            Adoption::Adopted
        );
        assert!(!old_b.exists());
        assert_eq!(
            load(&root, "mono-b", None).unwrap().memory,
            "- recovered over scaffold\n"
        );
        assert!(read_index(&root).agents.is_empty());
    }

    #[test]
    fn legacy_adoption_conflict_preserves_both_folders_and_index_mapping() {
        let root = temp_root();
        let old = root.join("old-id");
        let dest = root.join("mono-a");
        std::fs::create_dir_all(old.join("memory")).unwrap();
        std::fs::create_dir_all(dest.join("memory")).unwrap();
        std::fs::write(old.join(MEMORY_FILE), "- old user fact\n").unwrap();
        std::fs::write(dest.join(MEMORY_FILE), "- new user fact\n").unwrap();
        std::fs::write(
            root.join(INDEX_FILE),
            r#"{"agents":[{"id":"old-id","projects":["/code/app"]}]}"#,
        )
        .unwrap();

        let err = adopt_legacy(&root, "mono-a", "/code/app").unwrap_err();
        assert!(err.contains("/code/app"), "{err}");
        assert_eq!(
            std::fs::read_to_string(old.join(MEMORY_FILE)).unwrap(),
            "- old user fact\n"
        );
        assert_eq!(
            std::fs::read_to_string(dest.join(MEMORY_FILE)).unwrap(),
            "- new user fact\n"
        );
        // The index mapping must remain until adoption succeeds.
        assert_eq!(read_index(&root).agents.len(), 1);
        assert_eq!(read_index(&root).agents[0].id, "old-id");
        std::fs::remove_dir_all(root).unwrap();
    }
}
