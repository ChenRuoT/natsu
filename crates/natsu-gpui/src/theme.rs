use gpui::{AnyElement, Div, Hsla, Role, Stateful, Svg, div, img, prelude::*, px, rgb, rgba, svg};
// Shared appearance tokens. Interaction fills use translucent content ink
// rather than opaque replacement greys.
pub(crate) const CHAT: u32 = 0x141414;
pub(crate) const TEXT: u32 = 0xebebeb;
pub(crate) const MUTED: u32 = 0x969696;
pub(crate) const ACCENT: u32 = 0x4da3f5;
pub(crate) const COLUMN: f32 = 832.;
/// The transcript's side padding inside `COLUMN`: the docked composer's
/// 10px inset, 1px border and 12px text padding, so prose lines up with the
/// composer's text as it scrolls past.
pub(crate) const COLUMN_PAD: f32 = 23.;
pub(crate) const TITLE_BAR_HEIGHT: f32 = 40.;
pub(crate) const TITLE_TAB_TEXT_SIZE: f32 = 13.;
pub(crate) const TITLE_TAB_MAX_WIDTH: f32 = 224.;
pub(crate) const PANE_HEADER_HEIGHT: f32 = 36.;
/// Every tab's plate: title, file and terminal tabs, and the new-tab button.
pub(crate) const TAB_PLATE_HEIGHT: f32 = 27.;
/// WCAG 2.2 SC 2.5.8 minimum pointer target size (24x24px).
pub(crate) const MIN_TARGET_SIZE: f32 = 24.;

