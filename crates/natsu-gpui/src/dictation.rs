//! Deterministic, single-pass dictation corrections. No transcript history.
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, io::Read, path::Path};

pub(crate) const DEFAULTS: &str = "Claude Code = cloud code | claude code
Codex = code x | codex
SQLite = s q light | sql lite | sqlite
GPUI = g p u i | gpui
TypeScript = type script | typescript
JavaScript = java script | javascript
GitHub = git hub | github
worktree = work tree
useEffect = use effect | useeffect
Natsu = natsu
MCP = m c p | mcp
OpenAI = open ai | openai";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Dictionary {
    pub global: String,
    pub projects: HashMap<String, String>,
    pub extract: bool,
}
impl Default for Dictionary {
    fn default() -> Self {
        Self {
            global: DEFAULTS.into(),
            projects: HashMap::new(),
            extract: false,
        }
    }
}

pub fn valid(source: &str) -> bool {
    source.len() <= 32768
        && source.lines().all(|line| {
            let line = line.trim();
            line.is_empty()
                || line.starts_with('#')
                || line.split_once('=').is_some_and(|(out, aliases)| {
                    !out.trim().is_empty()
                        && out.len() <= 128
                        && aliases
                            .split('|')
                            .all(|a| !a.trim().is_empty() && a.len() <= 128)
                })
        })
}

fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

impl Dictionary {
    pub fn apply(&self, cwd: &str, text: &str, terms: &[String]) -> String {
        let mut rules = HashMap::new();
        for term in terms {
            let lower = term.to_ascii_lowercase();
            if lower.contains('-') {
                rules.insert(lower.replace('-', " "), term.as_str());
            }
            rules.insert(lower, term.as_str());
        }
        for source in std::iter::once(&self.global).chain(self.projects.get(cwd)) {
            if !valid(source) {
                continue;
            }
            for line in source
                .lines()
                .map(str::trim)
                .filter(|l| !l.starts_with('#'))
            {
                if let Some((out, aliases)) = line.split_once('=') {
                    for alias in aliases.split('|') {
                        rules.insert(alias.trim().to_ascii_lowercase(), out.trim());
                    }
                }
            }
        }
        let mut lengths: Vec<_> = rules.keys().map(String::len).collect();
        lengths.sort_unstable_by(|a, b| b.cmp(a));
        lengths.dedup();
        let lower = text.to_ascii_lowercase();
        let mut result = String::new();
        let mut i = 0;
        while i < text.len() {
            let first = text[i..].chars().next().unwrap();
            let hit = lengths.iter().find_map(|&n| {
                let part = lower.get(i..i + n)?;
                let out = rules.get(part)?;
                if (word(first) && lower[..i].ends_with(word))
                    || (part.ends_with(word) && lower[i + n..].starts_with(word))
                {
                    return None;
                }
                Some((n, *out))
            });
            if let Some((n, out)) = hit {
                result.push_str(out);
                i += n;
            } else {
                result.push(first);
                i += first.len_utf8();
            }
        }
        result
    }
}

// Only restore case and hyphens in complete ASCII identifiers from project data.
// Ignore hidden entries, symlinks, arbitrary file contents and ambiguous names.
pub fn discover(cwd: &str) -> Vec<String> {
    let root = Path::new(cwd);
    if !root.is_absolute() || cwd.starts_with(r"\\") || cwd.starts_with("//") {
        return vec![];
    }
    let mut names = Vec::new();
    let mut add = |name: &str| {
        if (3..=64).contains(&name.len())
            && name
                .split('-')
                .all(|part| !part.is_empty() && part.chars().all(word))
            && (name.contains(|c: char| c.is_ascii_uppercase()) || name.contains('-'))
        {
            names.push(name.to_owned());
        }
    };
    if let Some(name) = root.file_name().and_then(|s| s.to_str()) {
        add(name);
    }
    if let Some(branch) = crate::git_cache::get(cwd).and_then(|s| s.current) {
        for s in branch.split('/') {
            add(s);
        }
    }
    if let Ok(entries) = root.read_dir() {
        for entry in entries.take(256).flatten() {
            if entry.file_name().to_string_lossy().starts_with('.')
                || !entry.file_type().is_ok_and(|t| t.is_file() || t.is_dir())
            {
                continue;
            }
            let path = entry.path();
            if let Some(name) = path.file_stem().and_then(|s| s.to_str()) {
                add(name);
            }
        }
    }
    let path = root.join("package.json");
    if path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 262144)
        && let Ok(file) = std::fs::File::open(path)
        && let Ok(data) = serde_json::from_reader::<_, serde_json::Value>(file.take(262144))
    {
        for key in ["dependencies", "devDependencies", "peerDependencies"] {
            if let Some(deps) = data[key].as_object() {
                for name in deps.keys().take(256) {
                    add(name);
                }
            }
        }
    }
    names.sort();
    names.dedup();
    let mut counts = HashMap::new();
    for n in &names {
        *counts.entry(n.to_ascii_lowercase()).or_insert(0) += 1;
    }
    names.retain(|n| counts[&n.to_ascii_lowercase()] == 1);
    names
}

pub(crate) fn paths() -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .map(|dir| dir.join("Natsu Voice Trial"));
    let python = std::env::var_os("NATSU_VOICE_PYTHON")
        .map(std::path::PathBuf::from)
        .or_else(|| Some(base.as_ref()?.join("env/Scripts/python.exe")))?;
    let model = std::env::var_os("NATSU_VOICE_MODEL")
        .map(std::path::PathBuf::from)
        .or_else(|| Some(base?.join("model")))?;
    (python.is_absolute() && model.is_absolute()).then_some((python, model))
}
pub(crate) fn available() -> bool {
    cfg!(windows) && paths().is_some_and(|(python, _)| python.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_terms_are_bounded_and_local() {
        let root = std::env::temp_dir().join(format!("VoiceTerms-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("MessageBox.rs");
        let manifest = root.join("package.json");
        std::fs::write(&file, "secretToken").unwrap();
        std::fs::write(
            &manifest,
            r#"{"dependencies":{"react-dom":"1.0"},"scripts":{"HiddenCommand":"x"}}"#,
        )
        .unwrap();
        let names = discover(root.to_str().unwrap());
        assert_eq!(
            Dictionary::default().apply("", "MESSAGEBOX REACT DOM secretToken", &names),
            "MessageBox react-dom secretToken"
        );
        assert!(
            !names
                .iter()
                .any(|n| n == "secretToken" || n == "HiddenCommand")
        );
        std::fs::remove_file(file).unwrap();
        std::fs::remove_file(manifest).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn priorities_boundaries_and_single_pass() {
        let mut d = Dictionary::default();
        d.global
            .push_str("\nMyTool = tool | 工具\n# Bad = foo\nOther = MyTool\nFallback = cloud");
        d.projects.insert("one".into(), "Local = tool".into());
        let terms = ["MyAPI".to_owned(), "TOOL".to_owned()];
        assert_eq!(
            d.apply(
                "one",
                "用TOOL检查工具 cloud code MYAPI tool_box foo",
                &terms
            ),
            "用Local检查MyTool Claude Code MyAPI tool_box foo"
        );
        assert_eq!(
            d.apply("two", "tool/toolbox GPUI", &terms),
            "MyTool/toolbox GPUI"
        );
        assert!(!valid("name = ok | "));
        assert!(!valid("oops"));
    }
}
