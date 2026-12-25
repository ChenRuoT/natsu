//! Claude user-scope plugin settings. Never interpret CLI output as arguments
//! without rechecking the installed version, scope and previous state.
use crate::{accounts::Profile, cli, provider::Kind};
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct Plugin {
    pub id: String,
    pub scope: String,
    pub enabled: bool,
    #[serde(default)]
    pub version: Option<String>,
}

impl Plugin {
    pub fn editable(&self) -> bool {
        self.scope == "user"
            && self.id.split_once('@').is_some_and(|(name, market)| {
                [name, market].iter().all(|part| {
                    !part.is_empty()
                        && !part.starts_with('-')
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                })
            })
    }
}

fn update(
    change: Option<&Plugin>,
    mut run: impl FnMut(&[&str]) -> Result<String, String>,
) -> Result<Vec<Plugin>, String> {
    let list = ["plugin", "list", "--json"];
    let parse = |raw: String| {
        serde_json::from_str::<Vec<Plugin>>(&raw)
            .map_err(|_| "Claude returned an unsupported plugin list.".to_owned())
    };
    let before = parse(run(&list)?)?;
    let Some(change) = change else {
        return Ok(before);
    };
    if !change.editable()
        || !before.contains(change)
        || before.iter().filter(|p| p.id == change.id).count() != 1
    {
        return Err("The plugin changed or is not editable. Refresh the list.".into());
    }
    let action = if change.enabled { "disable" } else { "enable" };
    run(&["plugin", action, "--scope", "user", &change.id])?;
    let after = parse(run(&list)?)?;
    let expected = Plugin {
        enabled: !change.enabled,
        ..change.clone()
    };
    if !after.contains(&expected) {
        return Err("Claude did not confirm the requested state. Refresh the list.".into());
    }
    Ok(after)
}

pub fn manage(
    binary: &Path,
    profile: &Profile,
    change: Option<&Plugin>,
) -> Result<Vec<Plugin>, String> {
    let cwd = crate::accounts::home().ok_or("Home directory unavailable")?;
    update(change, |args| {
        let writes = args[1] != "list";
        let args = args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        let result =
            cli::capture_for_profile(binary, &args, &cwd, Duration::from_secs(15), Some(profile))
                .map(|(out, _)| out)
                .map_err(|_| {
                    "Claude plugin command failed. Refresh to check the current state.".to_owned()
                });
        if writes {
            // A timeout may happen after Claude wrote its settings.
            crate::catalog::invalidate(Kind::Claude, profile);
        }
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const BEFORE: &str = r#"[{"id":"demo@local","enabled":false,"scope":"user","version":"1"}]"#;
    #[test]
    fn only_a_confirmed_user_plugin_can_change_and_readback_is_required() {
        let plugin = update(None, |_| Ok(BEFORE.into())).unwrap().remove(0);
        let mut calls = 0;
        let result = update(Some(&plugin), |args| {
            calls += 1;
            if calls == 2 {
                assert_eq!(args, ["plugin", "enable", "--scope", "user", "demo@local"]);
            }
            Ok(if calls == 3 {
                BEFORE.replace("false", "true")
            } else {
                BEFORE.to_owned()
            })
        })
        .unwrap();
        assert!(result[0].enabled);
        assert_eq!(calls, 3);
        assert!(update(Some(&plugin), |_| Ok(BEFORE.into())).is_err());
    }

    #[test]
    fn stale_managed_or_untrusted_ids_do_not_issue_a_write() {
        let plugin = update(None, |_| Ok(BEFORE.into())).unwrap().remove(0);
        for raw in [
            BEFORE.replace("false", "true"),
            BEFORE.replace("user", "managed"),
            BEFORE.replace('1', "2"),
            "malformed".into(),
        ] {
            assert!(update(Some(&plugin), |args| {
                assert_eq!(args, ["plugin", "list", "--json"]);
                Ok(raw.clone())
            })
            .is_err());
        }
        for id in ["--all", "-x@demo", "a@b&cmd", "a@b@c"] {
            assert!(!Plugin {
                id: id.into(),
                ..plugin.clone()
            }
            .editable());
        }
    }
}
