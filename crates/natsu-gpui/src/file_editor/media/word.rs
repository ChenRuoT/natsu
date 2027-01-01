//! Reflow the main story only. No HTML, fields, linked objects or macros.
use super::*;
use gpui::{FontStyle, FontWeight, HighlightStyle, StyledText};
use roxmltree::Node;
use std::{
    collections::HashMap,
    io::{Cursor, Read},
    ops::Range,
};
use zip::ZipArchive;

mod legacy;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, &'static str>;
type Package<'a> = ZipArchive<Cursor<&'a [u8]>>;
const MIB: usize = 1024 * 1024;

fn invalid() -> &'static str {
    tr("Couldn’t read this Word document. It may be damaged or unsupported.")
}
fn limit() -> &'static str {
    tr("This Word document is too complex to preview.")
}
fn encrypted() -> &'static str {
    tr("Password-protected documents can’t be previewed.")
}

#[derive(Default)]
pub(super) struct Content {
    pub(super) rows: Vec<Row>,
    pub(super) images: Vec<Arc<RenderImage>>,
}

pub(super) enum Row {
    Paragraph(Paragraph),
    Table(Vec<Vec<Paragraph>>),
}

#[derive(Default)]
pub(super) struct Paragraph {
    text: String,
    spans: Vec<(Range<usize>, HighlightStyle)>,
    pictures: Vec<Option<usize>>,
    size: f32,
    heading: bool,
    center: bool,
    right: bool,
}

impl Content {
    pub(super) fn row(&self, ix: usize) -> AnyElement {
        let frame = div().px_4().w_full().min_w_0().when(ix == 0, |d| d.pt_4());
        match &self.rows[ix] {
            Row::Paragraph(p) => frame.child(self.paragraph(p)).into_any_element(),
            Row::Table(cells) => frame
                .child(div().flex().w_full().children(cells.iter().map(|cell| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .p_2()
                        .border_1()
                        .border_color(stroke())
                        .children(cell.iter().map(|p| self.paragraph(p)))
                })))
                .into_any_element(),
        }
    }

    fn paragraph(&self, p: &Paragraph) -> AnyElement {
        let size = if p.size > 0. { p.size } else { 15. };
        div()
            .w_full()
            .min_w_0()
            .py_1()
            .text_size(px(size))
            .line_height(px(size * 1.5))
            .text_color(content(0.92))
            .when(p.heading, |d| d.pt_3().font_weight(FontWeight::BOLD))
            .when(p.center, |d| d.text_center())
            .when(p.right, |d| d.text_right())
            .when(!p.text.is_empty(), |d| {
                d.child(StyledText::new(p.text.clone()).with_highlights(p.spans.clone()))
            })
            .children(p.pictures.iter().map(|pic| {
                match pic {
                    Some(i) => {
                        let image = self.images[*i].clone();
                        let size = image.size(0);
                        let w = size.width.0 as f32;
                        let h = size.height.0 as f32;
                        let factor = (600. / w).min(420. / h).min(1.);
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .py_2()
                            .child(
                                img(image)
                                    .w(px(w * factor))
                                    .max_w_full()
                                    .h(px(h * factor))
                                    .object_fit(ObjectFit::Contain),
                            )
                            .into_any_element()
                    }
                    None => div()
                        .text_color(content(0.55))
                        .child(tr("Image unavailable"))
                        .into_any_element(),
                }
            }))
            .into_any_element()
    }
}

fn part(archive: &mut Package<'_>, name: &str, max: usize) -> Result<Vec<u8>> {
    let file = archive.by_name(name).map_err(|_| invalid())?;
    if file.size() > max as u64 {
        return Err(limit());
    }
    let mut bytes = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() > max {
        return Err(limit());
    }
    Ok(bytes)
}

fn xml(bytes: &[u8]) -> Result<roxmltree::Document<'_>> {
    let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            nodes_limit: 200_000,
            ..Default::default()
        },
    )
    .map_err(|_| invalid())
}

fn attr<'a>(node: Node<'a, '_>, key: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name() == key)
        .map(|a| a.value())
}
fn child<'a, 'b>(node: Node<'a, 'b>, key: &str) -> Option<Node<'a, 'b>> {
    node.children().find(|n| n.has_tag_name(key))
}

#[derive(Default)]
struct Pictures {
    targets: HashMap<String, String>,
    decoded: HashMap<String, Option<usize>>,
    attempts: usize,
    pixels: u64,
}

impl Pictures {
    fn relationships(&mut self, archive: &mut Package<'_>) -> Result<()> {
        let name = "word/_rels/document.xml.rels";
        if archive.index_for_name(name).is_none() {
            return Ok(());
        }
        let data = part(archive, name, MIB)?;
        for rel in xml(&data)?
            .root_element()
            .children()
            .filter(|n| n.has_tag_name("Relationship"))
        {
            let (Some(id), Some(target)) = (rel.attribute("Id"), rel.attribute("Target")) else {
                continue;
            };
            let target = target.strip_prefix("/word/").unwrap_or(target);
            if rel.attribute("TargetMode").is_none_or(|m| m == "Internal")
                && rel.attribute("Type").is_some_and(|t| t.ends_with("/image"))
                && target.starts_with("media/")
                && !target.contains("..")
                && !target.contains([':', '\\'])
            {
                self.targets.insert(id.into(), format!("word/{target}"));
            }
        }
        Ok(())
    }

