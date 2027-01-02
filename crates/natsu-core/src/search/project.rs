//! Project content search ported from the Tauri search service.
use crate::files::{
    document::{decode_text, TextEncoding, MAX_TEXT_BYTES},
    list_project_files_with_status, ProjectFile,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Component, Path};
use std::sync::atomic::{AtomicBool, Ordering};
const MAX_MATCHES: usize = 500;
const MAX_GIT_GREP_BYTES: usize = 4 * 1024 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchOptions {
    pub cwd: String,
    pub query: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub whole_word: bool,
    #[serde(default)]
    pub regex: bool,
    pub include: Option<String>,
    pub exclude: Option<String>,
    #[serde(default)]
    pub search_id: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SearchMatch {
    pub path: String,
    pub relative: String,
    pub line: u32,
    pub column: u32,
    pub preview: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub matches: Vec<SearchMatch>,
    pub truncated: bool,
}

/// Byte ranges for the first highlighted match in each project-search preview.
/// Compile once for the complete result set, away from the UI's paint path.
pub fn preview_ranges(
    matches: &[SearchMatch],
    options: &SearchOptions,
) -> Vec<Option<std::ops::Range<usize>>> {
    let matcher = line_matcher(options, options.query.trim()).ok();
    matches
        .iter()
        .map(|m| {
            matcher
                .as_ref()?
                .find(m.preview.trim_end())
                .map(|found| found.range())
        })
        .collect()
}

pub fn search_project(
    root: &Path,
    options: &SearchOptions,
    cancel: &AtomicBool,
) -> Result<SearchResult, String> {
    if crate::files::remote::is_remote(root) {
        if options.query.trim().is_empty() || cancel.load(Ordering::Acquire) {
            return Ok(SearchResult {
                matches: Vec::new(),
                truncated: false,
            });
        }
        let mut options = serde_json::to_value(options).map_err(|error| error.to_string())?;
        options["cwd"] = serde_json::json!(root);
        let result = crate::files::remote::command(
            "search_project",
            serde_json::json!({"options":options}),
        )?;
        return Ok(if cancel.load(Ordering::Acquire) {
            SearchResult {
                matches: Vec::new(),
                truncated: false,
            }
        } else {
            result
        });
    }
    let expanded = crate::scm::expand_home(root);
    let root = expanded.as_path();
    let query = options.query.trim();
    if query.is_empty() || cancel.load(Ordering::Acquire) || !crate::files::is_indexable_root(root)
    {
        return Ok(SearchResult {
            matches: Vec::new(),
            truncated: false,
        });
    }

    if let Some(result) = git_grep(root, options, query, cancel) {
        return Ok(result);
    }

    scan_files(root, options, query, cancel)
}

fn git_grep(
    root: &Path,
    options: &SearchOptions,
    query: &str,
    cancel: &AtomicBool,
) -> Option<SearchResult> {
    git_grep_capped(root, options, query, MAX_GIT_GREP_BYTES, cancel)
}

fn git_grep_capped(
    root: &Path,
    options: &SearchOptions,
    query: &str,
    max_bytes: usize,
    cancel: &AtomicBool,
) -> Option<SearchResult> {
    // Match the filename index, and keep binary diagnostics out of the NUL-delimited records.
    let mut args = ["grep", "--untracked", "-I", "-z", "-n"]
        .map(String::from)
        .to_vec();
    if !options.case_sensitive {
        args.push("-i".to_string());
    }
    if options.whole_word {
        args.push("-w".to_string());
    }
    args.push(if options.regex { "-E" } else { "-F" }.to_string());
    args.push("-e".to_string());
    args.push(query.to_string());

    // Terminate option parsing so an include glob starting with `-` is treated
    // as a pathspec instead of a git grep flag.
    args.push("--".to_string());
    args.extend(pathspecs(&options.include, &options.exclude));

    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (mut raw, mut truncated) =
        match crate::files::git_output_capped(root, &args, max_bytes, Some(cancel)) {
            Some(output) => output,
            None if cancel.load(Ordering::Acquire) => {
                return Some(SearchResult {
                    matches: Vec::new(),
                    truncated: false,
                });
            }
            None => return None,
        };
    if truncated {
        // The cap can land inside a match record. Keep only complete lines so the
        // parser never invents a match from a partial path, number, or preview.
        if let Some(line_end) = raw.iter().rposition(|byte| *byte == b'\n') {
            raw.truncate(line_end + 1);
        } else {
            raw.clear();
        }
    }

    let matcher = line_matcher(options, query).ok();
    let mut encoded = BTreeSet::new();
    let mut matches = Vec::new();
    let mut offset = 0;
    while offset < raw.len() {
        let Some((path_bytes, next)) = read_until(&raw[offset..], 0) else {
            break;
        };
        offset += next;
        if path_bytes.is_empty() {
            continue;
        }

        let Some((line_bytes, next)) = read_until(&raw[offset..], 0) else {
            break;
        };
        offset += next;

        let line_end = raw[offset..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|index| offset + index)
            .unwrap_or(raw.len());
        let preview_bytes = &raw[offset..line_end];
        offset = line_end + (usize::from(line_end < raw.len()));

        let relative =
            crate::scm::path_to_js(Path::new(String::from_utf8_lossy(path_bytes).as_ref()));
        let line = std::str::from_utf8(line_bytes)
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(1);
        // An ASCII term can also match a GBK line. Decode the whole file
        // before trusting the match, since it may be part of a multi-byte character.
        let Ok(preview) = std::str::from_utf8(preview_bytes) else {
            encoded.insert(relative);
            continue;
        };
        let preview = if line == 1 {
            preview.trim_start_matches('\u{feff}')
        } else {
            preview
        };
        let preview = preview.trim_end_matches('\r').to_owned();
        let path = crate::scm::path_to_js(&root.join(&relative));
        let column = matcher
            .as_ref()
            .and_then(|m| find_with_matcher(&preview, m, options.whole_word))
            .unwrap_or(1);
        if matches.len() == MAX_MATCHES {
            truncated = true;
            break;
        }
        matches.push(SearchMatch {
            path,
            relative,
            line,
            column,
            preview,
        });
    }

    let mut result = SearchResult { matches, truncated };
    if !truncated && !cancel.load(Ordering::Acquire) {
        // Git's -I deliberately skips UTF-16, and the UTF-8 query cannot
        // match GBK bytes. Probe UTF-16 BOM headers via `git ls-files` and
        // run `-I` GBK grep only for non-ASCII queries so binary files are
        // never full-scanned.
        let (paths, limited) = match encoded_candidates(root, options, query, cancel) {
            Some(found) => found,
            None if cancel.load(Ordering::Acquire) => return Some(SearchResult::default()),
            None => return None,
        };
        encoded.extend(paths);
        result.truncated |= limited;
        if !encoded.is_empty() {
            let matcher = matcher?;
            for relative in encoded {
                if cancel.load(Ordering::Acquire) {
                    return Some(SearchResult::default());
                }
                if !Path::new(&relative)
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)))
                {
                    continue;
                }
                let path = crate::scm::path_to_js(&root.join(&relative));
                let file = ProjectFile {
                    path,
                    relative,
                    name: String::new(),
                };
                if !result.scan_text(&file, &matcher, options.whole_word, true, cancel) {
                    break;
                }
            }
        }
    }
    if cancel.load(Ordering::Acquire) {
        return Some(SearchResult::default());
    }
    Some(result)
}

