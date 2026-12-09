//! Test keystrokes written once, for every platform.
//!
//! The app binds its workspace shortcuts to `cmd` on macOS and `ctrl`
//! elsewhere (`shell::bind_keys`). Tests describe a shortcut with `cmd` and
//! pass it through [`chord`], so the same test drives the real binding on each
//! platform instead of pressing a key nothing is bound to.

/// `keys` with every `cmd` modifier turned into the platform's primary one.
pub(crate) fn chord(keys: &str) -> String {
    if cfg!(target_os = "macos") {
        return keys.to_owned();
    }
    keys.split(' ')
        .map(|stroke| {
            stroke
                .split('-')
                .map(|part| if part == "cmd" { "ctrl" } else { part })
                .collect::<Vec<_>>()
                .join("-")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::chord;

    #[test]
    fn cmd_becomes_the_platform_modifier_in_every_stroke() {
        let primary = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        assert_eq!(chord("cmd-j"), format!("{primary}-j"));
        assert_eq!(chord("cmd-b cmd-b"), format!("{primary}-b {primary}-b"));
        assert_eq!(chord("cmd-shift-j"), format!("{primary}-shift-j"));
    }

    #[test]
    fn keys_that_only_look_like_cmd_are_left_alone() {
        assert_eq!(chord("down enter"), "down enter");
        assert_eq!(chord("alt-cmdx"), "alt-cmdx");
    }
}
