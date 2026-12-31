//! Cross-session persistent multi-entry prompt stash stack (LIFO).
//!
//! Stored in the native settings sidecar (`prompt-stash`) so desktop shared
//! schemas remain untouched. Attachment files are snapshotted into
//! `<data_dir>/prompt-stash/<entry_id>/` and cleaned up on pop, delete, or
//! capacity eviction.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Maximum number of stashed prompt entries retained in the stack.
pub const MAX_STASH_ENTRIES: usize = 100;

/// Settings key used to persist the prompt stash in `Store`.
pub const SETTING_KEY: &str = "prompt-stash";

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptStashEntry {
    pub id: String,
    pub text: String,
    /// Snapshotted transport/MCP context without changing the editable text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prepared_prompt: Option<String>,
    pub attachments: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    pub created_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_session_id: Option<i64>,
}

impl PromptStashEntry {
    pub fn new(
        text: String,
        prepared_prompt: Option<String>,
        attachments: Vec<PathBuf>,
        mode: Option<String>,
        source_session_id: Option<i64>,
    ) -> Self {
        let now = crate::time::now_ms();
        let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        Self {
            id: format!("stash-{now}-{seq}"),
            text,
            prepared_prompt,
            attachments,
            mode,
            created_at: now,
            source_session_id,
        }
    }

