//! Native formula layout. Paths carry the embedded KaTeX glyphs, so rendering
//! does not depend on which math fonts the user's machine has installed.
use super::*;
use gpui::{ClipboardItem, IntoElement, RenderImage, RenderOnce};
use ratex_types::{color::Color, math_style::MathStyle};
use std::collections::VecDeque;

#[derive(IntoElement)]
pub(super) struct Formula {
    pub id: SharedString,
    pub source: SharedString,
    pub display: bool,
    pub font_size: f32,
    pub selection: Option<TextSelection>,
    pub search: Option<bool>,
}

#[derive(PartialEq)]
struct Key {
    source: SharedString,
    display: bool,
    em: f32,
    scale: f32,
    color: gpui::Rgba,
}
#[derive(Clone)]
struct Graphic {
    image: Arc<RenderImage>,
    width: f32,
    height: f32,
    baseline: f32,
}
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_ITEMS: usize = 256;
#[derive(Default)]
struct Cache(VecDeque<(Key, Option<Graphic>, usize)>);
impl gpui::Global for Cache {}

fn typeset(key: &Key, renderer: &gpui::SvgRenderer) -> Option<Graphic> {
    use ratex_layout::{LayoutOptions, layout, to_display_list, validate_layout};
    use ratex_svg::{SvgColorSyntax, SvgOptions, render_to_svg_with_color_syntax};
    let source = key.source.trim();
    if source.is_empty() || source.matches('\\').count() > 128 || source.matches('{').count() > 128
    {
        return None;
    }
    let ast = ratex_parser::parser::parse(source).ok()?;
    let c = key.color;
    let opts = LayoutOptions::default()
        .with_style(if key.display {
            MathStyle::Display
        } else {
            MathStyle::Text
        })
        .with_color(Color {
            r: c.r,
            g: c.g,
            b: c.b,
            a: c.a,
        });
    let result = layout(&ast, &opts);
    validate_layout(&result).ok()?;
    let list = to_display_list(&result);
    let width = list.width as f32 * key.em + 4.;
    let baseline = list.height as f32 * key.em + 2.;
    let height = baseline + list.depth as f32 * key.em + 2.;
    let w = (width * key.scale).ceil() as i32;
    let h = (height * key.scale).ceil() as i32;
    if !(1..=8192).contains(&w)
        || !(1..=2048).contains(&h)
        || w * h > 2_000_000
        || list.items.len() > 4096
    {
        return None;
    }
    let svg = render_to_svg_with_color_syntax(
        &list,
        &SvgOptions {
            font_size: key.em.into(),
            padding: 2.,
            stroke_width: 0.7,
            embed_glyphs: true,
            ..Default::default()
        },
        SvgColorSyntax::Rgb,
    );
    if svg.contains("<text") || svg.contains("<image") {
        return None;
    }
    let tree = renderer.parse_svg_without_images(svg.as_bytes()).ok()?;
    let image = renderer
        .render_parsed(
            &tree,
            gpui::SvgSize::ExactSize(gpui::size(gpui::DevicePixels(w), gpui::DevicePixels(h))),
        )
        .ok()?;
    if !image
        .as_bytes(0)?
        .as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| pixel[3] != 0)
    {
        return None;
    }
    Some(Graphic {
        image,
        width,
        height,
        baseline,
    })
}

fn cached(key: Key, cx: &mut App) -> Option<Graphic> {
    if key.source.len() > 4096 {
        return None;
    }
    let cache = &mut cx.default_global::<Cache>().0;
    if let Some(ix) = cache.iter().position(|entry| entry.0 == key) {
        let entry = cache.remove(ix)?;
        let value = entry.1.clone();
        cache.push_back(entry);
        return value;
    }
    let renderer = cx.svg_renderer();
    let graphic =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| typeset(&key, &renderer)))
            .ok()
            .flatten();
    let bytes = key.source.len()
        + graphic
            .as_ref()
            .and_then(|g| g.image.as_bytes(0))
            .map_or(0, |b| b.len());
    let cache = &mut cx.default_global::<Cache>().0;
    cache.push_back((key, graphic.clone(), bytes));
    let mut evicted = Vec::new();
    while cache.len() > MAX_ITEMS || cache.iter().map(|x| x.2).sum::<usize>() > MAX_BYTES {
        if let Some((_, Some(g), _)) = cache.pop_front() {
            evicted.push(g.image);
        }
    }
    for image in evicted {
        cx.drop_image(image, None);
    }
    graphic
}

