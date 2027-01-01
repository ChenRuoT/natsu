//! Rasterize one page in a short-lived copy of this executable. Only
//! bounded stdin/stdout cross the boundary. No document path or app state.
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use std::io::{Read, Write};

const EDGE: u32 = 2400;
const MAX_INPUT: u64 = 32 * 1024 * 1024;

pub(crate) struct Page {
    pub count: u32,
    pub pixels: image::RgbaImage,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Error {
    Invalid,
    Encrypted,
    Timeout,
}

// The built-in Base 14 substitutes have no Chinese glyphs. Resolve only
// predefined character collections, never a path supplied by the PDF.
fn interpreter() -> hayro::hayro_interpret::InterpreterSettings {
    use hayro::hayro_interpret::{
        InterpreterSettings,
        font::{FontData, FontQuery},
        hayro_cmap::CidFamily,
    };
    use std::sync::{Arc, OnceLock};
    let mut settings = InterpreterSettings::default();
    let default = settings.font_resolver.clone();
    let chinese = OnceLock::<Option<FontData>>::new();
    settings.font_resolver = Arc::new(move |query| {
        if let FontQuery::Fallback(f) = query
            && f.character_collection
                .as_ref()
                .is_some_and(|cc| matches!(cc.family, CidFamily::AdobeGB1 | CidFamily::AdobeCNS1))
            && let Some(data) = chinese.get_or_init(|| {
                #[cfg(windows)]
                let paths = ["C:/Windows/Fonts/msyh.ttc", "C:/Windows/Fonts/simsun.ttc"];
                #[cfg(target_os = "macos")]
                let paths = [
                    "/System/Library/Fonts/PingFang.ttc",
                    "/System/Library/Fonts/STHeiti Light.ttc",
                ];
                #[cfg(not(any(windows, target_os = "macos")))]
                let paths = [
                    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
                ];
                paths.iter().find_map(|path| {
                    std::fs::read(path)
                        .ok()
                        .map(|data| Arc::new(data) as FontData)
                })
            })
        {
            return Some((data.clone(), 0));
        }
        default(query)
    });
    settings
}

fn raster(bytes: Vec<u8>, index: u32) -> Result<Page, Error> {
    let pdf = Pdf::new(bytes).map_err(|e| match e {
        LoadPdfError::Decryption(_) => Error::Encrypted,
        _ => Error::Invalid,
    })?;
    let pages = pdf.pages();
    let page = pages.get(index as usize).ok_or(Error::Invalid)?;
    let (w, h) = page.render_dimensions();
    if ![w, h].into_iter().all(|v| v.is_finite() && v > 0.) {
        return Err(Error::Invalid);
    }
    let scale = (EDGE as f32 / w.max(h)).min(3.);
    if w.min(h) * scale < 1. {
        return Err(Error::Invalid);
    }
    let pixmap = hayro::render(
        page,
        &hayro::RenderCache::new(),
        &interpreter(),
        &Default::default(),
        &hayro::PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: hayro::vello_cpu::color::palette::css::WHITE,
        },
    );
    let pixels = image::RgbaImage::from_raw(
        pixmap.width().into(),
        pixmap.height().into(),
        pixmap.data_as_u8_slice().to_vec(),
    )
    .ok_or(Error::Invalid)?;
    Ok(Page {
        count: pages.len() as u32,
        pixels,
    })
}

pub(crate) fn worker(index: u32) -> std::io::Result<()> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(MAX_INPUT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_INPUT {
        return Ok(());
    }
    let mut out = std::io::stdout().lock();
    match raster(bytes, index) {
        Ok(Page { count, pixels }) => {
            for n in [count, pixels.width(), pixels.height()] {
                out.write_all(&n.to_le_bytes())?;
            }
            out.write_all(&pixels)
        }
        Err(Error::Encrypted) => out.write_all(&[0; 4]),
        Err(_) => Ok(()),
    }
}