fn encoded_candidates(
    root: &Path,
    options: &SearchOptions,
    query: &str,
    cancel: &AtomicBool,
) -> Option<(Vec<String>, bool)> {
    let specs = pathspecs(&options.include, &options.exclude);
    let (mut paths, mut limited) = utf16_bom_candidates(root, &specs, cancel)?;
    if cancel.load(Ordering::Acquire) {
        return Some((Vec::new(), false));
    }
    let (gbk_paths, gbk_limited) = gbk_candidates(root, &specs, options.regex, query, cancel)?;
    paths.extend(gbk_paths);
    limited |= gbk_limited;
    Some((paths, limited))
}

fn utf16_bom_candidates(
    root: &Path,
    specs: &[String],
    cancel: &AtomicBool,
) -> Option<(Vec<String>, bool)> {
    let mut args = vec!["ls-files", "-co", "--exclude-standard", "-z", "--"];
    args.extend(specs.iter().map(String::as_str));
    let (raw, mut limited) =
        crate::files::git_output_capped(root, &args, MAX_GIT_GREP_BYTES, Some(cancel))?;
    let mut paths = Vec::new();
    for entry in raw.split_inclusive(|b| *b == 0) {
        if cancel.load(Ordering::Acquire) {
            return Some((Vec::new(), false));
        }
        let Some(path_bytes) = entry.strip_suffix(&[0]) else {
            continue;
        };
        let Ok(path_str) = std::str::from_utf8(path_bytes) else {
            continue;
        };
        let relative = crate::scm::path_to_js(Path::new(path_str));
        if !Path::new(&relative)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        {
            continue;
        }
        let full_path = root.join(&relative);
        let meta = match std::fs::symlink_metadata(&full_path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                limited = true;
                continue;
            }
        };
        if !meta.is_file() || meta.len() < 2 {
            continue;
        }
        let mut bom = [0u8; 2];
        match std::fs::File::open(&full_path).and_then(|mut file| read_up_to(&mut file, &mut bom)) {
            Ok(2) if bom == [0xff, 0xfe] || bom == [0xfe, 0xff] => paths.push(relative),
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => limited = true,
        }
    }
    Some((paths, limited))
}

