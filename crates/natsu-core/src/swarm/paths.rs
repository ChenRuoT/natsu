//! Path keys and write scopes, ported from the desktop's
//! `shared/lib/paths.ts` and `orchestration/model/{orchestration,orchestrationPlan}.ts`
//! so both apps compare scopes and checkouts the same way.

fn windows_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\'))
        || path.starts_with("\\\\")
        || path.starts_with("//")
}

/// Forward slashes for Windows paths (the desktop's `slash`).
pub fn slash(path: &str) -> String {
    if windows_path(path) || (cfg!(windows) && !path.starts_with('/')) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    }
}

fn trim_slash(path: &str) -> String {
    let slashed = slash(path);
    let trimmed = slashed.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".into()
    } else {
        trimmed.into()
    }
}

fn drive_prefix(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn drive_root(path: &str) -> bool {
    drive_prefix(path) && path.as_bytes().get(2) == Some(&b'/')
}

/// Stable comparison key for Windows paths without changing their display
/// case. On Windows a relative path (a write scope) folds too, because the
/// checkout it names compares without case.
pub fn path_key(path: &str) -> String {
    let normalized = trim_slash(path);
    let drive =
        drive_prefix(&normalized) && matches!(normalized.as_bytes().get(2), None | Some(b'/'));
    let relative = cfg!(windows) && !normalized.starts_with('/');
    if drive || relative || normalized.starts_with("//") {
        normalized.to_lowercase()
    } else {
        normalized
    }
}

/// `slashed` (forward slashes) without the `//?/` or `//?/UNC/` verbatim
/// prefix, so `\\?\D:\x` and `D:\x` compare equal. Other verbatim forms
/// (`//?/Volume{..}`) have no plain spelling and stay as they are.
fn strip_verbatim(slashed: &str) -> String {
    let lower = slashed.get(..8).unwrap_or(slashed).to_ascii_lowercase();
    if lower.starts_with("//?/unc/") {
        format!("//{}", &slashed[8..])
    } else if lower.starts_with("//?/") && drive_root(&slashed[4..]) {
        slashed[4..].to_owned()
    } else {
        slashed.to_owned()
    }
}

pub fn same_checkout(a: &str, b: &str) -> bool {
    path_key(&strip_verbatim(&a.replace('\\', "/")))
        == path_key(&strip_verbatim(&b.replace('\\', "/")))
}

fn root_prefix(slashed: &str) -> &str {
    if slashed.starts_with("//") {
        &slashed[..2]
    } else if drive_root(slashed) {
        &slashed[..3]
    } else if slashed.starts_with('/') {
        &slashed[..1]
    } else {
        ""
    }
}

/// Canonical key for comparing paths reported by a harness with resolved
/// scopes: `\\?\D:\...` and `D:\...` describe the same place.
pub fn orchestration_path_key(value: &str) -> String {
    let slashed = strip_verbatim(&value.replace('\\', "/"));
    let prefix = root_prefix(&slashed).to_owned();
    let mut parts: Vec<&str> = Vec::new();
    for part in slashed[prefix.len()..].split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let joined = format!("{prefix}{}", parts.join("/"));
    path_key(if joined.is_empty() { "." } else { &joined })
}

/// Whether `path` is `scope` or lies inside it (both already keys).
pub fn scope_contains(scope: &str, path: &str) -> bool {
    path == scope
        || if scope.ends_with('/') {
            path.starts_with(scope)
        } else {
            path.len() > scope.len()
                && path.starts_with(scope)
                && path.as_bytes()[scope.len()] == b'/'
        }
}

pub fn checkouts_overlap(a: &str, b: &str) -> bool {
    let left = orchestration_path_key(a);
    let right = orchestration_path_key(b);
    scope_contains(&left, &right) || scope_contains(&right, &left)
}

pub fn scopes_overlap(a: &[String], b: &[String]) -> bool {
    a.iter().any(|left| {
        let left = orchestration_path_key(left);
        b.iter().any(|right| {
            let right = orchestration_path_key(right);
            scope_contains(&left, &right) || scope_contains(&right, &left)
        })
    })
}

/// The paths that lie outside every scope. `resolve` canonicalizes a reported
/// path as the scopes were; one that cannot be resolved counts as outside.
pub fn paths_outside_scopes(
    paths: &[String],
    scopes: &[String],
    resolve: impl Fn(&str) -> Result<String, String>,
) -> Vec<String> {
    let keys: Vec<String> = scopes
        .iter()
        .map(|scope| orchestration_path_key(scope))
        .collect();
    paths
        .iter()
        .filter(|path| match resolve(path) {
            Ok(resolved) => {
                let key = orchestration_path_key(&resolved);
                !keys.iter().any(|scope| scope_contains(scope, &key))
            }
            Err(_) => true,
        })
        .cloned()
        .collect()
}

/// A path's root (`//`, `C:/`, `/` or nothing) and its components, without
/// the verbatim prefix and without empty or `.` components.
fn scope_parts(value: &str) -> (String, Vec<String>) {
    let slashed = strip_verbatim(&value.replace('\\', "/"));
    let prefix = root_prefix(&slashed).to_owned();
    let parts = slashed[prefix.len()..]
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .map(str::to_owned)
        .collect();
    (prefix, parts)
}

fn scope_path(value: &str) -> String {
    let (prefix, parts) = scope_parts(value);
    let out = format!("{prefix}{}", parts.join("/"));
    if out.is_empty() {
        ".".into()
    } else {
        out
    }
}

fn is_equal_or_inside(path: &str, root: &str) -> bool {
    let key = path_key(&trim_slash(path));
    let base = path_key(&trim_slash(root));
    key == base || key.starts_with(&format!("{base}/"))
}

/// A write scope as the plan gives it, relative to the checkout root
/// (`"."` for the whole project). Absolute paths inside `cwd` are made
/// relative; `..` and paths elsewhere are refused.
pub fn project_relative_scope(
    value: &str,
    cwd: Option<&str>,
    owner: &str,
) -> Result<String, String> {
    let slashed = value.replace('\\', "/");
    if slashed.split('/').any(|part| part == "..") {
        return Err(format!(
            "Assignment \"{owner}\" has invalid file scope \"{value}\". Use project-relative paths without '..', or '.' for the whole project"
        ));
    }
    let normalized = scope_path(value);
    if drive_prefix(&normalized) && !drive_root(&normalized) {
        return Err(format!(
            "Assignment \"{owner}\" has invalid file scope \"{value}\". Use project-relative paths, or '.' for the whole project"
        ));
    }
    let absolute = normalized.starts_with('/') || drive_root(&normalized);
    if !absolute {
        return Ok(normalized);
    }
    let inside = cwd.is_some_and(|cwd| is_equal_or_inside(&normalized, &scope_path(cwd)));
    let Some(cwd) = cwd.filter(|_| inside) else {
        let place = cwd.map(|cwd| format!(" \"{cwd}\"")).unwrap_or_default();
        return Err(format!(
            "Assignment \"{owner}\" uses file scope \"{value}\" outside the selected checkout{place}. Orchestration currently supports one checkout per run"
        ));
    };
    // Drop the checkout's components rather than its byte length: case
    // folding can change a name's length (`İ` is longer lowered), and the
    // two spellings may differ in case.
    let (_, parts) = scope_parts(&normalized);
    let (_, root) = scope_parts(cwd);
    let rest = parts.get(root.len()..).unwrap_or_default();
    Ok(if rest.is_empty() {
        ".".into()
    } else {
        rest.join("/")
    })
}

/// The desktop's `shellPath`: a path a POSIX shell (Git Bash on Windows)
/// runs as one word.
pub fn shell_path(path: &str) -> String {
    if path.starts_with('/') {
        let plain = path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | ':' | '-'));
        return if plain {
            path.to_owned()
        } else {
            format!("'{}'", path.replace('\'', "'\\''"))
        };
    }
    let slashed = path.replace('\\', "/");
    if slashed.chars().any(|c| c.is_whitespace() || c == '"') {
        format!("\"{}\"", slashed.replace('"', ""))
    } else {
        slashed
    }
}