    fn picture(
        &mut self,
        id: &str,
        archive: &mut Package<'_>,
        content: &mut Content,
    ) -> Option<usize> {
        let target = self.targets.get(id)?;
        if let Some(hit) = self.decoded.get(target) {
            return *hit;
        }
        if self.attempts >= 32 {
            return None;
        }
        self.attempts += 1;
        self.decoded.insert(target.clone(), None);
        let bytes = part(archive, target, 8 * MIB).ok()?;
        let mut reader = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        if !matches!(
            reader.format()?,
            image::ImageFormat::Png
                | image::ImageFormat::Jpeg
                | image::ImageFormat::Gif
                | image::ImageFormat::WebP
                | image::ImageFormat::Bmp
        ) {
            return None;
        }
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(6000);
        limits.max_image_height = Some(6000);
        limits.max_alloc = Some(64 * MIB as u64);
        reader.limits(limits);
        let decoder = reader.into_decoder().ok()?;
        let (w, h) = image::ImageDecoder::dimensions(&decoder);
        self.pixels += u64::from(w) * u64::from(h);
        if self.pixels > 16_000_000 {
            return None;
        }
        let image = image::DynamicImage::from_decoder(decoder).ok()?;
        let image = if w.max(h) > 1600 {
            image.thumbnail(1600, 1600)
        } else {
            image
        };
        let index = content.images.len();
        content.images.push(preview::sprite(image.into_rgba8()));
        self.decoded.insert(target.clone(), Some(index));
        Some(index)
    }
}

fn paragraph(
    node: Node<'_, '_>,
    pictures: &mut Pictures,
    archive: &mut Package<'_>,
    content: &mut Content,
) -> Result<Paragraph> {
    let mut p = Paragraph::default();
    if let Some(props) = child(node, "pPr") {
        let style = child(props, "pStyle")
            .and_then(|n| attr(n, "val"))
            .unwrap_or("")
            .to_ascii_lowercase();
        p.heading = style.starts_with("heading") || style == "title";
        if p.heading {
            p.size = match style.as_str() {
                "title" => 26.,
                "heading1" => 22.,
                _ => 18.,
            };
        }
        let align = child(props, "jc").and_then(|n| attr(n, "val"));
        p.center = align == Some("center");
        p.right = align == Some("right");
        if child(props, "numPr").is_some() || style.starts_with("list") {
            p.text.push_str("•  ");
        }
    }
    // Only direct runs and hyperlink labels. A link's target is never used.
    for run in node
        .children()
        .flat_map(|n| {
            std::iter::once(n).chain(n.children().filter(move |_| n.has_tag_name("hyperlink")))
        })
        .filter(|n| n.has_tag_name("r"))
    {
        let start = p.text.len();
        for item in run.children().filter(Node::is_element) {
            match item.tag_name().name() {
                "t" => p.text.push_str(item.text().unwrap_or_default()),
                "br" | "cr" => p.text.push('\n'),
                "tab" => p.text.push_str("    "),
                "drawing" | "pict" => {
                    let pic = item
                        .descendants()
                        .find_map(|n| match n.tag_name().name() {
                            "blip" => attr(n, "embed"),
                            "imagedata" => attr(n, "id"),
                            _ => None,
                        })
                        .and_then(|id| pictures.picture(id, archive, content));
                    p.pictures.push(pic);
                }
                _ => (),
            }
        }
        if p.text.len() > 64 * 1024 || p.pictures.len() > 64 {
            return Err(limit());
        }
        if start < p.text.len()
            && let Some(props) = child(run, "rPr")
        {
            let enabled = |key| {
                child(props, key).is_some_and(|n| {
                    !matches!(attr(n, "val"), Some("false" | "0" | "off" | "none"))
                })
            };
            if start == 0
                && let Some(sz) =
                    child(props, "sz").and_then(|n| attr(n, "val")?.parse::<u16>().ok())
            {
                p.size = (sz as f32 * 2. / 3.).clamp(11., 36.);
            }
            p.spans.push((
                start..p.text.len(),
                HighlightStyle {
                    font_weight: enabled("b").then_some(FontWeight::BOLD),
                    font_style: enabled("i").then_some(FontStyle::Italic),
                    underline: enabled("u").then(|| gpui::UnderlineStyle {
                        thickness: px(1.),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ));
        }
    }
    Ok(p)
}

pub(super) fn read(bytes: &[u8], legacy: bool) -> Result<Content> {
    if legacy {
        return legacy::read(bytes);
    }
    if bytes.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
        return Err(encrypted());
    }
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| invalid())?;
    if archive.len() > 8192 {
        return Err(limit());
    }
    let data = part(&mut archive, "word/document.xml", 8 * MIB)?;
    let doc = xml(&data)?;
    let body = child(doc.root_element(), "body").ok_or_else(invalid)?;
    let mut pictures = Pictures::default();
    pictures.relationships(&mut archive)?;
    let mut content = Content::default();
    for block in body.children().filter(Node::is_element) {
        match block.tag_name().name() {
            "p" => {
                let p = paragraph(block, &mut pictures, &mut archive, &mut content)?;
                content.rows.push(Row::Paragraph(p));
            }
            "tbl" => {
                for row in block.children().filter(|n| n.has_tag_name("tr")) {
                    let mut cells = Vec::new();
                    for cell in row.children().filter(|n| n.has_tag_name("tc")) {
                        let mut paragraphs = Vec::new();
                        for node in cell.children().filter(|n| n.has_tag_name("p")) {
                            paragraphs.push(paragraph(
                                node,
                                &mut pictures,
                                &mut archive,
                                &mut content,
                            )?);
                            if paragraphs.len() > 128 {
                                return Err(limit());
                            }
                        }
                        cells.push(paragraphs);
                        if cells.len() > 64 {
                            return Err(limit());
                        }
                    }
                    content.rows.push(Row::Table(cells));
                }
            }
            _ => (),
        }
    }
    if content.rows.is_empty() {
        return Err(invalid());
    }
    Ok(content)
}