fn gbk_candidates(
    root: &Path,
    specs: &[String],
    regex: bool,
    query: &str,
    cancel: &AtomicBool,
) -> Option<(Vec<String>, bool)> {
    let mut patterns = Vec::new();
    // One non-ASCII character suffices for a literal. For a regex include
    // alternatives as well. The actual match is always checked after decoding.
    for ch in query.chars().filter(|ch| !ch.is_ascii()) {
        let mut buf = [0; 4];
        let (bytes, _, invalid) = encoding_rs::GBK.encode(ch.encode_utf8(&mut buf));
        if !invalid {
            patterns.extend_from_slice(&bytes);
            patterns.push(b'\n');
        }
        if !regex || patterns.len() >= 500 {
            break;
        }
    }
    if patterns.is_empty() {
        return Some((Vec::new(), false));
    }
    let mut args = vec![
        "grep",
        "--untracked",
        "-I",
        "-l",
        "-z",
        "-F",
        "-f",
        "-",
        "--",
    ];
    args.extend(specs.iter().map(String::as_str));
    let (raw, limited) = crate::files::git_output_with_input(
        root,
        &args,
        MAX_GIT_GREP_BYTES,
        Some(cancel),
        &patterns,
    )?;
    let paths = raw
        .split_inclusive(|b| *b == 0)
        .filter_map(|bytes| std::str::from_utf8(bytes.strip_suffix(&[0])?).ok())
        .map(|s| crate::scm::path_to_js(Path::new(s)))
        .collect();
    Some((paths, limited))
}

fn read_up_to(file: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    use std::io::Read;
    let mut total = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(read) => total += read,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(total)
}

fn read_until(bytes: &[u8], delimiter: u8) -> Option<(&[u8], usize)> {
    let end = bytes.iter().position(|byte| *byte == delimiter)?;
    Some((&bytes[..end], end + 1))
}

fn scan_files(
    root: &Path,
    options: &SearchOptions,
    query: &str,
    cancel: &AtomicBool,
) -> Result<SearchResult, String> {
    let (files, truncated) = list_project_files_with_status(&root.to_string_lossy(), Some(cancel))?;
    let include = glob_tokens(&options.include);
    let exclude = glob_tokens(&options.exclude);
    let matcher = line_matcher(options, query)?;
    let mut result = SearchResult {
        truncated,
        ..Default::default()
    };

    for file in files {
        if cancel.load(Ordering::Acquire) {
            return Ok(SearchResult::default());
        }
        if matches_pathspec(&file.relative, &include, &exclude)
            && !result.scan_text(&file, &matcher, options.whole_word, false, cancel)
        {
            break;
        }
    }
    Ok(if cancel.load(Ordering::Acquire) {
        SearchResult::default()
    } else {
        result
    })
}

