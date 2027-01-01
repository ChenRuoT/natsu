//! Native formula layout. Paths carry the embedded KaTeX glyphs, so rendering
//! does not depend on which math fonts the user's machine has installed.
use super::*;
use gpui::{ClipboardItem, IntoElement, RenderImage, RenderOnce};
use ratex_types::{color::Color, math_style::MathStyle};
use std::collections::{HashMap, HashSet};
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(IntoElement)]
pub(super) struct Formula {
    pub id: SharedString,
    pub source: SharedString,
    pub display: bool,
    pub font_size: f32,
    pub selection: Option<TextSelection>,
    pub search: Option<bool>,
}

const QUANTIZE_SCALE: f32 = 100.;

fn quantize(value: f32) -> u32 {
    if value.is_finite() {
        (value.max(0.) * QUANTIZE_SCALE).round() as u32
    } else {
        0
    }
}

fn pack_rgb(color: gpui::Rgba) -> [u8; 3] {
    let channel = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    [channel(color.r), channel(color.g), channel(color.b)]
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct FormulaKey {
    source: SharedString,
    display: bool,
    em_q: u32,
    scale_q: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    source: SharedString,
    display: bool,
    em_q: u32,
    scale_q: u32,
    color_rgb: [u8; 3],
}

impl Key {
    fn new(source: SharedString, display: bool, em: f32, scale: f32, color: gpui::Rgba) -> Self {
        Self {
            source,
            display,
            em_q: quantize(em),
            scale_q: quantize(scale),
            color_rgb: pack_rgb(color),
        }
    }

    fn em(&self) -> f32 {
        self.em_q as f32 / QUANTIZE_SCALE
    }

    fn scale(&self) -> f32 {
        self.scale_q as f32 / QUANTIZE_SCALE
    }

    fn color(&self) -> Color {
        let [r, g, b] = self.color_rgb;
        Color {
            r: f32::from(r) / 255.,
            g: f32::from(g) / 255.,
            b: f32::from(b) / 255.,
            a: 1.,
        }
    }

    fn formula_key(&self) -> FormulaKey {
        FormulaKey {
            source: self.source.clone(),
            display: self.display,
            em_q: self.em_q,
            scale_q: self.scale_q,
        }
    }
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

struct CacheEntry {
    key: Key,
    value: Option<Graphic>,
    bytes: usize,
    prev: Option<usize>,
    next: Option<usize>,
}

#[derive(Default)]
struct Cache {
    slots: Vec<Option<CacheEntry>>,
    free: Vec<usize>,
    index: HashMap<Key, usize>,
    by_formula: HashMap<FormulaKey, usize>,
    head: Option<usize>,
    tail: Option<usize>,
    total_bytes: usize,
    in_flight: HashSet<Key>,
    generation: u64,
    #[cfg(test)]
    typeset_calls: Arc<AtomicUsize>,
    #[cfg(test)]
    evicted_images: usize,
}
impl gpui::Global for Cache {}

impl Cache {
    fn unlink(&mut self, slot: usize) {
        let (prev, next) = {
            let entry = self.slots[slot].as_mut().unwrap();
            (entry.prev.take(), entry.next.take())
        };
        if let Some(prev) = prev {
            self.slots[prev].as_mut().unwrap().next = next;
        } else {
            self.head = next;
        }
        if let Some(next) = next {
            self.slots[next].as_mut().unwrap().prev = prev;
        } else {
            self.tail = prev;
        }
    }

    fn push_tail(&mut self, slot: usize) {
        let old_tail = self.tail;
        {
            let entry = self.slots[slot].as_mut().unwrap();
            entry.prev = old_tail;
            entry.next = None;
        }
        if let Some(old_tail) = old_tail {
            self.slots[old_tail].as_mut().unwrap().next = Some(slot);
        } else {
            self.head = Some(slot);
        }
        self.tail = Some(slot);
    }

    fn touch(&mut self, slot: usize) {
        if self.tail != Some(slot) {
            self.unlink(slot);
            self.push_tail(slot);
        }
    }

    fn pop_head(&mut self) -> Option<CacheEntry> {
        let slot = self.head?;
        self.unlink(slot);
        let entry = self.slots[slot].take().unwrap();
        self.free.push(slot);
        self.index.remove(&entry.key);
        self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
        let fk = entry.key.formula_key();
        if self.by_formula.get(&fk) == Some(&slot) {
            self.by_formula.remove(&fk);
        }
        Some(entry)
    }

    fn get(&mut self, key: &Key) -> Option<Option<Graphic>> {
        let &slot = self.index.get(key)?;
        self.touch(slot);
        Some(self.slots[slot].as_ref().unwrap().value.clone())
    }

    fn fallback(&mut self, key: &Key) -> Option<Graphic> {
        let fk = key.formula_key();
        let &slot = self.by_formula.get(&fk)?;
        let graphic = self.slots[slot].as_ref()?.value.clone()?;
        self.touch(slot);
        Some(graphic)
    }

    fn insert(&mut self, key: Key, value: Option<Graphic>, bytes: usize) -> Vec<Arc<RenderImage>> {
        let mut evicted = Vec::new();
        let fk = key.formula_key();
        if let Some(&slot) = self.index.get(&key) {
            self.touch(slot);
            let entry = self.slots[slot].as_mut().unwrap();
            self.total_bytes = self.total_bytes.saturating_sub(entry.bytes) + bytes;
            entry.bytes = bytes;
            let new_has_graphic = value.is_some();
            let old = std::mem::replace(&mut entry.value, value);
            if let Some(old_g) = old {
                let same_image = entry
                    .value
                    .as_ref()
                    .is_some_and(|new_g| Arc::ptr_eq(&old_g.image, &new_g.image));
                if !same_image {
                    evicted.push(old_g.image);
                }
            }
            if new_has_graphic {
                self.by_formula.insert(fk, slot);
            } else if self.by_formula.get(&fk) == Some(&slot) {
                self.by_formula.remove(&fk);
            }
        } else {
            let slot = self.free.pop().unwrap_or_else(|| {
                self.slots.push(None);
                self.slots.len() - 1
            });
            let has_graphic = value.is_some();
            self.slots[slot] = Some(CacheEntry {
                key: key.clone(),
                value,
                bytes,
                prev: None,
                next: None,
            });
            self.push_tail(slot);
            self.index.insert(key, slot);
            self.total_bytes += bytes;
            if has_graphic {
                self.by_formula.insert(fk, slot);
            }
        }
        while self.index.len() > MAX_ITEMS || self.total_bytes > MAX_BYTES {
            let Some(entry) = self.pop_head() else {
                break;
            };
            if let Some(g) = entry.value {
                evicted.push(g.image);
            }
        }
        #[cfg(test)]
        {
            self.evicted_images += evicted.len();
        }
        evicted
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.index.len()
    }
}

pub(crate) fn generation(cx: &App) -> u64 {
    cx.try_global::<Cache>().map_or(0, |cache| cache.generation)
}

fn typeset(key: &Key, renderer: &gpui::SvgRenderer) -> Option<Graphic> {
    use ratex_layout::{LayoutOptions, layout, to_display_list, validate_layout};
    use ratex_svg::{SvgColorSyntax, SvgOptions, render_to_svg_with_color_syntax};
    let source = key.source.trim();
    if source.is_empty() || source.matches('\\').count() > 128 || source.matches('{').count() > 128
    {
        return None;
    }
    let ast = ratex_parser::parser::parse(source).ok()?;
    let opts = LayoutOptions::default()
        .with_style(if key.display {
            MathStyle::Display
        } else {
            MathStyle::Text
        })
        .with_color(key.color());
    let result = layout(&ast, &opts);
    validate_layout(&result).ok()?;
    let list = to_display_list(&result);
    let em = key.em();
    let scale = key.scale();
    let width = list.width as f32 * em + 4.;
    let baseline = list.height as f32 * em + 2.;
    let height = baseline + list.depth as f32 * em + 2.;
    let w = (width * scale).ceil() as i32;
    let h = (height * scale).ceil() as i32;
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
            font_size: em.into(),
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

fn store_result(key: Key, graphic: Option<Graphic>, cx: &mut App) {
    let bytes = key.source.len()
        + graphic
            .as_ref()
            .and_then(|g| g.image.as_bytes(0))
            .map_or(0, |b| b.len());
    let evicted = {
        let cache = cx.default_global::<Cache>();
        cache.in_flight.remove(&key);
        cache.generation = cache.generation.wrapping_add(1);
        cache.insert(key, graphic, bytes)
    };
    for image in evicted {
        cx.drop_image(image, None);
    }
    cx.refresh_windows();
}

fn cached(key: Key, cx: &mut App) -> Option<Graphic> {
    if key.source.len() > 4096 {
        return None;
    }
    let (fallback, should_spawn) = {
        let cache = cx.default_global::<Cache>();
        if let Some(hit) = cache.get(&key) {
            return hit;
        }
        let fallback = cache.fallback(&key);
        let should_spawn = cache.in_flight.insert(key.clone());
        (fallback, should_spawn)
    };
    if should_spawn {
        let renderer = cx.svg_renderer();
        let executor = cx.background_executor().clone();
        #[cfg(test)]
        let typeset_calls = cx.default_global::<Cache>().typeset_calls.clone();
        cx.spawn(async move |cx| {
            let key_bg = key.clone();
            let graphic = executor
                .spawn(async move {
                    #[cfg(test)]
                    typeset_calls.fetch_add(1, Ordering::SeqCst);
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        typeset(&key_bg, &renderer)
                    }))
                    .ok()
                    .flatten()
                })
                .await;
            cx.update(|cx| {
                store_result(key, graphic, cx);
            });
        })
        .detach();
    }
    fallback
}

