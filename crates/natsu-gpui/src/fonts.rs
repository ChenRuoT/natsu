use gpui::{App, Font, FontFallbacks, SharedString};
use std::sync::{OnceLock, RwLock};

/// The interface font the Appearance setting chose. Use it wherever a family
/// is taken (`.font_family(fonts::UI)`, `gpui::font(fonts::UI)`); it reads
/// the current choice each time it is converted.
#[derive(Clone, Copy, Debug)]
pub(crate) struct UiFamily;
pub(crate) const UI: UiFamily = UiFamily;
impl From<UiFamily> for SharedString {
    fn from(_: UiFamily) -> Self {
        ui_family()
    }
}

/// GPUI resolves this family to the platform system UI font.
const SYSTEM_UI: &str = ".SystemUIFont";
/// The web build's `html[data-ui-font]` stacks. GPUI takes one family, so the
/// first installed one wins and the platform supplies missing CJK glyphs.
const SANS_CANDIDATES: &[&str] = &[
    "Helvetica Neue",
    "Arial",
    "Noto Sans CJK SC",
    "Microsoft YaHei",
    "PingFang SC",
];
const SERIF_CANDIDATES: &[&str] = &[
    "Georgia",
    "Times New Roman",
    "Noto Serif CJK SC",
    "SimSun",
    "Songti SC",
];

/// The applied choice (`system`, `sans`, `serif`) and the family it found.
static UI_CHOICE: RwLock<Option<(String, SharedString)>> = RwLock::new(None);

/// The interface family now in use.
pub(crate) fn ui_family() -> SharedString {
    UI_CHOICE
        .read()
        .ok()
        .and_then(|choice| choice.as_ref().map(|(_, family)| family.clone()))
        .unwrap_or_else(|| SYSTEM_UI.into())
}

/// Applies the Appearance page's interface font. True when the family
/// changed, so the caller redraws every window.
pub(crate) fn set_ui(choice: &str, cx: &App) -> bool {
    let unchanged = UI_CHOICE
        .read()
        .ok()
        .is_some_and(|current| match current.as_ref() {
            Some((applied, _)) => applied == choice,
            None => choice == "system",
        });
    if unchanged {
        return false;
    }
    let family = if choice == "system" {
        SharedString::from(SYSTEM_UI)
    } else {
        ui_font_family(choice, &cx.text_system().all_font_names())
    };
    let before = ui_family();
    if let Ok(mut current) = UI_CHOICE.write() {
        *current = Some((choice.to_owned(), family.clone()));
    }
    before != family
}

/// The interface family now in use, as Natsu UI names it.
pub(crate) fn ui_face() -> natsu_ui::Face {
    let family = ui_family();
    let generic = SANS_CANDIDATES.iter().chain(SERIF_CANDIDATES);
    generic
        .copied()
        .find(|name| family == *name)
        .map(natsu_ui::Face::new)
        .or_else(|| natsu_ui::Face::named(&family))
        .unwrap_or_default()
}

fn ui_font_family(choice: &str, installed: &[String]) -> SharedString {
    let candidates = match choice {
        "sans" => SANS_CANDIDATES,
        "serif" => SERIF_CANDIDATES,
        // A family by name. Uninstalled since, it falls back to the system's.
        name => match natsu_ui::Face::named(name) {
            Some(face) if installed.iter().any(|font| font == name) => {
                return face.family().into();
            }
            _ => return SYSTEM_UI.into(),
        },
    };
    candidates
        .iter()
        .find(|name| installed.iter().any(|font| font == *name))
        .map_or_else(|| SYSTEM_UI.into(), |name| SharedString::from(*name))
}

/// GPUI matches family names literally outside macOS, so the CSS generic
/// `monospace` resolves to nothing there and text falls back to a
/// proportional sans. Mirror the web build's terminal stack instead.
const MONO_CANDIDATES: &[&str] = &[
    "JetBrainsMono NFM",
    "JetBrainsMono Nerd Font Mono",
    "JetBrainsMono NF",
    "MesloLGS NF",
    "MesloLGS Nerd Font Mono",
    "FiraCode Nerd Font Mono",
    "Hack Nerd Font Mono",
    "CaskaydiaCove Nerd Font Mono",
    "JetBrains Mono",
    "Cascadia Mono",
    "Consolas",
    "DejaVu Sans Mono",
    "Ubuntu Mono",
    "Noto Sans Mono",
    "Liberation Mono",
    "Courier New",
];

static MONO: OnceLock<String> = OnceLock::new();

/// The monospace family for code and the terminal.
pub(crate) fn mono() -> &'static str {
    MONO.get().map_or(
        if cfg!(target_os = "macos") {
            "Menlo"
        } else {
            "monospace"
        },
        String::as_str,
    )
}

/// The terminal's lead faces, as the web build's `--font-terminal`: a Nerd
/// Font patched JetBrains Mono keeps prompt text and icons in one face.
const TERMINAL_PRIMARY: &[&str] = &[
    "JetBrainsMono NFM",
    "JetBrainsMono Nerd Font Mono",
    "JetBrainsMono NF",
];
/// Fill the Private Use Area glyphs (powerline arrows, git and folder icons)
/// a plain monospace lacks; the system cascade never reaches them.
const TERMINAL_ICONS: &[&str] = &[
    "Symbols Nerd Font Mono",
    "Symbols Nerd Font",
    "MesloLGS NF",
    "MesloLGS Nerd Font Mono",
    "FiraCode Nerd Font Mono",
    "Hack Nerd Font Mono",
    "CaskaydiaCove Nerd Font Mono",
];