/// The desktop app is not a console program on Windows: started bare from
/// PowerShell it prints nothing and sets no exit code.
pub fn shell_note(command: &str) -> String {
    let rest = command.strip_prefix('"').unwrap_or(command);
    if !drive_root(rest) {
        return String::new();
    }
    format!(
        " From PowerShell, pipe each call to Out-String to read its output{}.",
        if command.starts_with('"') {
            ", and put & before the quoted path"
        } else {
            ""
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_fold_windows_forms_and_scopes_overlap_by_folder() {
        assert_eq!(
            orchestration_path_key(r"\\?\D:\Repo\src\..\lib"),
            "d:/repo/lib"
        );
        assert_eq!(
            orchestration_path_key(r"\\?\UNC\host\share\x"),
            "//host/share/x"
        );
        assert_eq!(orchestration_path_key("/repo/./a/"), "/repo/a");
        assert!(scopes_overlap(&["src".into()], &["src/parse.ts".into()]));
        assert!(!scopes_overlap(&["src/a".into()], &["src/ab".into()]));
        assert!(checkouts_overlap("/repo", "/repo/src"));
        assert!(!checkouts_overlap("/repo", "/repo2"));
        assert!(same_checkout(r"C:\Work\", "c:/work"));
    }

    #[test]
    fn project_relative_scopes_refuse_escapes_and_relativize_inside_paths() {
        assert_eq!(
            project_relative_scope("./src//a.ts", None, "x").unwrap(),
            "src/a.ts"
        );
        assert_eq!(project_relative_scope("", None, "x").unwrap(), ".");
        assert_eq!(
            project_relative_scope("/repo/src", Some("/repo"), "x").unwrap(),
            "src"
        );
        assert_eq!(
            project_relative_scope("/repo/", Some("/repo"), "x").unwrap(),
            "."
        );
        assert_eq!(
            project_relative_scope(r"C:\Repo\Src", Some("c:/repo"), "x").unwrap(),
            "Src"
        );
        assert!(project_relative_scope("../x", None, "x")
            .unwrap_err()
            .contains("without '..'"));
        assert!(project_relative_scope("C:x", None, "x").is_err());
        assert!(project_relative_scope("/other", Some("/repo"), "x")
            .unwrap_err()
            .contains("outside the selected checkout \"/repo\""));
    }

    #[test]
    fn relative_scopes_fold_case_only_on_windows() {
        let a = ["src/App.tsx".to_owned()];
        let b = ["src/app.tsx".to_owned()];
        assert_eq!(scopes_overlap(&a, &b), cfg!(windows));
        assert_eq!(
            scopes_overlap(&["SRC".into()], &["src/a.ts".into()]),
            cfg!(windows)
        );
        // Rooted Unix paths keep their case everywhere.
        assert!(!scopes_overlap(&["/repo/A".into()], &["/repo/a".into()]));
    }

    #[test]
    fn scopes_relativize_by_component_and_drop_verbatim_prefixes() {
        // `İ` lowers to two characters (3 bytes vs 2), so a byte slice by the
        // checkout's length would cut inside the next name.
        assert_eq!(
            project_relative_scope("C:/İİİİ/src/a.ts", Some("c:/i̇i̇i̇i̇"), "x").unwrap(),
            "src/a.ts"
        );
        assert_eq!(
            project_relative_scope(r"\\?\C:\Repo\Src", Some(r"C:\repo"), "x").unwrap(),
            "Src"
        );
        assert_eq!(
            project_relative_scope(r"C:\Repo", Some(r"\\?\c:\repo\"), "x").unwrap(),
            "."
        );
        assert_eq!(
            project_relative_scope(r"\\?\UNC\Host\Share\R\a", Some("//host/share/r"), "x").unwrap(),
            "a"
        );
        assert!(same_checkout(r"\\?\C:\Work", r"c:\work\"));
        assert!(same_checkout(r"\\?\UNC\host\s", "//HOST/s"));
        assert!(!same_checkout(r"\\?\C:\Work", r"c:\work2"));
    }

    #[test]
    fn shell_paths_survive_git_bash() {
        assert_eq!(
            shell_path(r"C:\Program Files\Natsu\natsu.exe"),
            "\"C:/Program Files/Natsu/natsu.exe\""
        );
        assert_eq!(shell_path("/usr/bin/natsu"), "/usr/bin/natsu");
        assert_eq!(shell_path("/a b/n"), "'/a b/n'");
        assert!(shell_note("\"C:/Program Files/natsu.exe\" swarm").contains("put & before"));
        assert!(shell_note("C:/natsu.exe swarm").contains("Out-String"));
        assert_eq!(shell_note("/usr/bin/natsu swarm"), "");
    }
}