    pub fn label(&self) -> String {
        let trimmed = self.text.trim();
        if trimmed.is_empty() {
            format!(
                "{} attachment{}",
                self.attachments.len(),
                if self.attachments.len() == 1 { "" } else { "s" }
            )
        } else {
            trimmed
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or(trimmed)
                .to_owned()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptStash {
    /// LIFO stack: index 0 is the most recently stashed entry.
    pub entries: Vec<PromptStashEntry>,
    /// Entry IDs known when this snapshot was loaded, used to merge concurrent
    /// writes from other windows without clobbering newly added entries.
    #[serde(skip)]
    base_ids: HashSet<String>,
}

impl PromptStash {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Pushes `entry` onto the top of the LIFO stack, enforcing
    /// [`MAX_STASH_ENTRIES`]. Returns any evicted oldest entries.
    pub fn push(&mut self, entry: PromptStashEntry) -> Vec<PromptStashEntry> {
        self.entries.retain(|existing| existing.id != entry.id);
        self.entries.insert(0, entry);
        if self.entries.len() > MAX_STASH_ENTRIES {
            self.entries.split_off(MAX_STASH_ENTRIES)
        } else {
            Vec::new()
        }
    }

    /// Pops and returns the most recently stashed entry.
    pub fn pop(&mut self) -> Option<PromptStashEntry> {
        if self.entries.is_empty() {
            None
        } else {
            Some(self.entries.remove(0))
        }
    }

    /// Removes and returns the entry with matching `id`.
    pub fn remove(&mut self, id: &str) -> Option<PromptStashEntry> {
        let index = self.entries.iter().position(|entry| entry.id == id)?;
        Some(self.entries.remove(index))
    }

    /// Records the current entry IDs as the merge baseline.
    pub fn mark_synced(&mut self) {
        self.base_ids = self.entries.iter().map(|entry| entry.id.clone()).collect();
    }

    /// Merges concurrent entries added to `remote` since this snapshot was
    /// loaded, enforcing [`MAX_STASH_ENTRIES`] and returning any evicted entries.
    pub fn merge_concurrent(&self, remote: &PromptStash) -> (Self, Vec<PromptStashEntry>) {
        let local_ids: HashSet<&str> = self.entries.iter().map(|entry| entry.id.as_str()).collect();
        let mut concurrent_additions: Vec<PromptStashEntry> = remote
            .entries
            .iter()
            .filter(|entry| {
                !self.base_ids.contains(&entry.id) && !local_ids.contains(entry.id.as_str())
            })
            .cloned()
            .collect();

        let mut merged_entries = self.entries.clone();
        if !concurrent_additions.is_empty() {
            // Preserve local top-of-stack order while interleaving concurrent
            // additions from other windows by `created_at` descending.
            concurrent_additions.sort_by_key(|entry| std::cmp::Reverse(entry.created_at));
            for entry in concurrent_additions {
                let pos = merged_entries
                    .iter()
                    .position(|existing| existing.created_at < entry.created_at)
                    .unwrap_or(merged_entries.len());
                merged_entries.insert(pos, entry);
            }
        }

        let evicted = if merged_entries.len() > MAX_STASH_ENTRIES {
            merged_entries.split_off(MAX_STASH_ENTRIES)
        } else {
            Vec::new()
        };

        let mut result = Self {
            entries: merged_entries,
            base_ids: HashSet::new(),
        };
        result.mark_synced();
        (result, evicted)
    }
}

fn entry_dir_name(id: &str) -> String {
    if !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        id.to_owned()
    } else {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut hash);
        format!("{:016x}", hash.finish())
    }
}

pub fn entry_snapshot_dir(data_dir: &Path, entry_id: &str) -> PathBuf {
    data_dir.join("prompt-stash").join(entry_dir_name(entry_id))
}

/// Copies an entry's attachments into `<data_dir>/prompt-stash/<entry_id>/` so
/// later edits or deletions of the original files do not affect the stashed
/// prompt.
pub fn retain_entry_attachments(
    entry: &mut PromptStashEntry,
    data_dir: Option<&Path>,
) -> Result<(), String> {
    let Some(data_dir) = data_dir else {
        return Ok(());
    };
    if entry.attachments.is_empty() {
        return Ok(());
    }
    let root = entry_snapshot_dir(data_dir, &entry.id);
    for (index, source) in entry.attachments.iter_mut().enumerate() {
        let name = source.file_name().ok_or("An attachment has no file name")?;
        let parent = root.join(index.to_string());
        let target = parent.join(name);
        if *source == target {
            continue;
        }
        if !target.exists() {
            std::fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
            let temporary = parent.join(format!(".copy-{}", crate::mono::new_id()));
            if let Err(error) = std::fs::copy(&*source, &temporary)
                .and_then(|_| std::fs::rename(&temporary, &target))
            {
                let _ = std::fs::remove_file(&temporary);
                return Err(format!("Could not retain {}: {error}", source.display()));
            }
        }
        *source = target;
    }
    Ok(())
}

/// Removes the attachment snapshot directory for a popped, deleted, or evicted
/// stash entry.
pub fn cleanup_entry_attachments(entry_id: &str, data_dir: Option<&Path>) {
    let Some(data_dir) = data_dir else {
        return;
    };
    let root = entry_snapshot_dir(data_dir, entry_id);
    let _ = std::fs::remove_dir_all(&root);
}

/// Prepares a popped/restored entry's attachments for composer use and cleans up
/// the entry's snapshot directory.
///
/// Any attachment whose file no longer exists on disk is skipped and returned
/// in the `missing` list so the UI can surface a non-blocking notice while
/// preserving the prompt text and remaining valid attachments.
///
/// Snapshot files stored under `<data_dir>/prompt-stash/<entry_id>/` are moved
/// into a temporary restored directory before `<entry_id>/` is removed so the
/// restored composer attachments remain readable.
pub fn prepare_restored_attachments(
    entry: &mut PromptStashEntry,
    data_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut valid = Vec::with_capacity(entry.attachments.len());
    let mut missing = Vec::new();
    let entry_dir = data_dir.map(|dir| entry_snapshot_dir(dir, &entry.id));

    for (index, path) in std::mem::take(&mut entry.attachments)
        .into_iter()
        .enumerate()
    {
        if !path.exists() {
            missing.push(path);
            continue;
        }
        if let (Some(data_dir), Some(snapshot_dir)) = (data_dir, entry_dir.as_ref()) {
            if path.starts_with(snapshot_dir) {
                if let Some(name) = path.file_name() {
                    let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed);
                    let restored_parent = data_dir
                        .join("prompt-stash")
                        .join(".restored")
                        .join(format!("{}-{seq}", entry_dir_name(&entry.id)))
                        .join(index.to_string());
                    let restored_target = restored_parent.join(name);
                    if std::fs::create_dir_all(&restored_parent).is_ok()
                        && std::fs::copy(&path, &restored_target).is_ok()
                    {
                        valid.push(restored_target);
                        continue;
                    }
                }
            }
        }
        valid.push(path);
    }