impl RenderOnce for Formula {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = Key {
            source: self.source.clone(),
            display: self.display,
            em: self.font_size,
            scale: window.scale_factor().max(2.),
            color: content(1.).to_rgb(),
        };
        let child = if let Some(g) = cached(key, cx) {
            // The surrounding flex line centres its children. Pad asymmetrically
            // to keep the TeX baseline at the prose baseline, even for fractions.
            let shift = if self.display {
                0.
            } else {
                self.font_size * 0.34
            };
            let half = (g.baseline - shift)
                .max(g.height - g.baseline + shift)
                .max(12.);
            let top = if self.display {
                2.
            } else {
                half + shift - g.baseline
            };
            let height = if self.display {
                g.height + 4.
            } else {
                2. * half
            };
            let image = div()
                .w(px(g.width))
                .h(px(height))
                .pt(px(top))
                .flex_none()
                .child(gpui::img(g.image).w(px(g.width)).h(px(g.height)))
                .into_any_element();
            if let Some(s) = self.selection {
                s.wrap_formula(self.source.clone(), image)
            } else {
                image
            }
        } else {
            let text = StyledText::new(self.source.clone());
            let layout = text.layout().clone();
            let child = text.into_any_element();
            if let Some(s) = self.selection {
                s.wrap(self.source.clone(), layout, child)
            } else {
                child
            }
        };
        let source = self.source;
        div()
            .id(self.id)
            .role(Role::Label)
            .aria_label(source.clone())
            .max_w_full()
            .min_w_0()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .when(self.display, |d| d.w_full())
            .when_some(self.search, |d, current| {
                d.bg(search::search_background(current))
            })
            .font_family(crate::fonts::mono())
            .text_color(content(0.85))
            .text_size(px(self.font_size))
            .tooltip(|_, cx| {
                cx.new(|_| LinkTip(tr("Right-click to copy TeX source").to_string()))
                    .into()
            })
            .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(source.to_string()));
                cx.stop_propagation();
            })
            .child(child)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn glyphs_and_fallback() {
        let renderer = gpui::SvgRenderer::new(Arc::new(()));
        let key = |tex: &'static str| Key {
            source: tex.into(),
            display: true,
            em: 16.,
            scale: 2.,
            color: rgb(0x112233),
        };
        for tex in [
            r"\mathcal{L}\vdash \forall x",
            r"\frac{a_1}{\sqrt{x^2+1}}",
            r"\sum_{i=1}^n \alpha_i",
            r"\begin{pmatrix}1&2\\3&4\end{pmatrix}",
        ] {
            let g = typeset(&key(tex), &renderer).unwrap_or_else(|| panic!("{tex}"));
            assert!(g.width > 10. && g.baseline > 0. && g.height >= g.baseline);
        }
        for tex in [r"\unknownCommand{x}", r"\frac{", r" "] {
            assert!(typeset(&key(tex), &renderer).is_none(), "{tex}");
        }
    }

    #[gpui::test]
    fn cache_separates_theme_size_and_style(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let key = || Key {
                source: "x^2".into(),
                display: false,
                em: 14.,
                scale: 2.,
                color: rgb(0xffffff),
            };
            let first = cached(key(), cx).unwrap();
            assert!(Arc::ptr_eq(&first.image, &cached(key(), cx).unwrap().image));
            for k in [
                Key { em: 20., ..key() },
                Key {
                    display: true,
                    ..key()
                },
                Key {
                    color: rgb(0x111111),
                    ..key()
                },
            ] {
                assert!(!Arc::ptr_eq(&first.image, &cached(k, cx).unwrap().image));
            }
            for i in 0..MAX_ITEMS {
                assert!(
                    cached(
                        Key {
                            source: format!("\\unknownCommand{{{i}}}").into(),
                            ..key()
                        },
                        cx
                    )
                    .is_none()
                );
            }
            assert_eq!(cx.global::<Cache>().0.len(), MAX_ITEMS);
            assert!(
                cached(
                    Key {
                        source: "x".repeat(5000).into(),
                        ..key()
                    },
                    cx
                )
                .is_none()
            );
        });
    }
    #[cfg(windows)]
    #[test]
    #[ignore = "requires --features gpui_platform/test-support and NATSU_MATH_CAPTURE output directory"]
    fn capture_math() {
        struct Sample;
        impl gpui::Render for Sample {
            fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
                let tree = crate::markdown_model::parse_full(
                    r"Logic $\mathcal{L}\vdash\forall x\,P(x)$ and \(\frac{x_i^2}{\sqrt{1+x}}\) in the same sentence.

$$\sum_{i=1}^n \frac{\alpha_i}{i^2} = \int_0^1 x^2\,dx$$

\[A=\begin{pmatrix}1&2\\3&4\end{pmatrix}\]

$20 and $30, raw \mathcal L, code `$x$`, fallback $\unknownCommand{x}$.

A longer line of prose that wraps before the following formula $\sqrt{x^2+y^2}+\sqrt{z^2+t^2}+\alpha+\beta+\gamma$ then continues.

$$a+b+c+d+e+f+g+h+i+j+k+l+m+n+o+p+q+r+s+t+u+v+w+x+y+z$$",
                );
                div()
                    .size_full()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .bg(rgb(if is_light() { 0xffffff } else { 0x161922 }))
                    .children(
                        tree.blocks
                            .iter()
                            .flat_map(|b| rows(&b.block))
                            .enumerate()
                            .map(|(i, r)| {
                                body(
                                    &r,
                                    format!("row-{i}").into(),
                                    Tone::Normal,
                                    None,
                                    Instant::now(),
                                )
                            }),
                    )
            }
        }
        let out = std::path::PathBuf::from(std::env::var_os("NATSU_MATH_CAPTURE").unwrap());
        gpui::Application::with_platform(gpui_platform::current_platform(false))
            .with_assets(crate::assets::Assets)
            .run(move |cx| {
                crate::fonts::init(cx);
                let handle = cx
                    .open_window(
                        gpui::WindowOptions {
                            show: false,
                            focus: false,
                            window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::new(
                                gpui::point(px(10.), px(10.)),
                                gpui::size(px(520.), px(430.)),
                            ))),
                            ..Default::default()
                        },
                        |_, cx| cx.new(|_| Sample),
                    )
                    .unwrap();
                // A hidden Windows window starts with a 1x1 DirectX target.
                // Resize and let WM_SIZE run before reading back the scene.
                cx.update_window(handle.into(), |_, window, _| {
                    window.resize(gpui::size(px(520.), px(430.)))
                })
                .unwrap();
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(300))
                        .await;
                    cx.update(|cx| {
                        for theme in ["dark", "light"] {
                            configure(
                                &crate::settings::Preferences {
                                    theme: theme.into(),
                                    ..Default::default()
                                },
                                false,
                            );
                            cx.update_window(handle.into(), |_, window, cx| {
                                window.draw(cx).clear(cx);
                                let frame = window.render_to_image().unwrap();
                                assert!(frame.width() >= 480 && frame.height() >= 360);
                                assert!(frame.pixels().any(|p| p != frame.get_pixel(0, 0)));
                                frame.save(out.join(format!("{theme}.png"))).unwrap();
                                if theme == "light" {
                                    // Aim at the last line of ink, independent of Windows DPI.
                                    let bottom = frame
                                        .enumerate_pixels()
                                        .filter(|(_, _, p)| *p != frame.get_pixel(0, 0))
                                        .map(|(_, y, _)| y)
                                        .last()
                                        .unwrap();
                                    let position = gpui::point(
                                        px(80.),
                                        px(bottom as f32 / window.scale_factor() - 4.),
                                    );
                                    window.dispatch_event(
                                        gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                                            position,
                                            delta: gpui::ScrollDelta::Pixels(gpui::point(
                                                px(-2000.),
                                                px(0.),
                                            )),
                                            modifiers: Default::default(),
                                            touch_phase: gpui::TouchPhase::Moved,
                                        }),
                                        cx,
                                    );
                                    window.draw(cx).clear(cx);
                                    let scrolled = window.render_to_image().unwrap();
                                    scrolled.save(out.join("scrolled.png")).unwrap();
                                    assert!(frame != scrolled, "wide formula did not scroll");
                                }
                            })
                            .unwrap();
                        }
                        cx.quit();
                    });
                })
                .detach();
            });
    }
}