/// Interactive element wrapper enforcing the WCAG 2.2 SC 2.5.8 24x24px minimum
/// pointer target while centering compact visual chrome inside.
pub(crate) fn interactive_target(id: impl Into<gpui::ElementId>, role: Role) -> Stateful<Div> {
    div()
        .id(id)
        .role(role)
        .min_w(px(MIN_TARGET_SIZE))
        .min_h(px(MIN_TARGET_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
}

/// Attachment previews keep a fixed crop, independent of image dimensions.
pub(crate) fn attachment_thumbnail(source: impl Into<gpui::ImageSource>) -> gpui::AnyElement {
    div()
        .size(px(36.))
        .min_w(px(36.))
        .min_h(px(36.))
        .max_w(px(36.))
        .max_h(px(36.))
        .flex_shrink_0()
        .rounded_lg()
        .overflow_hidden()
        .child(
            img(source)
                .size(px(36.))
                .aspect_square()
                .flex_shrink_0()
                .rounded_lg()
                .object_fit(gpui::ObjectFit::Cover),
        )
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq)]
struct Tokens {
    light: bool,
    ink: Hsla,
    accent: Hsla,
    user_accent: Option<Hsla>,
    shell: Hsla,
    pane: Hsla,
    body: Hsla,
    inset_pane: Hsla,
    syntax: [u32; 11],
    diff: [u32; 4],
    diff_strong: bool,
}
thread_local! {
    /// What views paint with: the target, or a step of the tween toward it.
    static TOKENS: std::cell::RefCell<Option<Tokens>> = const { std::cell::RefCell::new(None) };
    static TARGET: std::cell::RefCell<Option<Tokens>> = const { std::cell::RefCell::new(None) };
    static TWEEN: std::cell::Cell<Option<(Tokens, std::time::Instant)>> = const { std::cell::Cell::new(None) };
}
/// Switching to a project with other colors blends into them over this long.
const TWEEN_LENGTH: std::time::Duration = std::time::Duration::from_millis(360);

#[cfg(test)]
pub(crate) fn configure(p: &crate::settings::Preferences, system_light: bool) -> bool {
    configure_project(p, None, system_light, false)
}
/// Paint with `project`'s colors in place of the app-wide ones. With
/// `animate`, a change of colors blends from what is on screen; call again
/// each frame while [`tweening`] so the blend advances. Returns whether the
/// painted colors changed.
pub(crate) fn configure_project(
    p: &crate::settings::Preferences,
    project: Option<&natsu_core::project_appearance::ProjectTheme>,
    system_light: bool,
    animate: bool,
) -> bool {
    let light = p.theme == "light" || (p.theme == "system" && system_light);
    let (workspace_theme, accent_color, hue, saturation, dark_lightness) = match project {
        Some(t) => (
            t.workspace_theme.as_str(),
            t.accent_color.as_deref(),
            t.hue,
            t.saturation,
            t.dark_lightness,
        ),
        None => (
            p.workspace_theme.as_str(),
            p.accent_color.as_deref(),
            p.theme_hue,
            p.theme_saturation,
            p.theme_dark_lightness,
        ),
    };
    let palette = crate::settings::palette(workspace_theme, light);
    let glass = window_glass(p, system_light);
    // Both layouts derive their surface roles from the same saved settings.
    let shell = gpui::hsla(
        hue.min(360) as f32 / 360.,
        saturation.min(100) as f32 / 100.,
        if light {
            0.97
        } else {
            dark_lightness.min(30) as f32 / 100.
        },
        if glass {
            p.sidebar_opacity.clamp(15, 100) as f32 / 100.
        } else {
            1.
        },
    );
    // Tooltips, chips and drag previews: a light tint of their own over glass.
    let mut pane = shell;
    pane.a = if glass && p.body_glass { 0.28 } else { 1. };
    // The boxy layouts' main body, sidebar and right panel sit on the root's
    // shell fill, which already carries the sidebar opacity. With the opacity
    // applied to the main window the body adds nothing on top, or the window
    // would come out more opaque than the sidebar; otherwise it is solid.
    let mut body = shell;
    body.a = if glass && p.body_glass { 0. } else { 1. };
    // The window already paints its glass tint. A glass content card reveals
    // that layer directly; adding another tint would hide the desktop twice.
    // Solid content keeps its deeper dark tone or white light appearance.
    let mut inset_pane = shell;
    inset_pane.l = if light { 1. } else { shell.l * 0.45 };
    inset_pane.a = if glass && p.body_glass { 0. } else { 1. };
    let custom = accent_color
        .filter(|s| s.len() == 7)
        .and_then(|s| u32::from_str_radix(s.trim_start_matches('#'), 16).ok());
    let tokens = Tokens {
        light,
        ink: rgb(palette.content).into(),
        accent: rgb(custom.unwrap_or(palette.accent)).into(),
        user_accent: custom.map(|c| rgb(c).into()),
        shell,
        pane,
        body,
        inset_pane,
        diff: diff_palette(&p.diff_palette, light),
        diff_strong: p.diff_palette == "high-contrast",
        syntax: syntax_palette(workspace_theme, light),
    };
    let now = std::time::Instant::now();
    if TARGET.with(|t| t.replace(Some(tokens))) != Some(tokens) {
        let shown = TOKENS.with(|t| *t.borrow());
        // A light/dark flip repaints too much at once to blend well.
        TWEEN.set(
            shown
                .filter(|shown| animate && shown.light == light)
                .map(|shown| (shown, now)),
        );
    }
    let painted = match TWEEN.get() {
        Some((from, start)) => {
            let t = (now - start).as_secs_f32() / TWEEN_LENGTH.as_secs_f32();
            if t >= 1. {
                TWEEN.set(None);
                tokens
            } else {
                // Ease out: quick to respond, gentle to settle.
                from.mix(&tokens, 1. - (1. - t).powi(3))
            }
        }
        None => tokens,
    };
    TOKENS.with(|current| current.replace(Some(painted)) != Some(painted))
}
/// Whether colors are still blending toward a project's theme.
pub(crate) fn tweening() -> bool {
    TWEEN.get().is_some()
}
impl Tokens {
    fn mix(&self, to: &Self, t: f32) -> Self {
        let color = |a: Hsla, b: Hsla| -> Hsla {
            let (a, b) = (a.to_rgb(), b.to_rgb());
            gpui::Rgba {
                r: a.r + (b.r - a.r) * t,
                g: a.g + (b.g - a.g) * t,
                b: a.b + (b.b - a.b) * t,
                a: a.a + (b.a - a.a) * t,
            }
            .into()
        };
        let hex = |a: u32, b: u32| -> u32 {
            [16, 8, 0].iter().fold(0, |out, shift| {
                let (a, b) = (((a >> shift) & 0xff) as f32, ((b >> shift) & 0xff) as f32);
                out | (((a + (b - a) * t).round() as u32) << shift)
            })
        };
        Self {
            ink: color(self.ink, to.ink),
            accent: color(self.accent, to.accent),
            // Going to or from the theme's own accent blends through it.
            user_accent: match (self.user_accent, to.user_accent) {
                (None, None) => None,
                (from, to_accent) => Some(color(
                    from.unwrap_or(self.accent),
                    to_accent.unwrap_or(to.accent),
                )),
            },
            shell: color(self.shell, to.shell),
            pane: color(self.pane, to.pane),
            body: color(self.body, to.body),
            inset_pane: color(self.inset_pane, to.inset_pane),
            syntax: std::array::from_fn(|i| hex(self.syntax[i], to.syntax[i])),
            diff: std::array::from_fn(|i| hex(self.diff[i], to.diff[i])),
            ..*to
        }
    }
}

/// Platforms whose compositor blurs the desktop behind the window: macOS
/// vibrancy and Windows Acrylic. Linux blur is compositor-dependent, so it
/// stays opaque rather than exposing the raw desktop.
pub(crate) const GLASS_PLATFORM: bool = cfg!(any(target_os = "macos", target_os = "windows"));
/// A glass platform whose transparency effects are on: with Windows'
/// Transparency effects off the backdrop is a flat near-black fill.
pub(crate) fn glass_available() -> bool {
    GLASS_PLATFORM && crate::system_transparency::enabled()
}
pub(crate) fn window_glass(p: &crate::settings::Preferences, system_light: bool) -> bool {
    glass_available() && p.theme != "light" && !(p.theme == "system" && system_light)
}
/// What the compositor puts behind a window that does or doesn't paint glass.
pub(crate) fn window_backdrop(glass: bool) -> gpui::WindowBackgroundAppearance {
    if glass && glass_available() {
        gpui::WindowBackgroundAppearance::Blurred
    } else {
        gpui::WindowBackgroundAppearance::Opaque
    }
}
pub(crate) fn accent_color() -> Hsla {
    TOKENS.with(|t| {
        t.borrow()
            .as_ref()
            .map(|t| t.accent)
            .unwrap_or_else(|| rgb(ACCENT).into())
    })
}
pub(crate) fn content(alpha: f32) -> Hsla {
    let mut color: Hsla = TOKENS.with(|t| {
        t.borrow()
            .as_ref()
            .map(|t| t.ink)
            .unwrap_or_else(|| rgb(TEXT).into())
    });
    color.a = alpha;
    color
}

/// `[data-composer-box]::before` uses content ink at 3% over its backdrop.
/// Light mode instead gives the box the solid `background-base` surface.
pub(crate) fn composer_fill() -> Hsla {
    let light = TOKENS.with(|tokens| tokens.borrow().as_ref().is_some_and(|t| t.light));
    if light {
        let mut background = shell_fill();
        background.a = 1.;
        background
    } else {
        content(0.03)
    }
}

/// The inset composer's frost; the solid light surface has no backdrop blur.
pub(crate) fn composer_blur() -> f32 {
    let light = TOKENS.with(|tokens| tokens.borrow().as_ref().is_some_and(|t| t.light));
    if light { 0. } else { 24. }
}

/// The accent picked in Settings; `None` keeps the theme's neutral ink.
fn user_accent() -> Option<Hsla> {
    TOKENS.with(|t| t.borrow().as_ref().and_then(|t| t.user_accent))
}
/// `var(--user-accent-color, var(--color-accent))`.
pub(crate) fn picked_accent() -> Hsla {
    user_accent().unwrap_or_else(accent_color)
}
/// `.user-message-bubble`: a picked accent tints sent messages at 24%.
pub(crate) fn user_bubble_fill() -> Hsla {
    user_accent().map_or(content(0.1), |a| a.opacity(0.24))
}
/// `.user-message-bubble[data-draft]`: an 8% wash inside a 38% dashed edge.
pub(crate) fn draft_bubble_fill() -> Hsla {
    user_accent().map_or(content(0.04), |a| a.opacity(0.08))
}
pub(crate) fn draft_bubble_edge() -> Hsla {
    user_accent().map_or(content(0.3), |a| a.opacity(0.38))
}
/// `.primary-action` under `has-user-accent`: the accent, with black or white
/// ink by its relative luminance; `None` keeps the default solid button.
pub(crate) fn primary_action(enabled: bool) -> Option<(Hsla, Hsla)> {
    let accent = user_accent()?;
    if !enabled {
        return Some((accent.opacity(0.28), content(0.35)));
    }
    Some((
        accent,
        if relative_luminance(accent) > 0.179 {
            black(1.)
        } else {
            white(1.)
        },
    ))
}

fn relative_luminance(color: Hsla) -> f32 {
    let rgba = color.to_rgb();
    let linear = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(rgba.r) + 0.7152 * linear(rgba.g) + 0.0722 * linear(rgba.b)
}

/// Amber warning text for a destructive action on a themed surface.
pub(crate) fn warning_ink() -> Hsla {
    rgb(if is_light() { 0x92400e } else { 0xfbbf24 }).into()
}

/// Selected text is tinted with the accent; light surfaces get a paler wash
/// so dark ink stays readable on top.
pub(crate) fn text_selection() -> Hsla {
    accent_color().opacity(if is_light() { 0.2 } else { 0.35 })
}

/// Light mode lifts the solid composer off the matching page with a soft
/// two-layer drop; dark mode's frosted box needs no shadow.
pub(crate) fn composer_shadow() -> Vec<gpui::BoxShadow> {
    if !is_light() {
        return Vec::new();
    }
    vec![
        gpui::BoxShadow::new(px(0.), px(1.), black(0.04)).blur_radius(px(2.)),
        gpui::BoxShadow::new(px(0.), px(6.), black(0.07))
            .blur_radius(px(20.))
            .spread_radius(px(-4.)),
    ]
}

/// Light themes paint floating surfaces opaque instead of frosting them.
pub(crate) fn is_light() -> bool {
    TOKENS.with(|tokens| tokens.borrow().as_ref().is_some_and(|t| t.light))
}
/// The opaque card behind popovers and modals in light themes, and wherever
/// the renderer has no backdrop blur.
pub(crate) fn floating_fill() -> Hsla {
    let mut fill = if is_light() {
        inset_pane_fill()
    } else {
        pane_fill()
    };
    if is_light() {
        fill.l = fill.l.max(0.995);
    }
    fill.a = 1.;
    fill
}

pub(crate) fn composer_border(focused: bool) -> Hsla {
    content(if focused { 0.2 } else { 0.1 })
}

pub(crate) fn title_tab_fill(selected: bool, hovered: bool) -> Hsla {
    content(if selected {
        0.1
    } else if hovered {
        0.07
    } else {
        0.04
    })
}

/// The plate for session tabs in the title bar.
/// Headline ink owns inactive dimming; the plate never fades its children.
/// Its icon tile sits as far from the left edge as from the top and bottom.
pub(crate) fn title_tab_plate(selected: bool, hovered: bool) -> Div {
    div()
        .h(px(TAB_PLATE_HEIGHT))
        .rounded_md()
        .pl(px(crate::tab_tile::tab_tile_inset()))
        .pr_2()
        .flex()
        .items_center()
        .bg(title_tab_fill(selected, hovered))
}
pub(crate) fn shell_fill() -> Hsla {
    if let Some(fill) = TOKENS.with(|t| t.borrow().as_ref().map(|t| t.shell)) {
        return fill;
    }
    if GLASS_PLATFORM {
        // #0d0d0d at 80%, with the stylesheet's #ebebeb 5% wash above it.
        rgba(0x1b1b1bcf).into()
    } else {
        rgb(0x181818).into()
    }
}
pub(crate) fn pane_fill() -> Hsla {
    if let Some(fill) = TOKENS.with(|t| t.borrow().as_ref().map(|t| t.pane)) {
        return fill;
    }
    if GLASS_PLATFORM {
        rgba(0x06060666).into()
    } else {
        rgb(CHAT).into()
    }
}
/// The boxy layouts' main body, sidebar and right panel, painted over the
/// root's [`shell_fill`]. Transparent when the sidebar opacity also applies to
/// the main window, so body and sidebar composite to the same color.
pub(crate) fn body_fill() -> Hsla {
    if let Some(fill) = TOKENS.with(|t| t.borrow().as_ref().map(|t| t.body)) {
        return fill;
    }
    let mut fill = pane_fill();
    fill.a = 1.;
    fill
}
/// `--color-background-base`: the theme's opaque surface, also the ink on
/// solid `bg-content` buttons.
pub(crate) fn background_base() -> Hsla {
    let mut base = shell_fill();
    base.a = 1.;
    base
}
/// `--zen-rail`: ink 14% over the opaque base, the tree rails under tool
/// phases and orchestrator/operator rows. Opaque, so the curve and spine
/// overlapping where they meet don't stack into a brighter pixel.
pub(crate) fn rail_color() -> Hsla {
    let (base, ink) = (background_base().to_rgb(), content(1.).to_rgb());
    let mix = |b: f32, i: f32| b + (i - b) * 0.14;
    gpui::Rgba {
        r: mix(base.r, ink.r),
        g: mix(base.g, ink.g),
        b: mix(base.b, ink.b),
        a: 1.,
    }
    .into()
}
/// Apply to surrounding chrome, leaving the content on the window's glass.
pub(crate) fn inset_chrome_wash() -> Hsla {
    content(0.05)
}
pub(crate) fn inset_pane_fill() -> Hsla {
    TOKENS
        .with(|tokens| tokens.borrow().as_ref().map(|t| t.inset_pane))
        .unwrap_or_else(pane_fill)
}
pub(crate) fn section_label(label: &'static str) -> Div {
    div()
        .h(px(28.))
        .px_2()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_1()
        .text_size(px(12.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(content(0.5))
        .child(div().flex_1().child(label))
}
pub(crate) fn icon(path: &'static str, side: f32) -> Svg {
    svg()
        .path(path)
        .size(px(side))
        .text_color(content(0.5))
        .flex_shrink_0()
}
/// A provider's brand fill for its icon tile, top and bottom of a gentle
/// gradient. `None` for a multicolour logo that keeps a light tile.
pub(crate) fn provider_tile(provider: &str) -> Option<(Hsla, Hsla)> {
    let (top, bottom) = match provider {
        "claude" => (0xE3876A, 0xD06A49),
        "antigravity" => return None,
        // The violet-to-pink of its mark.
        "omp" => (0xC45BE0, 0x8A5CF2),
        "cursor" | "grok" | "pi" | "fx" => (0x343434, 0x161616),
        "opencode" => (0x3B3636, 0x1F1C1C),
        "hermes" | "devin" => (0x3A3A3E, 0x1E1E22),
        // DeepSeek's blue.
        "dsh" => (0x5878FF, 0x3D58E0),
        // Codex: the blue of its mark's gradient.
        _ => (0x7A8CFF, 0x4048FF),
    };
    Some((rgb(top).into(), rgb(bottom).into()))
}

/// The provider's mark in white, to sit on its [`provider_tile`] colour.
/// A multicolour logo sits on a neutral tile in that tile's ink.
pub(crate) fn provider_glyph(provider: &str, side: f32) -> AnyElement {
    let (path, scale) = match provider {
        // A multicolour logo on a neutral tile: one colour, like the rest.
        "antigravity" => {
            return svg()
                .path("antigravity.svg")
                .size(px(side))
                .text_color(crate::tab_tile::tile_ink())
                .flex_shrink_0()
                .into_any_element();
        }
        // Codex's mark without the white disc behind it, so the prompt cut
        // out of it shows the tile's colour.
        "codex" => ("codex-glyph.svg", 1.),
        "claude" => ("claude.svg", 1.),
        "cursor" => ("cursor.svg", 1.),
        "grok" => ("grok.svg", 1.),
        "opencode" => ("opencode.svg", 1.),
        "pi" => ("pi.svg", 1.),
        "omp" => ("omp.svg", 1.),
        "fx" => ("fx.svg", 1.),
        "hermes" => ("hermes.svg", 0.72),
        "devin" => ("devin.svg", 0.88),
        "dsh" => ("dsh.svg", 0.9),
        _ => ("codex-glyph.svg", 1.),
    };
    svg()
        .path(path)
        .size(px(side * scale))
        .text_color(gpui::white())
        .flex_shrink_0()
        .into_any_element()
}

pub(crate) fn provider_icon(provider: &str, side: f32) -> Div {
    let (path, monochrome, scale) = match provider {
        "claude" => ("claude.svg", false, 1.),
        "cursor" => ("cursor.svg", true, 1.),
        "grok" => ("grok.svg", true, 1.),
        "opencode" => ("opencode.svg", true, 1.),
        "antigravity" => ("antigravity.svg", false, 1.),
        "pi" => ("pi.svg", true, 1.),
        "omp" => ("omp.svg", false, 1.),
        "fx" => ("fx.svg", true, 1.),
        "hermes" => ("hermes.svg", true, 0.72),
        "devin" => ("devin.svg", true, 0.88),
        "dsh" => ("dsh.svg", true, 0.9),
        _ => ("codex.svg", false, 1.),
    };
    // Like React's currentColor / CSS masks, GPUI's SVG mask follows the theme.
    // Image rendering preserves brand colors but has no inherited currentColor.
    let mark = if monochrome {
        svg()
            .path(path)
            .size(px(side * scale))
            .text_color(content(1.))
            .flex_shrink_0()
            .into_any_element()
    } else {
        img(path).size(px(side)).flex_shrink_0().into_any_element()
    };
    div()
        .size(px(side))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(mark)
}
pub(crate) fn icon_button(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    path: &'static str,
) -> Stateful<Div> {
    icon_button_hover(id, label, path, 0.1)
}
pub(crate) fn icon_button_hover(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    path: &'static str,
    hover_alpha: f32,
) -> Stateful<Div> {
    chrome_button(id, label, path, true, hover_alpha)
}
pub(crate) fn icon_button_enabled(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    path: &'static str,
    enabled: bool,
) -> Stateful<Div> {
    chrome_button(id, label, path, enabled, 0.1)
}
fn chrome_button(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    path: &'static str,
    enabled: bool,
    hover_alpha: f32,
) -> Stateful<Div> {
    interactive_target(id, Role::Button)
        .aria_label(label)
        .group("chrome-button")
        .cursor_pointer()
        .size(px(MIN_TARGET_SIZE))
        .rounded_md()
        .text_color(content(if enabled { 0.5 } else { 0.25 }))
        .when(enabled, |d| {
            d.hover(|s| s.bg(content(hover_alpha)).text_color(content(1.)))
        })
        .child(
            icon(path, 14.)
                .text_color(content(if enabled { 0.5 } else { 0.25 }))
                .when(enabled, |i| {
                    i.group_hover("chrome-button", |s| s.text_color(content(1.)))
                }),
        )
}
// `.primary-action` paints with literal white and black, not theme ink.
pub(crate) fn white(alpha: f32) -> Hsla {
    gpui::hsla(0., 0., 1., alpha)
}
pub(crate) fn black(alpha: f32) -> Hsla {
    gpui::hsla(0., 0., 0., alpha)
}

const SYNTAX_KEYS: [&str; 11] = [
    "keyword", "callable", "string", "type", "tag", "number", "comment", "property", "meta",
    "invalid", "heading",
];
fn syntax_palette(theme: &str, light: bool) -> [u32; 11] {
    static PALETTES: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
    let palettes = PALETTES.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/editor-palettes.json"))
            .expect("bundled editor palettes")
    });
    let palette = palettes.get(theme).unwrap_or(&palettes["default"]);
    let palette = &palette[if light { "light" } else { "dark" }];
    SYNTAX_KEYS.map(|key| {
        u32::from_str_radix(
            palette[key]
                .as_str()
                .unwrap_or("#ebebeb")
                .trim_start_matches('#'),
            16,
        )
        .unwrap_or(0xebebeb)
    })
}
pub(crate) fn syntax_color(kind: &str) -> Hsla {
    let name = kind
        .strip_prefix("var(--syntax-")
        .and_then(|s| s.strip_suffix(')'));
    let index = if kind == "var(--color-markdown-heading)" {
        Some(10)
    } else {
        name.and_then(|name| SYNTAX_KEYS.iter().position(|key| *key == name))
    };
    index.map_or_else(
        || content(1.),
        |index| {
            let color = TOKENS
                .with(|t| t.borrow().as_ref().map(|t| t.syntax[index]))
                .unwrap_or_else(|| syntax_palette("default", false)[index]);
            rgb(color).into()
        },
    )
}

fn diff_palette(name: &str, light: bool) -> [u32; 4] {
    match (name, light) {
        ("colorblind", false) => [0x388bfd, 0xdb6d28, 0x79c0ff, 0xffa657],
        ("colorblind", true) => [0x0969da, 0xbc4c00, 0x0550ae, 0x953800],
        ("high-contrast", false) => [0x58a6ff, 0xf0883e, 0xcae8ff, 0xffdfb6],
        ("high-contrast", true) => [0x0550ae, 0x953800, 0x032563, 0x471700],
        (_, true) => [0x10b981, 0xf43f5e, 0x047857, 0xbe123c],
        _ => [0x10b981, 0xf43f5e, 0x6ee7b7, 0xfda4af],
    }
}
pub(crate) fn diff_foreground(add: bool) -> Hsla {
    let index = if add { 2 } else { 3 };
    let color = TOKENS
        .with(|t| t.borrow().as_ref().map(|t| t.diff[index]))
        .unwrap_or_else(|| diff_palette("default", false)[index]);
    rgb(color).into()
}
pub(crate) fn diff_background(add: bool, gutter: bool) -> Hsla {
    let index = if add { 0 } else { 1 };
    let (color, strong) = TOKENS
        .with(|t| t.borrow().as_ref().map(|t| (t.diff[index], t.diff_strong)))
        .unwrap_or((diff_palette("default", false)[index], false));
    let mut color: Hsla = rgb(color).into();
    color.a = match (gutter, strong) {
        (true, true) => 0.45,
        (true, false) => 0.25,
        (false, true) => 0.28,
        _ => 0.15,
    };
    color
}

#[cfg(test)]
mod composer_tests {
    use super::*;

    #[test]
    fn composer_surface_matches_react_dark_ink_and_solid_light_background() {
        struct Restore(Option<Tokens>);
        impl Drop for Restore {
            fn drop(&mut self) {
                TOKENS.with(|tokens| *tokens.borrow_mut() = self.0);
            }
        }
        let _restore = Restore(TOKENS.with(|tokens| *tokens.borrow()));
        let mut preferences = crate::settings::Preferences::default();
        configure(&preferences, false);
        assert_eq!(composer_fill(), content(0.03));
        assert_eq!(composer_blur(), 24.);
        assert_eq!(composer_border(false), content(0.1));
        assert_eq!(composer_border(true), content(0.2));

        preferences.theme = "light".into();
        preferences.theme_hue = 180;
        preferences.theme_saturation = 20;
        configure(&preferences, false);
        assert_eq!(composer_fill(), gpui::hsla(0.5, 0.2, 0.97, 1.));
        assert_eq!(composer_blur(), 0.);
        assert_eq!(composer_border(false), content(0.1));
        assert_eq!(composer_border(true), content(0.2));
    }

    #[test]
    fn preset_surfaces_keep_inverse_buttons_and_discard_warnings_readable() {
        let contrast = |a, b| {
            let a = relative_luminance(a);
            let b = relative_luminance(b);
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for &(id, _, _, _) in crate::settings::PALETTES {
            for theme in ["light", "dark"] {
                configure(
                    &crate::settings::Preferences {
                        theme: theme.into(),
                        workspace_theme: id.into(),
                        sidebar_opacity: 30,
                        body_glass: true,
                        ..Default::default()
                    },
                    false,
                );
                let base = background_base();
                assert_eq!(base.a, 1., "{id} {theme}");
                for ink in [content(1.), warning_ink()] {
                    assert!(
                        contrast(ink, base) >= 4.5,
                        "{id} {theme} {ink:?} on {base:?}"
                    );
                }
            }
        }
        configure(&crate::settings::Preferences::default(), false);
    }

    /// Replace `#[cfg(test)]` items with spaces while preserving line breaks so
    /// line numbers stay accurate for diagnostics.
    fn strip_cfg_test_items(source: &str) -> String {
        let bytes = source.as_bytes();
        let mut out = bytes.to_vec();
        let needle = b"#[cfg(test)]";
        let mut pos = 0;
        while let Some(rel) = source[pos..].find("#[cfg(test)]") {
            let start = pos + rel;
            let mut i = start + needle.len();
            while i < bytes.len() && bytes[i] != b'{' && bytes[i] != b';' {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let end = if bytes[i] == b';' {
                i + 1
            } else {
                let mut depth = 1usize;
                i += 1;
                while i < bytes.len() && depth > 0 {
                    match bytes[i] {
                        b'{' => depth += 1,
                        b'}' => depth -= 1,
                        _ => {}
                    }
                    i += 1;
                }
                i
            };
            for b in &mut out[start..end] {
                if *b != b'\n' {
                    *b = b' ';
                }
            }
            pos = end;
        }
        String::from_utf8(out).expect("valid UTF-8")
    }

    fn find_matching_paren(s: &str, open_idx: usize) -> Option<usize> {
        let bytes = s.as_bytes();
        let mut depth = 0usize;
        let mut in_str = false;
        let mut i = open_idx;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'"' && (i == 0 || bytes[i - 1] != b'\\') {
                in_str = !in_str;
            } else if !in_str {
                if b == b'(' {
                    depth += 1;
                } else if b == b')' {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(i);
                    }
                }
            }
            i += 1;
        }
        None
    }

    fn is_undersized_method_call(call: &str) -> Option<String> {
        const UNDERSIZED_TW: &[&str] = &[
            ".size_0p5()",
            ".size_1()",
            ".size_1p5()",
            ".size_2()",
            ".size_2p5()",
            ".size_3()",
            ".size_3p5()",
            ".size_4()",
            ".size_5()",
            ".w_0p5()",
            ".w_1()",
            ".w_1p5()",
            ".w_2()",
            ".w_2p5()",
            ".w_3()",
            ".w_3p5()",
            ".w_4()",
            ".w_5()",
            ".h_0p5()",
            ".h_1()",
            ".h_1p5()",
            ".h_2()",
            ".h_2p5()",
            ".h_3()",
            ".h_3p5()",
            ".h_4()",
            ".h_5()",
        ];
        let compact: String = call.chars().filter(|c| !c.is_whitespace()).collect();
        if UNDERSIZED_TW.contains(&compact.as_str()) {
            return Some(compact);
        }
        for prefix in [".size(px(", ".w(px(", ".h(px("] {
            if let Some(rest) = compact.strip_prefix(prefix)
                && let Some(num) = rest.strip_suffix("))")
                && let Ok(val) = num.parse::<f32>()
                && val < MIN_TARGET_SIZE
            {
                return Some(compact);
            }
        }
        None
    }

    fn scan_target_size_violations(rel_path: &str, source: &str) -> Vec<String> {
        let prod = strip_cfg_test_items(source);
        let lines: Vec<&str> = prod.lines().collect();
        let bytes = prod.as_bytes();
        let mut violations = Vec::new();

        // Collect all interactive element anchor positions:
        // 1) `.role(Role::Button|Switch|Slider)` (or `gpui::Role::...`)
        // 2) `interactive_target(..., Role::Button|Switch|Slider)`
        // 3) Button helper overrides (`tool_button(`, `icon_button(`, `icon_action(`)
        let mut anchors: Vec<usize> = Vec::new();
        for pat in [
            "Role::Button",
            "Role::Switch",
            "Role::Slider",
            "tool_button(",
            "icon_button(",
            "icon_button_hover(",
            "icon_button_enabled(",
            "icon_action(",
        ] {
            let mut search = 0;
            while let Some(rel) = prod[search..].find(pat) {
                let idx = search + rel;
                // Ignore function definitions like `fn tool_button(`
                let before = prod[..idx].trim_end();
                if !before.ends_with("fn") {
                    if pat.starts_with("Role::") {
                        // `Role::*` appears inside `.role(...)` or `interactive_target(..., Role::*)`;
                        // step out to just before the enclosing `(` so chain scanning sees the full builder.
                        let mut k = idx;
                        let mut d = 0usize;
                        while k > 0 {
                            match bytes[k - 1] {
                                b')' => d += 1,
                                b'(' => {
                                    if d == 0 {
                                        anchors.push(k - 1);
                                        break;
                                    }
                                    d -= 1;
                                }
                                _ => {}
                            }
                            k -= 1;
                        }
                    } else {
                        anchors.push(idx);
                    }
                }
                search = idx + pat.len();
            }
        }
        anchors.sort_unstable();
        anchors.dedup();

        let mut reported = std::collections::HashSet::new();
        for anchor in anchors {
            // Walk backwards to the start of this builder expression at depth 0.
            let mut pdepth = 0usize;
            let mut bdepth = 0usize;
            let mut i = anchor;
            while i > 0 {
                match bytes[i - 1] {
                    b')' => pdepth += 1,
                    b'(' => {
                        if pdepth == 0 {
                            break;
                        }
                        pdepth -= 1;
                    }
                    b'}' => bdepth += 1,
                    b'{' => {
                        if bdepth == 0 {
                            break;
                        }
                        bdepth -= 1;
                    }
                    b';' | b',' if pdepth == 0 && bdepth == 0 => break,
                    _ => {}
                }
                i -= 1;
            }
            let chain_start = i;

            // Walk forwards across the builder chain at depth 0, inspecting sizing calls
            // on the element itself (and inside `.when`/`.when_some`/`.map` closures that
            // do not construct nested `.child(...)` elements).
            let mut cur = chain_start;
            let mut pd = 0usize;
            let mut bd = 0usize;
            let mut in_str = false;
            while cur < bytes.len() {
                let b = bytes[cur];
                if b == b'"' && (cur == 0 || bytes[cur - 1] != b'\\') {
                    in_str = !in_str;
                } else if !in_str {
                    match b {
                        b'(' => pd += 1,
                        b')' => {
                            if pd == 0 {
                                break;
                            }
                            pd -= 1;
                        }
                        b'{' => bd += 1,
                        b'}' => {
                            if bd == 0 {
                                break;
                            }
                            bd -= 1;
                        }
                        b';' | b',' if pd == 0 && bd == 0 && cur > anchor => break,
                        b'.' if pd == 0 && bd == 0 => {
                            let rest = &prod[cur + 1..];
                            let name_len = rest
                                .bytes()
                                .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
                                .count();
                            let name = &rest[..name_len];
                            let after_name = cur + 1 + name_len;
                            let ws = prod[after_name..]
                                .bytes()
                                .take_while(|c| c.is_ascii_whitespace())
                                .count();
                            let paren_idx = after_name + ws;
                            if paren_idx < bytes.len()
                                && bytes[paren_idx] == b'('
                                && let Some(close_idx) = find_matching_paren(&prod, paren_idx)
                            {
                                let call_str = &prod[cur..=close_idx];
                                let mut check_calls: Vec<(usize, String)> = Vec::new();
                                if let Some(bad) = is_undersized_method_call(call_str) {
                                    check_calls.push((cur, bad));
                                } else if matches!(name, "when" | "when_some" | "map")
                                    && !call_str.contains(".child(")
                                    && !call_str.contains(".children(")
                                {
                                    // Scan chained calls inside the closure body.
                                    let mut inner = paren_idx + 1;
                                    while inner < close_idx {
                                        if bytes[inner] == b'.' {
                                            let irest = &prod[inner + 1..close_idx];
                                            let iname_len = irest
                                                .bytes()
                                                .take_while(|c| {
                                                    c.is_ascii_alphanumeric() || *c == b'_'
                                                })
                                                .count();
                                            let iafter = inner + 1 + iname_len;
                                            if iafter < close_idx
                                                && bytes[iafter] == b'('
                                                && let Some(iclose) =
                                                    find_matching_paren(&prod, iafter)
                                                && iclose <= close_idx
                                                && let Some(bad) =
                                                    is_undersized_method_call(&prod[inner..=iclose])
                                            {
                                                check_calls.push((inner, bad));
                                            }
                                        }
                                        inner += 1;
                                    }
                                }
                                for (offset, bad) in check_calls {
                                    let line_no = prod[..offset].matches('\n').count() + 1;
                                    let exempt = lines
                                        .get(line_no.saturating_sub(1))
                                        .is_some_and(|l| l.contains("wcag-target-size-exempt:"))
                                        || lines.get(line_no.saturating_sub(2)).is_some_and(|l| {
                                            l.contains("wcag-target-size-exempt:")
                                        });
                                    if !exempt && reported.insert((line_no, bad.clone())) {
                                        violations.push(format!("{rel_path}:{line_no}: {bad}"));
                                    }
                                }
                                cur = close_idx;
                            }
                        }
                        _ => {}
                    }
                }
                cur += 1;
            }
        }
        violations
    }

    fn collect_rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .expect("read src dir")
            .filter_map(Result::ok)
            .collect();
        entries.sort_by_key(|e| e.path());
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    #[test]
    fn interactive_controls_meet_wcag_minimum_target_size() {
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs_files(&src_dir, &mut files);
        let mut violations = Vec::new();
        for path in files {
            let rel = path
                .strip_prefix(&src_dir)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let source = std::fs::read_to_string(&path).expect("read source file");
            violations.extend(scan_target_size_violations(&rel, &source));
        }
        assert!(
            violations.is_empty(),
            "Found interactive controls below MIN_TARGET_SIZE ({MIN_TARGET_SIZE}px) \
             violating WCAG 2.2 SC 2.5.8:\n{}",
            violations.join("\n")
        );
    }

    #[test]
    fn target_size_audit_catches_undersized_controls_and_allows_exemptions() {
        let sample = r#"
            fn render() {
                let a = div().id("a").role(Role::Button).size(px(20.));
                let b = div().id("b").role(Role::Switch).h(px(16.));
                let c = div().id("c").role(Role::Slider).h(px(12.));
                let d = div().id("d").role(Role::Button).size_4();
                let e = tool_button("e", "E", "x", true).size(px(20.));
                let ok = interactive_target("ok", Role::Button).size(px(24.));
                let exempt = div()
                    .id("ex")
                    .role(Role::Button)
                    // wcag-target-size-exempt: inline exception test
                    .h(px(16.));
            }
        "#;
        let violations = scan_target_size_violations("sample.rs", sample);
        assert_eq!(violations.len(), 5, "violations: {violations:?}");
        assert!(violations.iter().any(|v| v.contains(".size(px(20.))")));
        assert!(violations.iter().any(|v| v.contains(".h(px(16.))")));
        assert!(violations.iter().any(|v| v.contains(".h(px(12.))")));
        assert!(violations.iter().any(|v| v.contains(".size_4()")));
    }

    /// `layers` painted in order over an opaque `backdrop` (source-over).
    fn composite(backdrop: gpui::Rgba, layers: &[Hsla]) -> [f32; 3] {
        layers
            .iter()
            .fold([backdrop.r, backdrop.g, backdrop.b], |out, layer| {
                let l = layer.to_rgb();
                [
                    l.r * l.a + out[0] * (1. - l.a),
                    l.g * l.a + out[1] * (1. - l.a),
                    l.b * l.a + out[2] * (1. - l.a),
                ]
            })
    }

    #[test]
    fn main_window_composites_like_the_sidebar_at_every_opacity() {
        struct Restore(Option<Tokens>);
        impl Drop for Restore {
            fn drop(&mut self) {
                TOKENS.with(|tokens| *tokens.borrow_mut() = self.0);
            }
        }
        let _restore = Restore(TOKENS.with(|tokens| *tokens.borrow()));
        let mut preferences = crate::settings::Preferences {
            theme: "dark".into(),
            ..Default::default()
        };
        // Black and white desktops behind the glass: matching both means the
        // two stacks have the same color and the same opacity.
        let desktop = |v: f32| gpui::Rgba {
            r: v,
            g: v,
            b: v,
            a: 1.,
        };
        let desktops = [desktop(0.), desktop(1.)];
        for opacity in [15, 40, 63, 85, 100] {
            preferences.sidebar_opacity = opacity;
            preferences.body_glass = true;
            configure(&preferences, false);
            if GLASS_PLATFORM {
                assert_eq!(shell_fill().a, opacity as f32 / 100.);
            }
            for desktop in desktops {
                // The root paints the shell under everything. The boxy
                // layouts' main body (and the original layout's sidebar and
                // right panel) add `body_fill`; the inset card adds its own.
                let sidebar = composite(desktop, &[shell_fill()]);
                let mut stacks = vec![composite(desktop, &[shell_fill(), body_fill()])];
                // Without glass the inset card keeps its deeper solid tone.
                if GLASS_PLATFORM {
                    stacks.push(composite(desktop, &[shell_fill(), inset_pane_fill()]));
                }
                for stack in stacks {
                    for (a, b) in stack.iter().zip(sidebar) {
                        assert!((a - b).abs() < 1e-5, "{opacity}%: {stack:?} vs {sidebar:?}");
                    }
                }
            }
            // Off, the main window is solid whatever the sidebar does.
            preferences.body_glass = false;
            configure(&preferences, false);
            assert_eq!(body_fill().a, 1.);
            assert_eq!(inset_pane_fill().a, 1.);
        }
    }

    #[test]
    fn project_colors_replace_the_app_colors_and_blend_in() {
        let preferences = crate::settings::Preferences::default();
        configure(&preferences, false);
        let app_accent = accent_color();
        let theme = natsu_core::project_appearance::ProjectTheme {
            accent_color: Some("#ef4444".into()),
            hue: 20,
            saturation: 40,
            ..Default::default()
        };
        assert!(configure_project(&preferences, Some(&theme), false, true));
        assert!(tweening());
        // The blend starts from the colors on screen.
        assert_eq!(accent_color(), app_accent);
        std::thread::sleep(TWEEN_LENGTH);
        configure_project(&preferences, Some(&theme), false, true);
        assert!(!tweening());
        assert_eq!(accent_color(), rgb(0xef4444).into());
        assert_eq!(picked_accent(), rgb(0xef4444).into());
        assert_eq!(shell_fill().h, 20. / 360.);
        // Without animation the app colors return at once.
        assert!(configure_project(&preferences, None, false, false));
        assert!(!tweening());
        assert_eq!(accent_color(), app_accent);
    }
}
