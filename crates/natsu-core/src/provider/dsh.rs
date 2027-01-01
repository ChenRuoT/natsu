//! DeepSeek Harness (`dsh --profile acp`). dsh speaks standard ACP, so the
//! shared ACP lifecycle does most of the work; this module covers where dsh
//! differs, mirroring `src/integrations/harness/providers/dsh/`: model values
//! are JSON route tuples, tool calls arrive as `kind: "other"` with wrapped
//! results, prompts carry inline images only when the model takes them, and
//! the binary hides in Node package-manager directories or DeepSeek Harness
//! Desktop's bundled launcher.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// `dsh` serves ACP from its `acp` profile.
pub(super) const ARGS: [&str; 2] = ["--profile", "acp"];

/// Minimum `dsh` version that ships the `acp` profile (`docs/providers.md`).
const MIN_VERSION: semver::Version = semver::Version::new(0, 2, 1);

pub(crate) const API_KEY_HELP: &str =
    "Set DEEPSEEK_API_KEY and restart Natsu, or run `dsh web` and add a key on its Models page.";

pub(crate) const ACP_PROFILE_HELP: &str =
    "DeepSeek Harness (dsh) 0.2.1 or newer is required for `--profile acp`. Upgrade with `npm install -g @deepseek-ai/dsh@latest`, install DeepSeek Harness Desktop (0.2.1+), or set a compatible dsh path in Settings.";

fn parse_version(text: &str) -> Option<semver::Version> {
    let line = text.trim();
    let token = ["@deepseek-ai/dsh/", "dsh/", "dsh ", "DeepSeek Harness "]
        .into_iter()
        .find_map(|prefix| line.strip_prefix(prefix))
        .unwrap_or(line)
        .trim();
    token.strip_prefix(['v', 'V']).unwrap_or(token).parse().ok()
}

struct CachedVersion {
    modified: std::time::SystemTime,
    size: u64,
    checked: std::time::Instant,
    version: semver::Version,
}

static VERSIONS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, CachedVersion>>,
> = std::sync::LazyLock::new(Default::default);

pub(crate) fn clear_versions() {
    VERSIONS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

pub(super) fn guidance() -> &'static str {
    crate::i18n::tr("Upgrade dsh to 0.2.1 or newer, or select a compatible executable in Settings.")
}

pub(crate) fn require_version(path: &Path) -> Result<String, String> {
    let failure = |reason: &str| {
        format!(
            "{}\n{}\n{reason}\n{ACP_PROFILE_HELP}",
            guidance(),
            path.display()
        )
    };
    if !path.is_absolute() {
        return Err(failure("Enter an absolute path to the CLI executable."));
    }
    let meta = path.metadata().map_err(|e| failure(&e.to_string()))?;
    if !meta.is_file() {
        return Err(failure("CLI executable does not exist."));
    }
    let modified = meta.modified().ok();
    let cached = VERSIONS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(path)
        .filter(|v| {
            Some(v.modified) == modified
                && v.size == meta.len()
                && v.checked.elapsed() < std::time::Duration::from_secs(30)
        })
        .map(|v| v.version.clone());
    let version = if let Some(version) = cached {
        version
    } else {
        let cwd = super::harness_scratch_dir().map_err(|e| failure(&e))?;
        super::discovery::count_probe();
        let (stdout, stderr) = crate::cli::capture_output(
            path,
            &["--version".into()],
            &cwd,
            std::time::Duration::from_secs(5),
        )
        .map_err(|e| failure(&format!("dsh --version failed. {e}")))?;
        let output = if stdout.is_empty() { &stderr } else { &stdout };
        let version = parse_version(output)
            .ok_or_else(|| failure(&format!("Invalid dsh --version output. {stdout}\n{stderr}")))?;
        // Cache only definitive versions. A launcher may outlive the package it wraps.
        if let Some(modified) = modified {
            VERSIONS.lock().unwrap_or_else(|e| e.into_inner()).insert(
                path.to_owned(),
                CachedVersion {
                    modified,
                    size: meta.len(),
                    checked: std::time::Instant::now(),
                    version: version.clone(),
                },
            );
        }
        version
    };
    if version < MIN_VERSION {
        return Err(failure(&format!("Detected dsh {version}.")));
    }
    Ok(version.to_string())
}

/// Natsu-side key for a dsh model value: `["route","model"]` becomes
/// `route/model`; anything else is kept verbatim.
pub(crate) fn model_key(value: &str) -> String {
    match route_tuple(value) {
        Some((route, model)) => format!("{route}/{model}"),
        None => value.to_owned(),
    }
}

