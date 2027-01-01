//! Static accessibility audit for `crates/natsu-gpui/src/`.
//!
//! Ensures every dialog, slider, switch, and checkbox in UI source files is
//! built through the shared `modal::dialog_shell*` and `a11y::a11y_*` builders
//! so WCAG 2.2 SC 4.1.2 and SC 2.4.3 semantics cannot regress.

use std::{
    fs,
    path::{Path, PathBuf},
};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read source directory") {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// The file up to its inline `#[cfg(test)] mod ... { ... }` module.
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

/// Strips `//` line comments so doc comments mentioning roles do not trigger
/// false positives.
fn strip_line_comments(source: &str) -> String {
    source
        .lines()
        .map(|line| match line.find("//") {
            Some(ix) => &line[..ix],
            None => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn canonical_builders_emit_required_accessibility_semantics() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");

    let modal_src = fs::read_to_string(src_dir.join("modal.rs"))
        .expect("read modal.rs")
        .replace("\r\n", "\n");
    let modal_ui = strip_line_comments(ui_source(&modal_src));
    for required in [
        "fn dialog_shell",
        "Role::Dialog",
        ".aria_label(",
        ".track_focus(",
        ".tab_group()",
    ] {
        assert!(
            modal_ui.contains(required),
            "modal.rs must contain `{required}` in its shared dialog shell"
        );
    }

    let a11y_src = fs::read_to_string(src_dir.join("a11y.rs"))
        .expect("read a11y.rs")
        .replace("\r\n", "\n");
    let a11y_ui = strip_line_comments(ui_source(&a11y_src));
    for required in [
        "fn a11y_slider",
        "Role::Slider",
        ".aria_numeric_value(",
        ".aria_min_numeric_value(",
        ".aria_max_numeric_value(",
        ".aria_numeric_value_step(",
        ".focusable()",
        ".tab_index(0)",
        "AccessibleAction::Increment",
        "AccessibleAction::Decrement",
        "AccessibleAction::SetValue",
        "fn a11y_switch",
        "Role::Switch",
        "fn a11y_checkbox",
        "Role::CheckBox",
        ".aria_toggled(",
        ".on_a11y_action(",
    ] {
        assert!(
            a11y_ui.contains(required),
            "a11y.rs must contain `{required}` in its shared widget builders"
        );
    }
}

#[test]
fn all_dialogs_and_custom_widgets_use_shared_accessible_builders() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src_dir, &mut files);
    files.sort();

    let mut violations = Vec::new();
    for file in files {
        let rel = file
            .strip_prefix(&src_dir)
            .expect("relative path")
            .to_string_lossy()
            .replace('\\', "/");
        let raw = fs::read_to_string(&file)
            .expect("read source")
            .replace("\r\n", "\n");
        let ui = strip_line_comments(ui_source(&raw));

        if rel != "modal.rs" && ui.contains("Role::Dialog") {
            violations.push(format!(
                "{rel}: uses raw `Role::Dialog`; use `crate::modal::dialog_shell*` instead"
            ));
        }
        if rel != "a11y.rs" {
            for (role, builder) in [
                ("Role::Slider", "crate::a11y::a11y_slider"),
                ("Role::Switch", "crate::a11y::a11y_switch"),
                ("Role::CheckBox", "crate::a11y::a11y_checkbox"),
            ] {
                if ui.contains(role) {
                    violations.push(format!("{rel}: uses raw `{role}`; use `{builder}` instead"));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "Accessibility builder audit failed:\n{}",
        violations.join("\n")
    );
}