impl RenderOnce for Formula {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = Key::new(
            self.source.clone(),
            self.display,
            self.font_size,
            window.scale_factor().max(2.),
            target_content(1.).to_rgb(),
        );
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

    fn test_key(tex: impl Into<SharedString>) -> Key {
        Key::new(tex.into(), false, 14., 2., rgb(0xffffff))
    }

    fn resolve(key: Key, cx: &mut gpui::TestAppContext) -> Option<Graphic> {
        let initial = cx.update(|cx| cached(key.clone(), cx));
        if initial.is_some() {
            return initial;
        }
        cx.run_until_parked();
        cx.update(|cx| cached(key, cx))
    }

    #[test]
    fn glyphs_and_fallback() {
        let renderer = gpui::SvgRenderer::new(Arc::new(()));
        let key = |tex: &'static str| Key::new(tex.into(), true, 16., 2., rgb(0x112233));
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
        let base = || test_key("x^2");
        let first = resolve(base(), cx).unwrap();
        let hit = cx.update(|cx| cached(base(), cx).unwrap());
        assert!(Arc::ptr_eq(&first.image, &hit.image));
        for k in [
            Key::new("x^2".into(), false, 20., 2., rgb(0xffffff)),
            Key::new("x^2".into(), true, 14., 2., rgb(0xffffff)),
            Key::new("x^2".into(), false, 14., 2., rgb(0x111111)),
        ] {
            // Color-only miss returns previous-theme fallback while scheduling the new color.
            cx.update(|cx| {
                let _ = cached(k.clone(), cx);
            });
            cx.run_until_parked();
            let resolved = cx.update(|cx| cached(k, cx).unwrap());
            assert!(!Arc::ptr_eq(&first.image, &resolved.image));
        }
        for i in 0..MAX_ITEMS {
            let k = test_key(format!("\\unknownCommand{{{i}}}"));
            cx.update(|cx| {
                assert!(cached(k, cx).is_none());
            });
        }
        cx.run_until_parked();
        cx.update(|cx| {
            let cache = cx.global::<Cache>();
            assert_eq!(cache.len(), MAX_ITEMS);
            assert!(cache.total_bytes <= MAX_BYTES);
            assert!(cached(test_key("x".repeat(5000)), cx).is_none());
        });
    }