/// The value to send back to dsh for a Natsu model key: the advertised choice
/// it came from, else the route tuple rebuilt from `route/model` (split at the
/// first slash, since model names may contain more).
pub(crate) fn model_value(key: &str, choices: &[String]) -> String {
    if let Some(advertised) = choices
        .iter()
        .find(|choice| choice.as_str() == key || model_key(choice) == key)
    {
        return advertised.clone();
    }
    match key.find('/') {
        Some(slash) if slash > 0 && slash + 1 < key.len() => {
            json!([&key[..slash], &key[slash + 1..]]).to_string()
        }
        _ => key.to_owned(),
    }
}

fn route_tuple(value: &str) -> Option<(String, String)> {
    if !value.starts_with('[') {
        return None;
    }
    let parsed: Value = serde_json::from_str(value).ok()?;
    let parts = parsed.as_array().filter(|parts| parts.len() == 2)?;
    let route = parts[0].as_str().filter(|part| !part.is_empty())?;
    let model = parts[1].as_str().filter(|part| !part.is_empty())?;
    Some((route.to_owned(), model.to_owned()))
}

/// dsh's built-in tool names mapped to the ACP kinds Natsu renders.
fn tool_kind(title: &str) -> Option<&'static str> {
    match title.trim().to_lowercase().as_str() {
        "read" | "read_image" => Some("read"),
        "write" | "edit" | "apply_patch" | "str_replace_editor" => Some("edit"),
        "bash" | "pwsh" => Some("execute"),
        "grep" | "glob" => Some("search"),
        _ => None,
    }
}

/// Unwrap `<path>…</path><type>…</type><content>…</content>`.
fn unwrap_tool_text(text: &str) -> (Option<String>, String) {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix("<path>") else {
        return (None, text.to_owned());
    };
    let Some((path, rest)) = rest.split_once("</path>") else {
        return (None, text.to_owned());
    };
    let mut rest = rest.trim_start();
    if let Some(after) = rest.strip_prefix("<type>") {
        let Some((_, after)) = after.split_once("</type>") else {
            return (None, text.to_owned());
        };
        rest = after.trim_start();
    }
    let Some(content) = rest
        .strip_prefix("<content>")
        .and_then(|body| body.strip_suffix("</content>"))
    else {
        return (None, text.to_owned());
    };
    let content = content.strip_prefix('\n').unwrap_or(content);
    let content = content.strip_suffix('\n').unwrap_or(content);
    let path = path.trim();
    (
        (!path.is_empty()).then(|| path.to_owned()),
        content.to_owned(),
    )
}

/// Rewrite one dsh `session/update` into the shape the shared ACP parser
/// understands: a real tool kind from the tool name, and result text without
/// the tag wrapper. Everything else passes through untouched.
pub(super) fn normalize_update(update: &Value) -> Value {
    if !matches!(
        update["sessionUpdate"].as_str(),
        Some("tool_call" | "tool_call_update")
    ) {
        return update.clone();
    }
    let mut next = update.clone();
    if matches!(update["kind"].as_str(), None | Some("other")) {
        if let Some(kind) = update["title"].as_str().and_then(tool_kind) {
            next["kind"] = kind.into();
        }
    }
    if let Some(content) = update["content"].as_array() {
        let mut result_path = None;
        let mapped: Vec<Value> = content
            .iter()
            .map(|item| {
                let mut item = item.clone();
                if let Some(text) = item["content"]["text"].as_str() {
                    if item["content"]["type"] == "text" {
                        let (path, text) = unwrap_tool_text(text);
                        result_path = result_path.take().or(path);
                        item["content"]["text"] = text.into();
                    }
                }
                item
            })
            .collect();
        next["content"] = mapped.into();
        if let Some(path) = result_path {
            if next["locations"].is_null() {
                next["locations"] = json!([{"path": path}]);
            }
        }
    }
    next
}

/// `session/resume` for a conversation dsh no longer has.
pub(super) fn missing_session(detail: &str) -> bool {
    detail.to_lowercase().contains("session is not resumable")
}

/// dsh has no DeepSeek key: neither its credential store nor the environment.
pub(super) fn is_missing_key(detail: &str) -> bool {
    let lower = detail.to_lowercase();
    lower.contains("no api key") || detail.contains("DEEPSEEK_API_KEY")
}

/// Older `dsh` (< 0.2.1) does not define the `acp` profile.
pub(crate) fn is_missing_acp_profile(detail: &str) -> bool {
    let lower = detail.to_lowercase();
    lower.contains("profile \"acp\" does not exist")
        || lower.contains("profile 'acp' does not exist")
        || (lower.contains("unknown profile") && lower.contains("acp"))
}

