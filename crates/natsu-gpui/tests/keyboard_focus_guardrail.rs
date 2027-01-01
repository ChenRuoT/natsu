//! Regression guardrail ensuring non-test `.on_click(...)` controls in
//! `crates/natsu-gpui/src/` register keyboard focus and a `:focus-visible`
//! indicator (or carry an explicit `// focus-exempt: <reason>` annotation for
//! genuinely mouse-only interactions such as double-click splitters).

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

const MIN_COVERAGE_PERCENT: f64 = 95.0;

/// Globally shared builders across `crates/natsu-gpui/src/` that guarantee both
/// focus registration (`tab_index(0)` / `track_focus`) and `.focus_visible(...)`.
const SHARED_FOCUSABLE_BUILDERS: &[&str] = &[
    "icon_button(",
    "icon_button_hover(",
    "icon_button_enabled(",
    "secondary_button(",
    "primary_button(",
    "ghost_button(",
    "danger_ghost_button(",
    "danger_button(",
    "focusable_row(",
    "interactive_row(",
    "composite_item(",
    "apply_composite_item(",
    "response_actions::button(",
    "project_tabs::tab_button(",
    "image_lightbox::annotate_button(",
    "modal::ghost_button(",
    "modal::danger_ghost_button(",
    "modal::primary_button(",
    "modal::danger_button(",
    "widgets::secondary_button(",
    "widgets::primary_button(",
    "widgets::icon_action(",
    "theme::icon_button(",
    "theme::icon_button_hover(",
    "theme::icon_button_enabled(",
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read source directory") {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if matches!(
                name,
                "test_keys.rs" | "wheel_glide_tests.rs" | "metal_tests.rs"
            ) {
                continue;
            }
            out.push(path);
        }
    }
}

/// Returns the file up to its inline `#[cfg(test)] mod ... { ... }` section.
fn ui_source(source: &str) -> &str {
    let mut from = 0;
    while let Some(at) = source[from..].find("#[cfg(test)]") {
        let start = from + at;
        let after = source[start + "#[cfg(test)]".len()..].trim_start();
        if after.starts_with("mod ") {
            let header = &after[..after.find(['{', ';']).unwrap_or(after.len())];
            let inline = after[header.len()..].starts_with('{');
            if inline {
                return &source[..start];
            }
        }
        from = start + 1;
    }
    source
}