    #[gpui::test]
    fn cold_miss_is_non_blocking_and_deduplicates_in_flight(cx: &mut gpui::TestAppContext) {
        let key = test_key(r"\frac{a+b}{c+d}");
        cx.update(|cx| {
            assert_eq!(generation(cx), 0);
            // Repeated cold misses must return immediately without running typeset synchronously.
            for _ in 0..5 {
                assert!(cached(key.clone(), cx).is_none());
            }
            let cache = cx.global::<Cache>();
            assert_eq!(cache.len(), 0);
            assert!(cache.in_flight.contains(&key));
            assert_eq!(cache.typeset_calls.load(Ordering::SeqCst), 0);
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(generation(cx), 1);
            let cache = cx.global::<Cache>();
            assert_eq!(cache.typeset_calls.load(Ordering::SeqCst), 1);
            assert!(!cache.in_flight.contains(&key));
            let first = cached(key.clone(), cx).unwrap();
            let second = cached(key.clone(), cx).unwrap();
            assert!(Arc::ptr_eq(&first.image, &second.image));
            assert_eq!(cx.global::<Cache>().typeset_calls.load(Ordering::SeqCst), 1);
        });
    }

    #[gpui::test]
    fn theme_switch_keeps_constant_target_key_and_shows_previous_graphic(
        cx: &mut gpui::TestAppContext,
    ) {
        let default_prefs = crate::settings::Preferences {
            theme: "dark".into(),
            workspace_theme: "default".into(),
            ..Default::default()
        };
        let harbor_prefs = crate::settings::Preferences {
            theme: "dark".into(),
            workspace_theme: "harbor".into(),
            ..Default::default()
        };

        // Start in `default` theme and warm the cache.
        configure_project(&default_prefs, None, false, false);
        let default_key = Key::new(
            r"\sum_{i=1}^n x_i".into(),
            true,
            16.,
            2.,
            target_content(1.).to_rgb(),
        );
        let default_graphic = resolve(default_key.clone(), cx).unwrap();

        // Trigger a 360ms animated theme transition to `harbor`.
        configure_project(&harbor_prefs, None, false, true);
        assert!(tweening());
        let expected_harbor_key = Key::new(
            r"\sum_{i=1}^n x_i".into(),
            true,
            16.,
            2.,
            target_content(1.).to_rgb(),
        );
        assert_ne!(default_key, expected_harbor_key);

        // Simulate multiple mid-tween frames: `content(1.)` interpolates, but `target_content(1.)`
        // produces the exact same discrete cache key every frame, reusing the previous graphic
        // until the single background rasterization finishes.
        for _ in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            configure_project(&harbor_prefs, None, false, true);
            let frame_key = Key::new(
                r"\sum_{i=1}^n x_i".into(),
                true,
                16.,
                2.,
                target_content(1.).to_rgb(),
            );
            assert_eq!(frame_key, expected_harbor_key);
            cx.update(|cx| {
                let shown = cached(frame_key, cx).expect("previous theme graphic as fallback");
                assert!(Arc::ptr_eq(&shown.image, &default_graphic.image));
            });
        }

