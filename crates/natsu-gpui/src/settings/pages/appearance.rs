//! The Appearance page, made of Natsu UI. A sample window on top shows what the
//! settings below it do.
use crate::settings::{
    Palette, SettingsEvent, SettingsView, SliderKind, preferences::UI_SCALE_PERCENTS, preview,
};
use crate::theme::*;
use gpui::{AnyElement, Context, SharedString, div, prelude::*, px, rgb};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_ui::{Accent, Button, Face, Faces, Row, Select, Swatches, TextInput, Tiles};

/// ACCENT_COLOR_PRESETS, after the Default swatch.
pub(crate) const ACCENTS: [(u32, &str); 6] = [
    (0x4da3f5, "Blue"),
    (0x8b5cf6, "Violet"),
    (0xec4899, "Pink"),
    (0xef4444, "Red"),
    (0xf59e0b, "Orange"),
    (0x10b981, "Green"),
];

const EFFECTS: [(&str, &str); 6] = [
    ("none", "None"),
    ("dither", "Dither"),
    ("ascii", "ASCII"),
    ("halftone", "Halftone"),
    ("scanlines", "Scanlines"),
    ("gradient-blur", "Haze"),
];
fn effect_description(effect: &str) -> &'static str {
    tr(match effect {
        "dither" => "Rebuilds the artwork with a dithered color palette.",
        "ascii" => "Recreates the artwork with colored characters on black.",
        "halftone" => "Recreates the artwork with colored print dots on black.",
        "scanlines" => "Adds a pronounced horizontal display-line texture.",
        "gradient-blur" => "Blurs and fades the artwork into the background below.",
        _ => "Shows the original artwork.",
    })
}

pub(crate) fn parse_hex(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#')?;
    (hex.len() == 6)
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

/// Preview the palette's neutral tones and accent at a menu icon's 16px.
pub(crate) fn swatch(surface: u32, panel: u32, solid: u32, accent: u32) -> AnyElement {
    div()
        .relative()
        .size_4()
        .overflow_hidden()
        .rounded(px(4.))
        .border_1()
        .border_color(content(0.15))
        .bg(rgb(surface))
        .child(
            div()
                .absolute()
                .top(px(2.))
                .bottom(px(2.))
                .left(px(4.))
                .right(px(-1.))
                .rounded_l(px(2.))
                .border_1()
                .border_color(rgb(solid))
                .bg(rgb(panel)),
        )
        .child(
            div()
                .absolute()
                .top(px(5.))
                .left(px(7.))
                .size(px(5.))
                .rounded_full()
                .bg(rgb(accent)),
        )
        .into_any_element()
}

/// A preset as a window in little: the rail, a page with text, and its accent.
fn palette_tile(palette: Palette, name: &'static str) -> AnyElement {
    let ink = |alpha| {
        let mut ink: gpui::Hsla = rgb(palette.content).into();
        ink.a = alpha;
        ink
    };
    let line = |width, alpha| div().h(px(4.)).w(px(width)).rounded_full().bg(ink(alpha));
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(5.))
        .child(
            div()
                .w_full()
                .h(px(50.))
                .flex()
                .rounded(px(6.))
                .border_1()
                .border_color(ink(0.14))
                .bg(rgb(palette.surface))
                .child(
                    div()
                        .w(px(34.))
                        .p(px(7.))
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(line(18., 0.5))
                        .child(line(13., 0.25))
                        .child(line(16., 0.25)),
                )
                .child(
                    div()
                        .flex_1()
                        .my(px(3.))
                        .mr(px(3.))
                        .p(px(6.))
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .rounded(px(4.))
                        .bg(rgb(palette.solid))
                        .child(line(42., 0.75))
                        .child(line(28., 0.35))
                        .child(
                            div()
                                .self_end()
                                .h(px(8.))
                                .w(px(20.))
                                .rounded_full()
                                .bg(rgb(palette.accent)),
                        ),
                ),
        )
        .child(div().text_size(natsu_ui::CAPTION).child(name))
        .into_any_element()
}