impl SearchResult {
    fn scan_text(
        &mut self,
        file: &ProjectFile,
        matcher: &regex::Regex,
        whole_word: bool,
        encoded_only: bool,
        cancel: &AtomicBool,
    ) -> bool {
        use std::io::Read;
        let Ok(meta) = std::fs::symlink_metadata(&file.path) else {
            self.truncated = true;
            return true;
        };
        if !meta.is_file() {
            return true;
        }
        const PROBE_BYTES: usize = 8192;
        let oversized = meta.len() > MAX_TEXT_BYTES as u64;
        let Ok(mut handle) = std::fs::File::open(&file.path) else {
            self.truncated = true;
            return true;
        };
        let mut bytes = Vec::new();
        if oversized || encoded_only {
            // Inspect an 8 KiB prefix first so oversized or mistakenly queued
            // binary files are rejected without reading MAX_TEXT_BYTES.
            if handle
                .by_ref()
                .take(PROBE_BYTES as u64)
                .read_to_end(&mut bytes)
                .is_err()
            {
                self.truncated = true;
                return true;
            }
            let looks_text = bytes.starts_with(b"\xff\xfe")
                || bytes.starts_with(b"\xfe\xff")
                || !bytes.contains(&0);
            if oversized {
                self.truncated |= looks_text;
                return true;
            }
            if encoded_only && !looks_text {
                return true;
            }
            if bytes.len() == PROBE_BYTES {
                let remaining = (MAX_TEXT_BYTES + 1 - bytes.len()) as u64;
                if handle.take(remaining).read_to_end(&mut bytes).is_err() {
                    self.truncated = true;
                    return true;
                }
            }
        } else if handle
            .take(MAX_TEXT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            self.truncated = true;
            return true;
        }
        if bytes.len() > MAX_TEXT_BYTES {
            self.truncated |= bytes.starts_with(b"\xff\xfe")
                || bytes.starts_with(b"\xfe\xff")
                || !bytes.contains(&0);
            return true;
        }
        let Ok((content, encoding)) = decode_text(&bytes) else {
            return true;
        };
        if encoded_only {
            if matches!(encoding, TextEncoding::Utf8 | TextEncoding::Utf8Bom) {
                return true;
            }
            // A GBK file can have some entirely ASCII lines already found by Git.
            self.matches.retain(|m| m.relative != file.relative);
        }
        let normalized;
        let content = if content.contains('\r') {
            normalized = content.replace("\r\n", "\n").replace('\r', "\n");
            &normalized
        } else {
            content.as_ref()
        };
        for (index, line) in content.lines().enumerate() {
            if cancel.load(Ordering::Acquire) {
                return false;
            }
            if let Some(column) = find_with_matcher(line, matcher, whole_word) {
                if self.matches.len() == MAX_MATCHES {
                    self.truncated = true;
                    return false;
                }
                self.matches.push(SearchMatch {
                    path: file.path.clone(),
                    relative: file.relative.clone(),
                    line: (index + 1) as u32,
                    column,
                    preview: line.to_owned(),
                });
            }
        }
        true
    }
}

fn line_matcher(options: &SearchOptions, query: &str) -> Result<regex::Regex, String> {
    let pattern = if options.regex {
        query.to_owned()
    } else {
        regex::escape(query)
    };
    regex::RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .build()
        .map_err(|e| e.to_string())
}

fn find_with_matcher(line: &str, matcher: &regex::Regex, whole_word: bool) -> Option<u32> {
    let result = matcher
        .find_iter(line)
        .find(|m| !whole_word || is_word_boundary(line, m.start(), m.len()))
        .map(|m| (line[..m.start()].chars().count() + 1) as u32);
    result
}

fn is_word_boundary(line: &str, start: usize, len: usize) -> bool {
    let word = |ch: char| ch.is_alphanumeric() || ch == '_';
    !line[..start].chars().next_back().is_some_and(word)
        && !line[start + len..].chars().next().is_some_and(word)
}