        cx.run_until_parked();
        cx.update(|cx| {
            let cache = cx.global::<Cache>();
            // 1 for `default`, 1 for `harbor` — never per-frame!
            assert_eq!(cache.typeset_calls.load(Ordering::SeqCst), 2);
            assert_eq!(cache.evicted_images, 0);
            let harbor_graphic = cached(expected_harbor_key, cx).unwrap();
            assert!(!Arc::ptr_eq(&harbor_graphic.image, &default_graphic.image));
        });

        // Restore default theme state.
        configure_project(&crate::settings::Preferences::default(), None, false, false);
    }

    #[gpui::test]
    fn lru_evicts_least_recently_used_and_respects_byte_budget(cx: &mut gpui::TestAppContext) {
        let renderer = gpui::SvgRenderer::new(Arc::new(()));
        let sample_key = test_key("x");
        let sample_graphic = typeset(&sample_key, &renderer).unwrap();
        let make_graphic = || Graphic {
            image: Arc::new(RenderImage::new(vec![image::Frame::new(
                image::RgbaImage::new(1, 1),
            )])),
            width: sample_graphic.width,
            height: sample_graphic.height,
            baseline: sample_graphic.baseline,
        };

        cx.update(|cx| {
            // Fill cache to MAX_ITEMS + 2, touching key 0 so key 1 is evicted first.
            let k0 = test_key("k0");
            let k1 = test_key("k1");
            {
                let cache = cx.default_global::<Cache>();
                let _ = cache.insert(k0.clone(), Some(make_graphic()), 1024);
                let _ = cache.insert(k1.clone(), Some(make_graphic()), 1024);
                // Touch k0 so k1 becomes least recently used.
                assert!(cache.get(&k0).is_some());
            }
            for i in 2..(MAX_ITEMS + 1) {
                let evicted = cx.default_global::<Cache>().insert(
                    test_key(format!("k{i}")),
                    Some(make_graphic()),
                    1024,
                );
                for img in evicted {
                    cx.drop_image(img, None);
                }
            }
            let cache = cx.global::<Cache>();
            assert_eq!(cache.len(), MAX_ITEMS);
            assert_eq!(cache.total_bytes, MAX_ITEMS * 1024);
            assert!(cache.index.contains_key(&k0));
            assert!(!cache.index.contains_key(&k1));
            assert_eq!(cache.evicted_images, 1);

            // Exceed MAX_BYTES with two large entries and verify total_bytes stays bounded.
            let evicted = cx.default_global::<Cache>().insert(
                test_key("big-1"),
                Some(make_graphic()),
                MAX_BYTES - 1024,
            );
            for img in evicted {
                cx.drop_image(img, None);
            }
            let cache = cx.global::<Cache>();
            assert!(cache.total_bytes <= MAX_BYTES);
            assert!(cache.len() <= 2);
            assert!(cache.evicted_images >= MAX_ITEMS);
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
                    for theme in ["dark", "light"] {
                        cx.update(|cx| {
                            configure(
                                &crate::settings::Preferences {
                                    theme: theme.into(),
                                    ..Default::default()
                                },
                                false,
                            );
                            cx.update_window(handle.into(), |_, window, cx| {
                                window.draw(cx).clear(cx);
                            })
                            .unwrap();
                        });
                        loop {
                            let pending = cx.update(|cx| {
                                cx.try_global::<Cache>()
                                    .is_some_and(|cache| !cache.in_flight.is_empty())
                            });
                            if !pending {
                                break;
                            }
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(20))
                                .await;
                        }
                        cx.update(|cx| {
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
                        });
                    }
                    cx.update(|cx| cx.quit());
                })
                .detach();
            });
    }
}