impl SettingsView {
    pub(super) fn appearance_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        // The Focused layout's rounded card. The other two have a flat body.
        let inset = !self.ctx.classic && !self.ctx.new_layout_boxy;
        let shown = vec![self.theme_group(cx), self.translucency_group(cx)];
        vec![
            self.language_group(cx),
            self.kit_pinned(preview::window_preview(&self.prefs, inset), shown),
            self.type_group(cx),
            self.chat_background_group(cx),
            self.layout_group(cx),
        ]
    }

    fn language_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let languages = self.kit_choice(
            "language",
            tr("Interface language"),
            &self.prefs.language,
            // Language names stay in their own language so they can always be found.
            [
                ("system", tr("System")),
                ("en", "English"),
                ("zh-CN", "简体中文"),
            ],
            cx,
            |this, v, cx| this.update(cx, |p| p.language = v.into()),
        );
        let row = self.kit_row(
            "language",
            tr("Interface language"),
            tr("Applies immediately. Screens that are not translated yet stay in English."),
            languages,
            cx,
        );
        self.kit_group(tr("Language"), None, vec![row], cx)
    }

    fn theme_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.prefs;
        let light = is_light();
        let mode = self.kit_choice(
            "theme",
            tr("Theme"),
            &p.theme,
            [
                ("system", tr("System")),
                ("dark", tr("Dark")),
                ("light", tr("Light")),
            ],
            cx,
            |this, v, cx| this.update(cx, |p| p.theme = v.into()),
        );
        let presets = crate::settings::PALETTES;
        let tiles = Tiles::new(
            "workspace-theme",
            tr("Workspace theme"),
            presets.iter().map(|&(_, label, dark, pale)| {
                let name = tr(label);
                (name, palette_tile(if light { pale } else { dark }, name))
            }),
            presets.iter().position(|row| row.0 == p.workspace_theme),
        )
        .width(px(132.))
        .on_change(cx.listener(|this, ix: &usize, _, cx| {
            this.update(cx, |p| {
                p.apply_workspace_theme(crate::settings::PALETTES[*ix].0.into())
            })
        }));
        let diff = self.kit_choice(
            "diff-colors",
            tr("Diff colors"),
            &p.diff_palette,
            [
                ("default", tr("Default")),
                ("colorblind", tr("Colorblind")),
                ("high-contrast", tr("High contrast")),
            ],
            cx,
            |this, v, cx| this.update(cx, |p| p.diff_palette = v.into()),
        );
        let dark_only =
            light.then(|| tr("This only affects dark mode. Your dark-mode value is preserved."));
        let rows = vec![
            self.kit_row(
                "theme",
                tr("Theme"),
                tr("System follows the OS appearance."),
                mode,
                cx,
            ),
            #[cfg(target_os = "linux")]
            self.wayland_row(cx),
            self.kit_target(
                "workspace-theme",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(tr("Workspace theme"))
                    .child(tiles),
                cx,
            ),
            self.kit_row(
                "accent-color",
                tr("Accent color"),
                tr("Used for the composer send button and your message bubbles."),
                self.accent_picker(cx),
                cx,
            ),
            self.kit_row(
                "diff-colors",
                tr("Diff colors"),
                tr("Colorblind and High contrast use blue and orange for changes."),
                diff,
                cx,
            ),
            self.kit_row(
                "hue",
                tr("Hue"),
                tr("Base hue for the window and main-pane surfaces."),
                self.kit_level(SliderKind::Hue, "°", None, cx),
                cx,
            ),
            self.kit_row(
                "saturation",
                tr("Saturation"),
                tr("How strongly the hue tints the interface. Zero keeps it neutral."),
                self.kit_level(SliderKind::Saturation, "%", None, cx),
                cx,
            ),
            self.kit_row(
                "dark-lightness",
                tr("Dark-mode lightness"),
                dark_only.unwrap_or_else(|| {
                    tr("Base brightness of the dark theme. Lower values are darker; zero is true black.")
                }),
                self.kit_level(SliderKind::DarkLightness, "%", dark_only, cx),
                cx,
            ),
        ];
        self.kit_group(tr("Theme"), Some(self.kit_slot()), rows, cx)
    }

    #[cfg(target_os = "linux")]
    fn wayland_row(&self, cx: &mut Context<Self>) -> AnyElement {
        if cx.compositor_name() != "Wayland" {
            return gpui::Empty.into_any_element();
        }
        let id = "wayland-window-decorations";
        let label = tr("Wayland window decorations");
        let on = self.prefs.wayland_window_decorations;
        let switch = self.kit_switch(id, label, on, cx, |p, on| p.wayland_window_decorations = on);
        let detail = tr("Show compositor decorations. Natsu's title bar stays visible.");
        self.kit_row(id, label, detail, switch, cx)
    }

    /// The theme's own ink, six presets, and any other color by its code.
    fn accent_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let saved = self.prefs.accent_color.as_deref().and_then(parse_hex);
        let own = Accent::Own(crate::ui::hex(content(1.)));
        let presets = ACCENTS.map(|(color, label)| (Accent::Own(color), tr(label)));
        let current = saved.map_or(own, Accent::Own);
        let dots = Swatches::new(
            "accent-color",
            std::iter::once((own, tr("Default"))).chain(presets),
            current,
        )
        .label(tr("Accent color"))
        .on_change(cx.listener(move |this, accent: &Accent, _, cx| {
            this.accent_draft = None;
            let hex = match accent {
                Accent::Own(color) if *accent != own => Some(format!("#{color:06x}")),
                _ => None,
            };
            this.update(cx, |p| p.accent_color = hex);
        }));
        let draft = self.accent_draft.clone();
        let wrong = draft.as_ref().is_some_and(|text| text.len() >= 7);
        let text =
            draft.unwrap_or_else(|| self.prefs.accent_color.clone().unwrap_or_default().into());
        let code = TextInput::new("accent-custom", tr("Custom accent color"), text)
            .placeholder("#4da3f5")
            .limit(7)
            .invalid(wrong)
            .on_change(
                cx.listener(|this, text: &SharedString, _, cx| match parse_hex(text) {
                    Some(color) => {
                        this.accent_draft = None;
                        this.update(cx, |p| p.accent_color = Some(format!("#{color:06x}")));
                    }
                    None => {
                        this.accent_draft = Some(text.clone());
                        cx.notify();
                    }
                }),
            );
        div()
            .flex()
            .items_center()
            .gap(px(14.))
            .child(dots)
            .child(div().w(px(92.)).child(code))
            .into_any_element()
    }

    fn translucency_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let blocked = if is_light() {
            Some(tr("Translucency is available in dark mode."))
        } else if !glass_available() {
            Some(tr("Transparency effects are off in the system settings."))
        } else {
            None
        };
        // Overlays are glass in light themes too.
        let opaque = (!glass_available())
            .then(|| tr("Transparency effects are off in the system settings."));
        // Cards are solid on a solid page.
        let solid = blocked.or_else(|| {
            (!self.prefs.body_glass).then(|| tr("Turn on Main pane glass to change this."))
        });
        let label = tr("Main pane glass");
        let glass = self
            .kit_switch(
                "main-pane-glass",
                label,
                self.prefs.body_glass,
                cx,
                |p, on| p.body_glass = on,
            )
            .when_some(blocked, |s, why| s.disabled(why));
        let rows = vec![
            self.kit_row(
                "sidebar-opacity",
                tr("Sidebar opacity"),
                blocked.unwrap_or_else(|| {
                    tr("Applies to the project rail and the other glass panes.")
                }),
                self.kit_level(SliderKind::SidebarOpacity, "%", blocked, cx),
                cx,
            ),
            self.kit_row(
                "main-pane-glass",
                label,
                blocked.unwrap_or_else(|| {
                    tr("Extend the translucent treatment to the main pane behind sessions and editors.")
                }),
                glass,
                cx,
            ),
            self.kit_row(
                "card-opacity",
                tr("Card opacity"),
                solid.unwrap_or_else(|| {
                    tr("Settings cards include the window's opacity. They can’t be more transparent than the window.")
                }),
                self.kit_level(SliderKind::CardOpacity, "%", solid, cx),
                cx,
            ),
            self.kit_row(
                "overlay-opacity",
                tr("Overlay opacity"),
                opaque.unwrap_or_else(|| {
                    tr("How much menus, pickers, dialogs and notifications hide what is behind them.")
                }),
                self.kit_level(SliderKind::OverlayOpacity, "%", opaque, cx),
                cx,
            ),
        ];
        self.kit_group(tr("Translucency"), None, rows, cx)
    }

    /// Every known face this computer has. An older choice of just "sans" or
    /// "serif" stays, shown as the face it stands for.
    fn type_group(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let current = crate::fonts::ui_face();
        let mut faces = self
            .faces
            .get_or_insert_with(|| {
                let known = Face::installed(cx).into_iter();
                // Natsu names one family. The system fills in what it lacks.
                let known = known.map(|f| Face::new(f.family()));
                std::iter::once(Face::SYSTEM)
                    .chain(known.filter(|f| *f != Face::SYSTEM))
                    .collect()
            })
            .clone();
        if !faces.contains(&current) {
            let at = faces.iter().position(|f| f.serif()).unwrap_or(faces.len());
            faces.insert(at, current);
        }
        let (serif, sans): (Vec<_>, Vec<_>) = faces.into_iter().partition(|f| f.serif());
        let pick = |id: &'static str,
                    label: &'static str,
                    faces: Vec<Face>,
                    cx: &mut Context<Self>| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(natsu_ui::SectionLabel::new(label))
                .child(
                    Faces::new(
                        id,
                        label,
                        faces.into_iter().map(|face| {
                            let system = face == Face::SYSTEM;
                            (face, tr(if system { "System" } else { face.family() }))
                        }),
                        tr("Natsu 123"),
                        current,
                    )
                    .on_change(cx.listener(|this, face: &Face, _, cx| {
                        let choice = match *face {
                            Face::SYSTEM => "system",
                            face => face.family(),
                        };
                        this.update(cx, |p| p.ui_font = choice.into())
                    })),
                )
        };
        let faces = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .text_size(natsu_ui::CAPTION)
                    .text_color(natsu_ui::ActiveTheme::theme(&**cx).secondary)
                    .child(tr("Fonts installed on this computer, for the interface and conversation text.")),
            )
            .child(pick("interface-font", tr("Sans serif"), sans, cx))
            .when(!serif.is_empty(), |d| {
                d.child(pick("interface-font-serif", tr("Serif"), serif, cx))
            });
        let at = UI_SCALE_PERCENTS
            .iter()
            .position(|percent| *percent == self.prefs.ui_scale);
        let scale = Select::new(
            "interface-scale",
            tr("Interface scale"),
            UI_SCALE_PERCENTS.map(|percent| format!("{percent}%")),
            at.unwrap_or(5),
        )
        .on_change(cx.listener(|this, ix: &usize, _, cx| {
            this.update(cx, |p| p.ui_scale = UI_SCALE_PERCENTS[*ix])
        }));
        let rows = vec![
            self.kit_target("interface-font", faces, cx),
            self.kit_row(
                "interface-scale",
                tr("Interface scale"),
                tr("Zoom the whole interface. You can also use Ctrl+=, Ctrl+-, and Ctrl+0 (Cmd on macOS)."),
                scale,
                cx,
            ),
        ];
        self.kit_group(tr("Interface font"), None, rows, cx)
    }

    /// The image behind every chat pane.
    fn chat_background_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.prefs;
        let image = p
            .chat_background
            .as_ref()
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_file());
        let choose = |id: &'static str, label: &'static str, cx: &mut Context<Self>| {
            Button::new(id, label)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::ChooseBackground)))
        };
        let Some(path) = image else {
            let choose = choose("choose-chat-background", tr("Choose an image"), cx);
            let none = self.kit_row(
                "chat-background",
                tr("No background image"),
                tr("An image behind your chat panes. It stays on this device."),
                choose,
                cx,
            );
            return self.kit_group(tr("Chat background"), None, vec![none], cx);
        };
        let empty = p.chat_background_empty;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let about = Row::new(name.into_owned())
            .detail(tr_fmt(
                "Empty chat preview at {empty}%",
                &[("empty", &empty)],
            ))
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(choose("change-chat-background", tr("Change"), cx))
                    .child(
                        Button::new("remove-chat-background", tr("Remove")).on_click(cx.listener(
                            |this, _, _, cx| this.update(cx, |p| p.chat_background = None),
                        )),
                    ),
            );
        // Whole and in its own shape: a cropped image cannot have round corners.
        let picture = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .child(
                crate::image_memory::preview(path)
                    .h(px(88.))
                    .max_w(px(220.))
                    .flex_none()
                    .object_fit(gpui::ObjectFit::Contain)
                    .rounded(natsu_ui::RADIUS)
                    .opacity(empty as f32 / 100.),
            )
            .child(div().flex_1().min_w_0().child(about));
        let effect = self.kit_choice(
            "background-effect",
            tr("Background effect"),
            &p.chat_background_effect,
            EFFECTS.map(|(value, label)| (value, tr(label))),
            cx,
            |this, v, cx| this.update(cx, |p| p.chat_background_effect = v.into()),
        );
        let scope = self.kit_choice(
            "background-scope",
            tr("Show background on"),
            &p.chat_background_scope,
            [("empty", tr("Empty only")), ("all", tr("All sessions"))],
            cx,
            |this, v, cx| this.update(cx, |p| p.chat_background_scope = v.into()),
        );
        let rows = vec![
            self.kit_target("chat-background", picture, cx),
            self.kit_row(
                "background-effect",
                tr("Background effect"),
                effect_description(&p.chat_background_effect),
                effect,
                cx,
            ),
            self.kit_row(
                "background-scope",
                tr("Show on"),
                tr("Empty sessions only, or every conversation."),
                scope,
                cx,
            ),
            self.kit_row(
                "background-empty",
                tr("Empty chat visibility"),
                tr("Background strength before a chat has messages."),
                self.kit_level(SliderKind::BackgroundEmpty, "%", None, cx),
                cx,
            ),
            self.kit_row(
                "background-session",
                tr("Session visibility"),
                tr("Background strength once the conversation has messages."),
                self.kit_level(SliderKind::BackgroundSession, "%", None, cx),
                cx,
            ),
        ];
        self.kit_group(tr("Chat background"), None, rows, cx)
    }

    fn layout_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let layout = self.kit_choice(
            "inset-layout",
            tr("Layout"),
            if self.ctx.classic {
                "classic"
            } else {
                "focused"
            },
            [("classic", tr("Classic")), ("focused", tr("Focused"))],
            cx,
            |_, value, cx| cx.emit(SettingsEvent::NewLayout(value == "focused")),
        );
        let label = tr("Show excluded files");
        let excluded = self.kit_switch(
            "show-excluded-files",
            label,
            self.prefs.show_excluded_files,
            cx,
            |p, on| p.show_excluded_files = on,
        );
        let mut rows = vec![
            self.kit_row(
                "inset-layout",
                tr("Layout"),
                tr("Classic keeps everything in one sidebar. Focused adds a project switcher, workspace tabs and a right panel."),
                layout,
                cx,
            ),
            self.kit_row(
                "show-excluded-files",
                label,
                tr("Show files and folders Git excludes, such as build output and dependencies, in the explorer."),
                excluded,
                cx,
            ),
        ];
        if !self.ctx.classic {
            let style = self.kit_choice(
                "new-layout-style",
                tr("Workspace style"),
                if self.ctx.new_layout_boxy {
                    "boxy"
                } else {
                    "rounded"
                },
                [("rounded", tr("Rounded")), ("boxy", tr("Boxy"))],
                cx,
                |_, value, cx| cx.emit(SettingsEvent::NewLayoutBoxy(value == "boxy")),
            );
            let detail = if cfg!(target_os = "macos") {
                tr(
                    "Choose a rounded card or a full-height boxy workspace. ⌘⌥L switches between them.",
                )
            } else {
                tr(
                    "Choose a rounded card or a full-height boxy workspace. Ctrl+Alt+L switches between them.",
                )
            };
            rows.insert(
                1,
                self.kit_row("new-layout-style", tr("Workspace style"), detail, style, cx),
            );
        }
        self.kit_group(tr("Layout"), None, rows, cx)
    }
}