    entry.attachments = valid;
    cleanup_entry_attachments(&entry.id, data_dir);
    missing
}

impl crate::store::Store {
    /// Loads the latest cross-session prompt stash stack from durable storage.
    pub fn prompt_stash(&self) -> Result<PromptStash, String> {
        let mut stash: PromptStash = self
            .fresh_setting(SETTING_KEY)?
            .map(|raw| serde_json::from_str(&raw).map_err(|e| e.to_string()))
            .transpose()?
            .unwrap_or_default();
        if stash.entries.len() > MAX_STASH_ENTRIES {
            stash.entries.truncate(MAX_STASH_ENTRIES);
        }
        stash.mark_synced();
        Ok(stash)
    }

    /// Saves the prompt stash stack, merging any entries concurrently pushed by
    /// other windows and cleaning up attachment snapshots for entries evicted
    /// beyond [`MAX_STASH_ENTRIES`].
    pub fn save_prompt_stash(&self, stash: &PromptStash) -> Result<(), String> {
        let remote = self.prompt_stash()?;
        let (merged, evicted) = stash.merge_concurrent(&remote);
        let serialized = serde_json::to_string(&merged).map_err(|e| e.to_string())?;
        self.save_setting(SETTING_KEY, &serialized)?;
        for entry in evicted {
            cleanup_entry_attachments(&entry.id, self.data_dir());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    #[test]
    fn lifo_push_pop_and_remove_ordering() {
        let mut stash = PromptStash::default();
        let first = PromptStashEntry {
            id: "e1".into(),
            text: "first prompt".into(),
            created_at: 100,
            ..Default::default()
        };
        let second = PromptStashEntry {
            id: "e2".into(),
            text: "second prompt".into(),
            created_at: 200,
            ..Default::default()
        };
        let third = PromptStashEntry {
            id: "e3".into(),
            text: "third prompt".into(),
            created_at: 300,
            ..Default::default()
        };

        assert!(stash.push(first).is_empty());
        assert!(stash.push(second).is_empty());
        assert!(stash.push(third).is_empty());
        assert_eq!(stash.len(), 3);

        assert_eq!(stash.pop().unwrap().id, "e3");
        assert_eq!(stash.remove("e1").unwrap().id, "e1");
        assert_eq!(stash.pop().unwrap().id, "e2");
        assert!(stash.is_empty());
        assert!(stash.pop().is_none());
    }

    #[test]
    fn capacity_cap_evicts_oldest_and_cleans_up_attachment_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("natsu.db");
        let store = Store::open(&db).unwrap();
        let data_dir = store.data_dir().unwrap();

        let source = dir.path().join("note.txt");
        std::fs::write(&source, "hello attachment").unwrap();

        let mut stash = PromptStash::default();
        let mut oldest = PromptStashEntry {
            id: "stash-0".into(),
            text: "oldest".into(),
            attachments: vec![source.clone()],
            created_at: 1,
            ..Default::default()
        };
        retain_entry_attachments(&mut oldest, Some(data_dir)).unwrap();
        let oldest_snapshot = oldest.attachments[0].clone();
        assert!(oldest_snapshot.exists());
        assert!(oldest_snapshot.starts_with(entry_snapshot_dir(data_dir, "stash-0")));
        stash.push(oldest);

        for i in 1..=MAX_STASH_ENTRIES {
            let evicted = stash.push(PromptStashEntry {
                id: format!("stash-{i}"),
                text: format!("prompt {i}"),
                created_at: (i + 1) as u64,
                ..Default::default()
            });
            for entry in evicted {
                cleanup_entry_attachments(&entry.id, Some(data_dir));
            }
        }

        assert_eq!(stash.len(), MAX_STASH_ENTRIES);
        assert_eq!(stash.entries.first().unwrap().id, "stash-100");
        assert_eq!(stash.entries.last().unwrap().id, "stash-1");
        assert!(
            !entry_snapshot_dir(data_dir, "stash-0").exists(),
            "evicted entry snapshot directory must be cleaned up"
        );
    }

    #[test]
    fn attachment_snapshot_survives_original_deletion_and_cleans_up_on_restore() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        let original = dir.path().join("diagram.png");
        std::fs::write(&original, b"png-bytes").unwrap();

        let mut entry = PromptStashEntry {
            id: "stash-img".into(),
            text: "check diagram".into(),
            attachments: vec![original.clone()],
            created_at: 42,
            ..Default::default()
        };
        retain_entry_attachments(&mut entry, Some(&data_dir)).unwrap();
        let snapshot_path = entry.attachments[0].clone();
        assert_ne!(snapshot_path, original);

        // Delete original file after stashing.
        std::fs::remove_file(&original).unwrap();
        assert!(snapshot_path.exists());

        // Restore prepares a readable copy and removes the stash entry snapshot dir.
        let missing = prepare_restored_attachments(&mut entry, Some(&data_dir));
        assert!(missing.is_empty());
        assert_eq!(entry.attachments.len(), 1);
        assert_eq!(std::fs::read(&entry.attachments[0]).unwrap(), b"png-bytes");
        assert!(!entry_snapshot_dir(&data_dir, "stash-img").exists());
    }