fn glob_tokens(value: &Option<String>) -> Vec<String> {
    value
        .as_deref()
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn matches_pathspec(relative: &str, include: &[String], exclude: &[String]) -> bool {
    if !include.is_empty() && !include.iter().any(|glob| glob_match(glob, relative)) {
        return false;
    }
    !exclude.iter().any(|glob| glob_match(glob, relative))
}

fn glob_match(glob: &str, path: &str) -> bool {
    let glob = glob.trim_start_matches("./");
    if glob.contains('*') || glob.contains('?') {
        if let Some(prefix) = glob.strip_suffix('*') {
            let prefix = prefix.trim_end_matches('/');
            return path == prefix || path.starts_with(&format!("{prefix}/"));
        }
        if let Some(suffix) = glob.strip_prefix('*') {
            let suffix = suffix.trim_start_matches('/');
            return path.ends_with(suffix) || path.contains(suffix);
        }
        return path.contains(glob.trim_matches('*'));
    }
    path == glob || path.starts_with(&format!("{glob}/"))
}

fn pathspecs(include: &Option<String>, exclude: &Option<String>) -> Vec<String> {
    let mut specs = glob_tokens(include);
    for glob in glob_tokens(exclude) {
        specs.push(format!(":(exclude){glob}"));
    }
    specs
}

#[cfg(test)]
mod tests {
    use super::*;
    fn options(query: &str) -> SearchOptions {
        SearchOptions {
            cwd: String::new(),
            query: query.into(),
            case_sensitive: false,
            whole_word: false,
            regex: false,
            include: None,
            exclude: None,
            search_id: String::new(),
        }
    }
    fn git(root: &Path, args: &[&str]) {
        assert!(std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap()
            .status
            .success());
    }
    #[test]
    fn fallback_finds_literal_content_and_unicode_columns_and_skips_binary() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("notes.txt"), "first\né🙂 Needle.*\n").unwrap();
        std::fs::write(dir.path().join("binary"), b"\0Needle.*").unwrap();
        let result =
            search_project(dir.path(), &options("needle.*"), &AtomicBool::new(false)).unwrap();
        assert_eq!(result.matches.len(), 1);
        assert_eq!((result.matches[0].line, result.matches[0].column), (2, 4));
        assert!(!result.truncated);
        assert!(
            search_project(dir.path(), &options("absent"), &AtomicBool::new(false))
                .unwrap()
                .matches
                .is_empty()
        );
        assert!(
            search_project(dir.path(), &options("needle"), &AtomicBool::new(true))
                .unwrap()
                .matches
                .is_empty()
        );
    }
    #[test]
    fn git_search_honors_filters_and_never_parses_partial_records_at_cap() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "--quiet"]);
        std::fs::write(dir.path().join("many.txt"), "needle\n".repeat(2000)).unwrap();
        std::fs::write(dir.path().join("other.rs"), "needle\n").unwrap();
        git(dir.path(), &["add", "."]);
        let cancel = AtomicBool::new(false);
        let mut opts = options("needle");
        opts.include = Some("*.rs".into());
        let found = search_project(dir.path(), &opts, &cancel).unwrap();
        assert_eq!(found.matches.len(), 1);
        assert_eq!(found.matches[0].relative, "other.rs");
        let capped =
            git_grep_capped(dir.path(), &options("needle"), "needle", 256, &cancel).unwrap();
        assert!(capped.truncated);
        assert!(!capped.matches.is_empty());
        assert!(capped
            .matches
            .iter()
            .all(|m| m.preview == "needle" && m.line > 0));
        let limited = search_project(dir.path(), &options("needle"), &cancel).unwrap();
        assert_eq!(limited.matches.len(), 500);
        assert!(limited.truncated);
        assert!(search_project(dir.path(), &options("nothing"), &cancel)
            .unwrap()
            .matches
            .is_empty());
    }
    #[test]
    fn git_matches_new_and_tracked_files_without_binary_diagnostics_or_ignored_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "--quiet"]);
        std::fs::write(root.join("a.bin"), b"\0needle\n").unwrap();
        std::fs::write(root.join("b.txt"), "needle").unwrap();
        git(root, &["add", "."]);
        std::fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
        std::fs::write(root.join("ignored.txt"), "needle").unwrap();
        std::fs::write(root.join("new file.txt"), "my needle").unwrap();
        let cancel = AtomicBool::new(false);
        let found = git_grep(root, &options("needle"), "needle", &cancel).unwrap();
        assert_eq!(
            found
                .matches
                .iter()
                .map(|m| (m.relative.as_str(), m.column))
                .collect::<Vec<_>>(),
            vec![("b.txt", 1), ("new file.txt", 4)]
        );
        assert!(!found.truncated);
    }

    #[test]
    fn git_and_plain_folders_search_bom_text_and_gbk_with_unicode_columns() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let text = "needle\r\n前缀中文 needle\r后缀";
        for (file, little) in [("le.txt", true), ("be.txt", false)] {
            let bytes = "\u{feff}"
                .encode_utf16()
                .chain(text.encode_utf16())
                .flat_map(|u| {
                    if little {
                        u.to_le_bytes()
                    } else {
                        u.to_be_bytes()
                    }
                })
                .collect::<Vec<_>>();
            std::fs::write(root.join(file), bytes).unwrap();
        }
        std::fs::write(root.join("gbk.txt"), encoding_rs::GBK.encode(text).0).unwrap();
        let cancel = AtomicBool::new(false);
        for git_repo in [false, true] {
            if git_repo {
                git(root, &["init", "--quiet"]);
                git(root, &["add", "be.txt"]);
                std::fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
                std::fs::copy(root.join("le.txt"), root.join("ignored.txt")).unwrap();
            }
            let search = |opts: SearchOptions| {
                if git_repo {
                    git_grep(root, &opts, &opts.query, &cancel).unwrap()
                } else {
                    search_project(root, &opts, &cancel).unwrap()
                }
            };
            let found = search(options("中文"));
            assert_eq!(found.matches.len(), 3, "{found:?}");
            assert!(found
                .matches
                .iter()
                .all(|m| (m.line, m.column, m.preview.as_str()) == (2, 3, "前缀中文 needle")));
            assert_eq!(search(options("needle")).matches.len(), 6);
            let mut opts = options("中.");
            opts.regex = true;
            opts.exclude = Some("be.txt".into());
            assert_eq!(search(opts).matches.len(), 2);
        }
    }

    #[test]
    fn missing_or_oversized_text_limits_results_even_with_no_matches() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let cancel = AtomicBool::new(false);
        let opts = options("needle");
        let run = || search_project(root, &opts, &cancel).unwrap();
        let binary = root.join("image.bin");
        std::fs::write(&binary, b"\0image\xff\xfe").unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&binary)
            .unwrap()
            .set_len(MAX_TEXT_BYTES as u64 + 10)
            .unwrap();
        assert!(!run().truncated);
        let utf16 = root.join("note.txt");
        let text = "\u{feff}needle"
            .encode_utf16()
            .chain(std::iter::repeat_n(32, MAX_TEXT_BYTES / 2))
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        std::fs::write(&utf16, text).unwrap();
        for git_repo in [false, true] {
            if git_repo {
                git(root, &["init", "--quiet"]);
            }
            let result = run();
            assert!(result.truncated);
            assert!(result.matches.is_empty());
        }
        std::fs::remove_file(utf16).unwrap();
        assert!(!run().truncated);
        let missing = ProjectFile {
            path: crate::scm::path_to_js(&root.join("gone.txt")),
            relative: "gone.txt".into(),
            name: "gone.txt".into(),
        };
        let mut result = SearchResult::default();
        assert!(result.scan_text(
            &missing,
            &line_matcher(&opts, &opts.query).unwrap(),
            false,
            false,
            &cancel
        ));
        assert!(result.truncated);
    }

    #[test]
    fn exactly_the_match_budget_is_not_truncated() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "--quiet"]);
        std::fs::write(dir.path().join("many.txt"), "needle\n".repeat(MAX_MATCHES)).unwrap();
        let result =
            search_project(dir.path(), &options("needle"), &AtomicBool::new(false)).unwrap();
        assert_eq!(result.matches.len(), MAX_MATCHES);
        assert!(!result.truncated);
    }

    #[test]
    fn whole_word_unicode_does_not_slice_inside_utf8() {
        let mut opts = options("é");
        opts.whole_word = true;
        assert_eq!(
            find_with_matcher("café é!", &line_matcher(&opts, "é").unwrap(), true),
            Some(6)
        );
    }

    #[test]
    fn git_encoded_candidates_skips_binaries_deleted_tracked_files_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "--quiet"]);

        let gbk_needle = encoding_rs::GBK.encode("中文").0.into_owned();
        // Large pseudo-random binary files containing UTF-16 BOM markers, NULs,
        // and GBK byte sequences inside the payload (not at offset 0).
        for idx in 0..4u8 {
            let mut bin = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, idx];
            bin.extend_from_slice(b"\xff\xfe");
            bin.extend_from_slice(b"\xfe\xff");
            bin.extend_from_slice(&gbk_needle);
            bin.extend_from_slice(b"needle\0");
            bin.resize(64 * 1024, idx.wrapping_mul(37).wrapping_add(1));
            std::fs::write(root.join(format!("asset_{idx}.bin")), &bin).unwrap();
        }

        // UTF-16LE (> 8 KiB to exercise the two-stage read in scan_text) and UTF-16BE.
        let padding = "x".repeat(5000);
        let le_text = format!("{padding}\n前缀中文 needle\n");
        let be_text = "前缀中文 needle\n";
        let encode_utf16 = |text: &str, little: bool| -> Vec<u8> {
            "\u{feff}"
                .encode_utf16()
                .chain(text.encode_utf16())
                .flat_map(|u| {
                    if little {
                        u.to_le_bytes()
                    } else {
                        u.to_be_bytes()
                    }
                })
                .collect()
        };
        std::fs::write(root.join("le.txt"), encode_utf16(&le_text, true)).unwrap();
        std::fs::write(root.join("be.txt"), encode_utf16(be_text, false)).unwrap();
        std::fs::write(
            root.join("gbk.txt"),
            encoding_rs::GBK.encode("前缀中文 needle\n").0,
        )
        .unwrap();

        // Ignored UTF-16 and GBK files must stay excluded.
        std::fs::write(root.join(".gitignore"), "ignored_*.txt\n").unwrap();
        std::fs::write(
            root.join("ignored_le.txt"),
            encode_utf16("前缀中文 needle\n", true),
        )
        .unwrap();
        std::fs::write(
            root.join("ignored_gbk.txt"),
            encoding_rs::GBK.encode("前缀中文 needle\n").0,
        )
        .unwrap();

        // Tracked file deleted from working tree (still present in Git index).
        let deleted = root.join("deleted.txt");
        std::fs::write(&deleted, encode_utf16("needle\n", true)).unwrap();
        git(root, &["add", "asset_0.bin", "be.txt", "deleted.txt"]);
        std::fs::remove_file(&deleted).unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("le.txt"), root.join("link_le.txt")).unwrap();
        }

        let cancel = AtomicBool::new(false);

        // Pure ASCII query: only UTF-16 BOM files are candidates; 0 binary false positives.
        let (ascii_candidates, ascii_limited) =
            encoded_candidates(root, &options("needle"), "needle", &cancel).unwrap();
        assert!(!ascii_limited);
        let ascii_set: BTreeSet<_> = ascii_candidates.into_iter().collect();
        assert_eq!(
            ascii_set,
            BTreeSet::from(["be.txt".to_string(), "le.txt".to_string()])
        );

        // Non-ASCII query: UTF-16 BOM files + GBK file; still 0 binary false positives.
        let (cjk_candidates, cjk_limited) =
            encoded_candidates(root, &options("中文"), "中文", &cancel).unwrap();
        assert!(!cjk_limited);
        let cjk_set: BTreeSet<_> = cjk_candidates.into_iter().collect();
        assert_eq!(
            cjk_set,
            BTreeSet::from([
                "be.txt".to_string(),
                "gbk.txt".to_string(),
                "le.txt".to_string(),
            ])
        );

        // Full search finds exact matches with truncated == false.
        let found_cjk = search_project(root, &options("中文"), &cancel).unwrap();
        assert!(!found_cjk.truncated);
        let found_files: BTreeSet<_> = found_cjk
            .matches
            .iter()
            .map(|m| (m.relative.as_str(), m.line, m.column))
            .collect();
        assert_eq!(
            found_files,
            BTreeSet::from([("be.txt", 1, 3), ("gbk.txt", 1, 3), ("le.txt", 2, 3)])
        );

        let found_ascii = search_project(root, &options("needle"), &cancel).unwrap();
        assert!(!found_ascii.truncated);
        assert_eq!(found_ascii.matches.len(), 3);

        // Include/exclude pathspecs filter both UTF-16 BOM and GBK candidates.
        let mut filtered = options("中文");
        filtered.exclude = Some("be.txt".into());
        let found_filtered = search_project(root, &filtered, &cancel).unwrap();
        assert!(!found_filtered.truncated);
        let filtered_files: BTreeSet<_> = found_filtered
            .matches
            .iter()
            .map(|m| m.relative.as_str())
            .collect();
        assert_eq!(filtered_files, BTreeSet::from(["gbk.txt", "le.txt"]));

        // Direct scan_text encoded_only pre-check rejects binary files cleanly.
        let bin_file = ProjectFile {
            path: crate::scm::path_to_js(&root.join("asset_0.bin")),
            relative: "asset_0.bin".into(),
            name: "asset_0.bin".into(),
        };
        let mut direct = SearchResult::default();
        assert!(direct.scan_text(
            &bin_file,
            &line_matcher(&options("needle"), "needle").unwrap(),
            false,
            true,
            &cancel,
        ));
        assert!(!direct.truncated);
        assert!(direct.matches.is_empty());
    }
}