/// The failure text, with actionable upgrade or key guidance when recognised.
pub(super) fn error_text(detail: &str) -> String {
    if is_missing_acp_profile(detail) && !detail.contains(ACP_PROFILE_HELP) {
        format!("{ACP_PROFILE_HELP}\n\n{detail}")
    } else if is_missing_key(detail) && !detail.contains(API_KEY_HELP) {
        format!("{detail}\n\n{API_KEY_HELP}")
    } else {
        detail.to_owned()
    }
}

/// Prompt text for an attachment dsh cannot take inline.
pub(super) fn attachment_text(path: &Path) -> String {
    format!(
        "Attached file (read from disk): {}",
        Value::from(path.to_string_lossy().into_owned())
    )
}

/// Whether dsh's `initialize` says the current model takes image prompts.
pub(super) fn accepts_images(initialized: &Value) -> bool {
    initialized["agentCapabilities"]["promptCapabilities"]["image"] == true
}

/// The `prefix=` line of an `.npmrc`, without quotes.
fn npmrc_prefix(npmrc: &str) -> Option<PathBuf> {
    npmrc.lines().find_map(|line| {
        let (key, value) = line.trim().split_once('=')?;
        if key.trim() != "prefix" {
            return None;
        }
        let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
        let value = if cfg!(windows) {
            value.replace("\\\\", "\\")
        } else {
            value.to_string()
        };
        (!value.is_empty() && !value.contains("${")).then(|| PathBuf::from(value))
    })
}