/// Finds functions defined in `source` whose body calls a focus registration
/// method AND `.focus_visible(...)` (or delegates to another focusable builder),
/// so file-local wrappers like `fn plain_action(...) -> Stateful<Div>` are
/// recognized without hardcoding file-local names.
fn local_focusable_builders(source: &str) -> Vec<String> {
    let mut found: HashSet<String> = HashSet::new();
    let mut defs: Vec<(String, &str)> = Vec::new();
    let bytes = source.as_bytes();
    let mut i = 0;
    while let Some(rel) = source[i..].find("fn ") {
        let pos = i + rel;
        let prev_ok = pos == 0
            || !matches!(
                bytes[pos - 1],
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_'
            );
        i = pos + 3;
        if !prev_ok {
            continue;
        }
        let rest = &source[pos + 3..];
        let name_len = rest
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        if name_len == 0 {
            continue;
        }
        let name = &rest[..name_len];
        let after_name = &rest[name_len..];
        // Find opening `{` of function body (skipping signature).
        let Some(brace_rel) = after_name.find('{') else {
            continue;
        };
        let sig = &after_name[..brace_rel];
        // Only consider functions returning a GPUI element/div builder.
        if !sig.contains("Stateful") && !sig.contains("Div") {
            continue;
        }
        let body_start = pos + 3 + name_len + brace_rel;
        let mut depth = 0usize;
        let mut body_end = body_start;
        for (off, ch) in source[body_start..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        body_end = body_start + off + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        if body_end > body_start {
            defs.push((format!("{name}("), &source[body_start..body_end]));
        }
    }

    // Fixed-point pass so wrappers calling wrappers (e.g. `action` -> `plain_action`)
    // are recognized transitively.
    loop {
        let mut added = false;
        for (call_pat, body) in &defs {
            if found.contains(call_pat) {
                continue;
            }
            let has_focus = has_focus_registration(body, &found);
            let has_ring = has_focus_visible(body, &found);
            if has_focus && has_ring {
                found.insert(call_pat.clone());
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    found.into_iter().collect()
}

fn has_shared_builder(snippet: &str) -> bool {
    SHARED_FOCUSABLE_BUILDERS
        .iter()
        .any(|pat| contains_call(snippet, pat))
}

fn contains_call(snippet: &str, call_pat: &str) -> bool {
    let mut from = 0;
    while let Some(rel) = snippet[from..].find(call_pat) {
        let pos = from + rel;
        let prev = if pos == 0 {
            None
        } else {
            snippet[..pos].chars().next_back()
        };
        if !prev.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            return true;
        }
        from = pos + 1;
    }
    false
}

fn has_focus_registration(snippet: &str, local_builders: &HashSet<String>) -> bool {
    snippet.contains(".tab_index(")
        || snippet.contains(".focusable(")
        || snippet.contains(".track_focus(")
        || has_shared_builder(snippet)
        || local_builders.iter().any(|pat| contains_call(snippet, pat))
}

fn has_focus_visible(snippet: &str, local_builders: &HashSet<String>) -> bool {
    snippet.contains(".focus_visible(")
        || has_shared_builder(snippet)
        || local_builders.iter().any(|pat| contains_call(snippet, pat))
}

#[derive(Debug, Default)]
struct AuditSummary {
    total: usize,
    focusable: usize,
    exempt: usize,
    violations: Vec<String>,
}

fn audit_source(label: &str, source: &str) -> AuditSummary {
    let mut summary = AuditSummary::default();
    let ui = ui_source(source);
    let local_builders: HashSet<String> = local_focusable_builders(ui).into_iter().collect();
    let lines: Vec<&str> = ui.lines().collect();

    for (line_ix, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") {
            continue;
        }
        if !line.contains(".on_click(") {
            continue;
        }
        summary.total += 1;

        // Check for explicit exemption comment on the same line or up to 2 lines above.
        let exempt_window_start = line_ix.saturating_sub(2);
        let is_exempt = lines[exempt_window_start..=line_ix]
            .iter()
            .any(|l| l.contains("focus-exempt:"));
        if is_exempt {
            summary.exempt += 1;
            continue;
        }

        // Inspect the surrounding builder chain (up to 65 lines before and 12 lines after
        // to capture chained builders or post-click `apply_composite_item` / `.focus_visible`).
        let start = line_ix.saturating_sub(65);
        let end = (line_ix + 12).min(lines.len().saturating_sub(1));
        let snippet = lines[start..=end].join("\n");

        let focus_ok = has_focus_registration(&snippet, &local_builders);
        let ring_ok = has_focus_visible(&snippet, &local_builders);
        if focus_ok && ring_ok {
            summary.focusable += 1;
        } else {
            let reason = match (focus_ok, ring_ok) {
                (false, false) => "missing focus registration and .focus_visible(...)",
                (false, true) => "missing focus registration (.tab_index(0) / .focusable())",
                (true, false) => "missing .focus_visible(...)",
                (true, true) => unreachable!(),
            };
            summary
                .violations
                .push(format!("{label}:{}: {reason}", line_ix + 1));
        }
    }

    summary
}

#[test]
fn non_test_on_click_controls_register_focus_and_focus_visible() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src_dir, &mut files);
    files.sort();

    let mut total = 0usize;
    let mut focusable = 0usize;
    let mut exempt = 0usize;
    let mut violations = Vec::new();

    for file in files {
        let rel = file
            .strip_prefix(&src_dir)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        let source = fs::read_to_string(&file)
            .expect("read source")
            .replace("\r\n", "\n");
        let res = audit_source(&rel, &source);
        total += res.total;
        focusable += res.focusable;
        exempt += res.exempt;
        violations.extend(res.violations);
    }

    assert!(total > 0, "expected non-test .on_click() call sites");
    let coverage = (focusable as f64 / total as f64) * 100.0;

    if !violations.is_empty() {
        let preview = violations
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n  ");
        panic!(
            "Keyboard focus guardrail failed: {} of {} non-test .on_click() controls are missing focus setup (focusable={}, exempt={}, coverage={:.1}%).\nFirst violations:\n  {}",
            violations.len(),
            total,
            focusable,
            exempt,
            coverage,
            preview
        );
    }

    assert!(
        coverage >= MIN_COVERAGE_PERCENT,
        "Keyboard-focusable coverage {:.1}% ({focusable}/{total}, exempt={exempt}) is below {MIN_COVERAGE_PERCENT:.1}%",
        coverage
    );
}

#[test]
fn guardrail_scanner_catches_missing_focus_and_ring() {
    let bad_raw = r#"
        fn view() -> impl IntoElement {
            div().id("btn").on_click(|_, _, _| {})
        }
    "#;
    let res = audit_source("bad_raw.rs", bad_raw);
    assert_eq!(res.violations.len(), 1);
    assert!(res.violations[0].contains("missing focus registration and .focus_visible"));

    let bad_no_ring = r#"
        fn view() -> impl IntoElement {
            div().id("btn").tab_index(0).on_click(|_, _, _| {})
        }
    "#;
    let res = audit_source("bad_no_ring.rs", bad_no_ring);
    assert_eq!(res.violations.len(), 1);
    assert!(res.violations[0].contains("missing .focus_visible"));

    let good_raw = r#"
        fn view() -> impl IntoElement {
            div().id("btn").tab_index(0).focus_visible(focus_ring).on_click(|_, _, _| {})
        }
    "#;
    assert!(audit_source("good_raw.rs", good_raw).violations.is_empty());

    let good_shared = r#"
        fn view() -> impl IntoElement {
            focusable_row("row").on_click(|_, _, _| {})
        }
    "#;
    assert!(
        audit_source("good_shared.rs", good_shared)
            .violations
            .is_empty()
    );

    let good_exempt = r#"
        fn view() -> impl IntoElement {
            div().id("splitter")
                // focus-exempt: mouse double-click splitter reset
                .on_click(|_, _, _| {})
        }
    "#;
    let res = audit_source("good_exempt.rs", good_exempt);
    assert!(res.violations.is_empty());
    assert_eq!(res.exempt, 1);
}
