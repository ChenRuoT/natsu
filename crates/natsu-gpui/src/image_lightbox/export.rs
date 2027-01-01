//! Draws the marks into a copy of the image and saves it for the composer.
use gpui::{DevicePixels, RenderImage, SvgRenderer, SvgSize, size};
use natsu_core::composer::{MAX_EMBED_BYTES, validate_attachments};
use natsu_core::i18n::tr;
use natsu_core::image_annotation::{
    AnnotationRegion, bgra_to_rgba_image, blend_tile, overlay_svg, save_annotated, tiles,
};
use std::{path::PathBuf, sync::Arc};

pub(super) struct Job {
    /// The image as the preview shows it: upright, whatever its EXIF says.
    pub image: Arc<RenderImage>,
    pub regions: Vec<AnnotationRegion>,
    pub first_number: usize,
    /// The original is a photo, which a PNG would make several times larger.
    pub photo: bool,
    pub pdf_page: Option<u32>,
    /// The attachments the result is sent with, and shares their limits.
    pub beside: Vec<PathBuf>,
    pub output_dir: PathBuf,
}

impl Job {
    /// Blocks; run it off the UI thread.
    pub(super) fn run(self, renderer: &SvgRenderer) -> Result<PathBuf, String> {
        // Refuse a full composer before drawing anything.
        validate_attachments(&self.beside)?;
        let failed = || tr("Couldn’t export annotated image").to_owned();
        let shown = self.image.size(0);
        let (width, height) = (shown.width.0 as u32, shown.height.0 as u32);
        let mut image = self
            .image
            .as_bytes(0)
            .and_then(|bytes| bgra_to_rgba_image(width, height, bytes))
            .ok_or_else(failed)?;
        for tile in tiles(width, height) {
            let Some(svg) = overlay_svg(&self.regions, self.first_number, (width, height), tile)
            else {
                continue;
            };
            let size = size(
                DevicePixels(tile.width as i32),
                DevicePixels(tile.height as i32),
            );
            let drawn = renderer
                .parse_svg_without_images(svg.as_bytes())
                .and_then(|svg| renderer.render_parsed(&svg, SvgSize::ExactSize(size)))
                .map_err(|_| failed())?;
            blend_tile(&mut image, tile, drawn.as_bytes(0).ok_or_else(failed)?);
        }
        let used: u64 = self
            .beside
            .iter()
            .filter_map(|path| path.metadata().ok())
            .map(|meta| meta.len())
            .sum();
        let path = save_annotated(
            image,
            self.first_number + self.regions.len() - 1,
            self.photo,
            self.pdf_page,
            MAX_EMBED_BYTES.saturating_sub(used),
            &self.output_dir,
        )?;
        let mut all = self.beside;
        all.push(path.clone());
        if let Err(error) = validate_attachments(&all) {
            let _ = std::fs::remove_file(&path);
            return Err(error);
        }
        Ok(path)
    }
}