/// Global command directories of each Node package manager. A GUI launch, or a
/// PATH edited after Natsu started, misses these.
pub(super) fn node_global_bin_dirs(
    env: &dyn Fn(&str) -> Option<String>,
    home: Option<&Path>,
    npmrc: Option<&str>,
) -> Vec<PathBuf> {
    let var = |name: &str| {
        env(name)
            .filter(|value| !value.trim().is_empty())
            .map(PathBuf::from)
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    // npm puts commands straight in the prefix on Windows, in `bin` elsewhere.
    let npm_bin = |prefix: PathBuf| {
        if cfg!(windows) {
            prefix
        } else {
            prefix.join("bin")
        }
    };
    if let Some(prefix) = var("NPM_CONFIG_PREFIX").or_else(|| npmrc.and_then(npmrc_prefix)) {
        dirs.push(npm_bin(prefix));
    }
    #[cfg(windows)]
    {
        let app_data = var("APPDATA");
        let local = var("LOCALAPPDATA");
        if let Some(app_data) = &app_data {
            dirs.push(app_data.join("npm"));
        }
        if let Some(pnpm) = var("PNPM_HOME").or_else(|| local.as_ref().map(|dir| dir.join("pnpm")))
        {
            dirs.push(pnpm);
        }
        if let Some(volta) =
            var("VOLTA_HOME").or_else(|| local.as_ref().map(|dir| dir.join("Volta")))
        {
            dirs.push(volta.join("bin"));
        }
        // fnm and nvm-windows each keep the active Node in one directory, and
        // npm's global commands live beside that node.exe.
        for fnm in [
            var("FNM_DIR"),
            app_data.map(|dir| dir.join("fnm")),
            local.map(|dir| dir.join("fnm")),
        ]
        .into_iter()
        .flatten()
        {
            dirs.push(fnm.join("aliases").join("default"));
        }
        if let Some(nvm) = var("NVM_SYMLINK") {
            dirs.push(nvm);
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(pnpm) = var("PNPM_HOME") {
            dirs.push(pnpm);
        }
        if let Some(volta) = var("VOLTA_HOME") {
            dirs.push(volta.join("bin"));
        }
        if let Some(fnm) = var("FNM_DIR") {
            dirs.push(fnm.join("aliases/default/bin"));
        }
    }
    if let Some(home) = home {
        #[cfg(not(windows))]
        {
            #[cfg(target_os = "macos")]
            {
                dirs.push(home.join("Library/pnpm"));
                dirs.push(home.join("Library/Application Support/fnm/aliases/default/bin"));
            }
            dirs.push(home.join(".local/share/pnpm"));
            dirs.push(home.join(".volta/bin"));
            dirs.push(home.join(".local/share/fnm/aliases/default/bin"));
            dirs.push(home.join(".fnm/aliases/default/bin"));
            dirs.push(home.join(".npm-global/bin"));
            dirs.push(home.join(".local/bin"));
            dirs.push(home.join("n/bin"));
        }
        dirs.push(home.join(".bun/bin"));
    }
    dirs
}

/// Every place the `dsh` launcher may live beyond PATH: the package managers'
/// global directories, then the launcher bundled with DeepSeek Harness
/// Desktop, which needs no Node at all. On Windows Desktop is found through
/// its registry entries as well as the default per-user install directory.
pub(super) fn candidate_launchers() -> Vec<PathBuf> {
    let home = crate::scm::shell::dirs_home().map(PathBuf::from);
    let npmrc = home
        .as_ref()
        .and_then(|home| std::fs::read_to_string(home.join(".npmrc")).ok());
    let env = |name: &str| std::env::var(name).ok();
    // Only Windows and macOS add Desktop's launcher below.
    #[allow(unused_mut)]
    let mut candidates: Vec<PathBuf> =
        node_global_bin_dirs(&env, home.as_deref(), npmrc.as_deref())
            .into_iter()
            .map(|dir| dir.join("dsh"))
            .collect();
    #[cfg(windows)]
    {
        use crate::windows_registry as registry;
        // The command directory Desktop registered, then each Apps & Features
        // install, then the installer's per-user default.
        candidates.extend(desktop_windows_launchers(
            registry::user_string(r"Software\DeepSeekHarness\Command", "Directory"),
            registry::install_locations("DeepSeek Harness"),
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        ));
    }
    #[cfg(target_os = "macos")]
    {
        let rel = "DeepSeek Harness.app/Contents/Resources/runtime/cli/bin/dsh";
        candidates.push(Path::new("/Applications").join(rel));
        if let Some(home) = &home {
            candidates.push(home.join("Applications").join(rel));
        }
    }
    candidates
}

/// `command_dir` is the directory Desktop's command manager registered
/// (`HKCU\Software\DeepSeekHarness\Command\Directory`); `installs` are the
/// app's install locations from Apps & Features; the last guess is the
/// installer's per-user default.
#[cfg(any(windows, test))]
fn desktop_windows_launchers(
    command_dir: Option<String>,
    installs: Vec<PathBuf>,
    local_app_data: Option<PathBuf>,
) -> Vec<PathBuf> {
    let launcher = |install: PathBuf| install.join(r"resources\runtime\cli\bin\dsh");
    let mut candidates: Vec<PathBuf> = Vec::new();
    candidates.extend(command_dir.map(|dir| PathBuf::from(dir).join("dsh")));
    candidates.extend(installs.into_iter().map(launcher));
    candidates.extend(local_app_data.map(|dir| launcher(dir.join(r"Programs\DeepSeek Harness"))));
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_launchers_are_tried_registered_dir_first_default_install_last() {
        let found = desktop_windows_launchers(
            Some(r"D:\Tools\dsh-bin".into()),
            vec![PathBuf::from(r"E:\Apps\DeepSeek Harness")],
            Some(PathBuf::from(r"C:\Users\me\AppData\Local")),
        );
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].file_name().unwrap(), "dsh");
        assert!(found[0].starts_with(r"D:\Tools\dsh-bin"), "{found:?}");
        assert!(
            found[1].starts_with(r"E:\Apps\DeepSeek Harness"),
            "{found:?}"
        );
        assert!(found[2].to_string_lossy().contains("Programs"), "{found:?}");
        assert!(desktop_windows_launchers(None, vec![], None).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn windows_package_manager_directories_follow_the_environment() {
        let env = |name: &str| match name {
            "APPDATA" => Some(r"C:\Users\me\AppData\Roaming".to_string()),
            "LOCALAPPDATA" => Some(r"C:\Users\me\AppData\Local".to_string()),
            "VOLTA_HOME" => Some(r"D:\Volta".to_string()),
            "NVM_SYMLINK" => Some(r"C:\nvm4w\nodejs".to_string()),
            _ => None,
        };
        let dirs = node_global_bin_dirs(&env, None, Some(r"prefix=D:\node\global"));
        let has = |dir: &str| dirs.iter().any(|d| d == Path::new(dir));
        assert!(has(r"D:\node\global"), "{dirs:?}");
        assert!(has(r"C:\Users\me\AppData\Roaming\npm"), "{dirs:?}");
        assert!(has(r"D:\Volta\bin"), "{dirs:?}");
        assert!(has(r"C:\nvm4w\nodejs"), "{dirs:?}");
    }

    #[test]
    fn route_tuples_round_trip_through_model_keys() {
        let tuple = r#"["deepseek-official","deepseek-v4-flash"]"#;
        assert_eq!(model_key(tuple), "deepseek-official/deepseek-v4-flash");
        assert_eq!(model_key("plain"), "plain");
        assert_eq!(
            model_value("deepseek-official/deepseek-v4-flash", &[]),
            tuple
        );
        // An advertised choice wins over a rebuilt tuple.
        assert_eq!(
            model_value(
                "deepseek-official/deepseek-v4-flash",
                &[r#"[ "deepseek-official", "deepseek-v4-flash" ]"#.to_owned()]
            ),
            r#"[ "deepseek-official", "deepseek-v4-flash" ]"#
        );
        // Only the first slash separates the route.
        assert_eq!(model_value("r/a/b", &[]), r#"["r","a/b"]"#);
        assert_eq!(model_value("default", &[]), "default");
        assert_eq!(model_value("/x", &[]), "/x");
    }

    #[test]
    fn tool_calls_get_real_kinds_and_unwrapped_results() {
        let update = json!({
            "sessionUpdate": "tool_call_update",
            "title": "Read",
            "kind": "other",
            "content": [{"type":"content","content":{"type":"text","text":"<path>/repo/a.rs</path>\n<type>file</type>\n<content>\nfn a() {}\n</content>"}}],
        });
        let next = normalize_update(&update);
        assert_eq!(next["kind"], "read");
        assert_eq!(next["content"][0]["content"]["text"], "fn a() {}");
        assert_eq!(next["locations"][0]["path"], "/repo/a.rs");
        let message = json!({"sessionUpdate":"agent_message_chunk"});
        assert_eq!(normalize_update(&message), message);
        let unknown = json!({"sessionUpdate":"tool_call","title":"custom","kind":"other"});
        assert_eq!(normalize_update(&unknown)["kind"], "other");
    }

    #[test]
    fn missing_keys_get_the_setup_hint_once() {
        let error = error_text("dsh: no API key configured");
        assert!(error.ends_with(API_KEY_HELP));
        assert_eq!(error_text(&error), error);
        assert_eq!(error_text("rate limited"), "rate limited");
        assert!(missing_session("Session is not resumable"));
    }

    #[test]
    fn missing_acp_profile_maps_to_upgrade_guidance_once() {
        let raw = "Error: dsh: profile \"acp\" does not exist; create it with 'dsh plugin --profile acp add <package>'\n    at boot (index.js:323:11)";
        assert!(is_missing_acp_profile(raw));
        let mapped = error_text(raw);
        assert!(mapped.starts_with(ACP_PROFILE_HELP), "{mapped}");
        assert!(mapped.contains(raw), "{mapped}");
        assert_eq!(error_text(&mapped), mapped, "mapping must be idempotent");
        assert!(is_missing_acp_profile("dsh: profile 'acp' does not exist"));
        assert!(is_missing_acp_profile("Unknown profile: acp"));
        assert!(!is_missing_acp_profile("rate limited"));
    }

    #[test]
    fn version_parsing_handles_prereleases_and_rejects_unrelated_dsh() {
        for text in ["0.1.0-rc.6", "0.2.0", "0.2.1-rc.1"] {
            assert!(parse_version(text).unwrap() < MIN_VERSION);
        }
        for text in [
            "0.2.1",
            "dsh 0.2.2-rc.2",
            "@deepseek-ai/dsh/v0.3.0",
            "0.2.1+build",
        ] {
            assert!(parse_version(text).unwrap() >= MIN_VERSION);
        }
        for text in ["", "0.2.1-", "Node.js v22.1.0", "Distributed Shell 0.25.10"] {
            assert_eq!(parse_version(text), None);
        }
    }

    #[test]
    fn images_follow_the_initialize_capabilities() {
        assert!(accepts_images(
            &json!({"agentCapabilities":{"promptCapabilities":{"image":true}}})
        ));
        assert!(!accepts_images(&json!({"agentCapabilities":{}})));
    }

    #[test]
    fn global_bin_dirs_cover_package_managers_off_path() {
        let env = |name: &str| match name {
            "PNPM_HOME" => Some("/pnpm-home".to_string()),
            "VOLTA_HOME" => Some("/volta".to_string()),
            "NPM_CONFIG_PREFIX" => Some("   ".to_string()),
            _ => None,
        };
        let dirs = node_global_bin_dirs(
            &env,
            Some(Path::new("/home/u")),
            Some("prefix=/npm-prefix\n"),
        );
        let has = |dir: &str| dirs.contains(&PathBuf::from(dir));
        assert!(has("/pnpm-home"), "{dirs:?}");
        assert!(has("/volta/bin"), "{dirs:?}");
        assert!(has("/home/u/.bun/bin"), "{dirs:?}");
        let prefix = if cfg!(windows) {
            "/npm-prefix"
        } else {
            "/npm-prefix/bin"
        };
        assert_eq!(dirs[0], PathBuf::from(prefix));
    }
}