fn receive(mut input: impl Read, index: u32) -> Result<Page, Error> {
    let mut number = || {
        let mut n = [0; 4];
        input.read_exact(&mut n).map_err(|_| Error::Invalid)?;
        Ok(u32::from_le_bytes(n))
    };
    let count = number()?;
    if count == 0 {
        return Err(Error::Encrypted);
    }
    let (w, h) = (number()?, number()?);
    if index >= count || !(1..=EDGE).contains(&w) || !(1..=EDGE).contains(&h) {
        return Err(Error::Invalid);
    }
    let mut pixels = image::RgbaImage::new(w, h);
    input.read_exact(&mut pixels).map_err(|_| Error::Invalid)?;
    Ok(Page { count, pixels })
}

pub(crate) fn load(bytes: std::sync::Arc<Vec<u8>>, index: u32) -> Result<Page, Error> {
    use std::{
        process::{Command, Stdio},
        sync::mpsc,
        time::{Duration, Instant},
    };
    // A test executable has libtest's entry point instead of main.
    if cfg!(test) {
        return raster((*bytes).clone(), index);
    }
    let mut cmd = Command::new(std::env::current_exe().map_err(|_| Error::Invalid)?);
    cmd.arg("--render-pdf-page")
        .arg(index.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    natsu_core::process::configure_child(&mut cmd);
    let mut child =
        natsu_core::process::spawn_outside_worktrees(&mut cmd).map_err(|_| Error::Invalid)?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let alive = std::sync::Arc::downgrade(&bytes);
    let io = std::thread::Builder::new().spawn(move || {
        let written = stdin.write_all(&bytes);
        drop(stdin);
        drop(bytes);
        let _ = tx.send(
            written
                .map_err(|_| Error::Invalid)
                .and_then(|_| receive(stdout, index)),
        );
    });
    let start = Instant::now();
    let result = loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(result) => break result,
            Err(mpsc::RecvTimeoutError::Disconnected) => break Err(Error::Invalid),
            _ if start.elapsed() >= Duration::from_secs(20) || alive.strong_count() == 0 => {
                break Err(Error::Timeout);
            }
            _ => (),
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    if let Ok(io) = io {
        let _ = io.join();
    }
    result
}

#[cfg(test)]
pub(crate) fn sample() -> Vec<u8> {
    use std::fmt::Write;
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    let mut object = |body: &str| {
        offsets.push(pdf.len());
        writeln!(pdf, "{} 0 obj\n{body}\nendobj", offsets.len()).unwrap();
    };
    object("<< /Type /Catalog /Pages 2 0 R >>");
    object("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>");
    for stream in [5, 6] {
        object(&format!(
            "<< /Type /Page /Parent 2 0 R /Resources << >> /MediaBox [0 0 300 200] /Contents {stream} 0 R >>"
        ));
    }
    for color in ["1 0 0", "0 0 1"] {
        let op = format!("{color} rg 0 0 300 200 re f");
        object(&format!(
            "<< /Length {} >>\nstream\n{op}\nendstream",
            op.len()
        ));
    }
    let xref = pdf.len();
    pdf.push_str("xref\n0 7\n0000000000 65535 f \n");
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ").unwrap();
    }
    writeln!(
        pdf,
        "trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
    )
    .unwrap();
    pdf.into_bytes()
}

#[test]
fn document_preview_pdf_renders_distinct_pages_and_rejects_invalid_input() {
    for (i, color) in [[255, 0, 0, 255], [0, 0, 255, 255]].into_iter().enumerate() {
        let page = raster(sample(), i as u32).unwrap();
        assert_eq!(page.count, 2);
        assert_eq!(page.pixels.dimensions(), (900, 600));
        assert_eq!(page.pixels.get_pixel(10, 10).0, color);
    }
    assert!(raster(sample(), 2).is_err());
    assert!(raster(b"%PDF-1.5 invalid".to_vec(), 0).is_err());
    assert!(matches!(receive(&[0; 4][..], 0), Err(Error::Encrypted)));
    assert!(receive(&[255; 12][..], 0).is_err());
    assert!(receive(&[1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0][..], 0).is_err());
}