    #[test]
    fn store_round_trip_and_multi_window_merge_in_sidecar_db() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("natsu.db");

        // Open two independent Store instances pointing at the same shared DB
        // (simulating two concurrent windows).
        let window_a = Store::open_natsu(&db_path).unwrap();
        let window_b = Store::open_natsu(&db_path).unwrap();

        let mut stash_a = window_a.prompt_stash().unwrap();
        let mut stash_b = window_b.prompt_stash().unwrap();

        stash_a.push(PromptStashEntry {
            id: "from-a".into(),
            text: "window A prompt".into(),
            prepared_prompt: Some("MCP context: docs\n\nwindow A prompt".into()),
            mode: Some("plan".into()),
            created_at: 1000,
            source_session_id: Some(1),
            ..Default::default()
        });
        window_a.save_prompt_stash(&stash_a).unwrap();

        // Window B still holds its older snapshot and pushes a different entry.
        stash_b.push(PromptStashEntry {
            id: "from-b".into(),
            text: "window B prompt".into(),
            created_at: 2000,
            source_session_id: Some(2),
            ..Default::default()
        });
        window_b.save_prompt_stash(&stash_b).unwrap();

        // Re-reading from either window sees both entries without clobbering.
        let reloaded_a = window_a.prompt_stash().unwrap();
        assert_eq!(reloaded_a.len(), 2);
        assert_eq!(reloaded_a.entries[0].id, "from-b");
        assert_eq!(reloaded_a.entries[1].id, "from-a");
        assert_eq!(
            reloaded_a.entries[1].prepared_prompt.as_deref(),
            Some("MCP context: docs\n\nwindow A prompt")
        );
        assert_eq!(reloaded_a.entries[1].mode.as_deref(), Some("plan"));

        // Deleting an entry that was in base_ids removes it cleanly.
        let mut after_delete = reloaded_a;
        after_delete.remove("from-a");
        window_a.save_prompt_stash(&after_delete).unwrap();

        let final_b = window_b.prompt_stash().unwrap();
        assert_eq!(final_b.len(), 1);
        assert_eq!(final_b.entries[0].id, "from-b");
    }
}