static TERMINAL: OnceLock<Font> = OnceLock::new();

/// The terminal's font: a Nerd Font when installed, else the code monospace,
/// with any installed Nerd Font as the fallback for icon glyphs.
pub(crate) fn terminal(cx: &App) -> Font {
    TERMINAL
        .get_or_init(|| terminal_font(&cx.text_system().all_font_names(), mono()))
        .clone()
}

fn terminal_font(installed: &[String], mono: &str) -> Font {
    let has = |name: &str| installed.iter().any(|font| font == name);
    let family = TERMINAL_PRIMARY
        .iter()
        .copied()
        .find(|name| has(name))
        .unwrap_or(mono);
    let icons: Vec<String> = TERMINAL_ICONS
        .iter()
        .filter(|name| has(name) && **name != family)
        .map(|name| name.to_string())
        .collect();
    let mut font = gpui::font(family.to_owned());
    font.fallbacks = (!icons.is_empty()).then(|| FontFallbacks::from_fonts(icons));
    font
}

pub(crate) fn init(cx: &App) {
    if cfg!(target_os = "macos") {
        return;
    }
    if let Some(family) = pick_mono(&cx.text_system().all_font_names(), system_mono) {
        let _ = MONO.set(family);
    }
}

fn pick_mono(installed: &[String], system: impl FnOnce() -> Option<String>) -> Option<String> {
    let has = |name: &str| installed.iter().any(|font| font == name);
    MONO_CANDIDATES
        .iter()
        .find(|name| has(name))
        .map(|name| name.to_string())
        .or_else(|| system().filter(|name| has(name)))
}

/// What fontconfig maps the `monospace` alias to, as WebKitGTK does.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn system_mono() -> Option<String> {
    let output = std::process::Command::new("fc-match")
        .args(["-f", "%{family[0]}", "monospace"])
        .output()
        .ok()?;
    let name = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !name.is_empty()).then_some(name)
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn system_mono() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::{SYSTEM_UI, pick_mono, terminal_font, ui_font_family};

    #[test]
    fn interface_fonts_take_the_first_installed_family_of_their_stack() {
        let installed = names(&["Segoe UI", "Arial", "Georgia", "SimSun", "Microsoft YaHei"]);
        assert_eq!(ui_font_family("sans", &installed).as_ref(), "Arial");
        assert_eq!(ui_font_family("serif", &installed).as_ref(), "Georgia");
        assert_eq!(ui_font_family("system", &installed).as_ref(), SYSTEM_UI);
        let cjk = names(&["Microsoft YaHei", "SimSun"]);
        assert_eq!(ui_font_family("sans", &cjk).as_ref(), "Microsoft YaHei");
        assert_eq!(ui_font_family("serif", &cjk).as_ref(), "SimSun");
        assert_eq!(ui_font_family("serif", &[]).as_ref(), SYSTEM_UI);
        assert_eq!(ui_font_family("unknown", &installed).as_ref(), SYSTEM_UI);
        // One face by name, and what is left of it once it is uninstalled.
        assert_eq!(ui_font_family("SimSun", &cjk).as_ref(), "SimSun");
        assert_eq!(ui_font_family("MiSans", &cjk).as_ref(), SYSTEM_UI);
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn prefers_the_web_stack_order() {
        let installed = names(&["Ubuntu", "DejaVu Sans Mono", "JetBrainsMono Nerd Font Mono"]);
        assert_eq!(
            pick_mono(&installed, || None).as_deref(),
            Some("JetBrainsMono Nerd Font Mono")
        );
    }

    #[test]
    fn falls_back_to_the_installed_system_alias() {
        let installed = names(&["Ubuntu", "Iosevka"]);
        assert_eq!(
            pick_mono(&installed, || Some("Iosevka".into())).as_deref(),
            Some("Iosevka")
        );
        assert_eq!(pick_mono(&installed, || Some("Missing".into())), None);
    }

    #[test]
    fn terminal_leads_with_a_nerd_font_and_falls_back_for_icons() {
        let installed = names(&["Menlo", "JetBrainsMono NFM", "Symbols Nerd Font Mono"]);
        let font = terminal_font(&installed, "Menlo");
        assert_eq!(font.family.as_ref(), "JetBrainsMono NFM");
        assert_eq!(
            font.fallbacks.unwrap().fallback_list(),
            ["Symbols Nerd Font Mono"]
        );

        let installed = names(&["Menlo", "MesloLGS NF", "Hack Nerd Font Mono"]);
        let font = terminal_font(&installed, "Menlo");
        assert_eq!(font.family.as_ref(), "Menlo");
        assert_eq!(
            font.fallbacks.unwrap().fallback_list(),
            ["MesloLGS NF", "Hack Nerd Font Mono"]
        );

        let font = terminal_font(&names(&["Menlo"]), "Menlo");
        assert_eq!(font.family.as_ref(), "Menlo");
        assert!(font.fallbacks.is_none());
    }
}
