//! PDF text, through PDFium. A page that holds a picture and almost no text is
//! drawn and read with OCR when that is on.

#[cfg(feature = "native")]
pub(crate) use native::read;

#[cfg(not(feature = "native"))]
pub(crate) fn read(
    _bytes: &[u8],
    _options: &crate::Options,
    _clock: &crate::Clock,
    _sink: &mut crate::sink::Sink,
) -> Result<bool, crate::Refusal> {
    Err(crate::Refusal::Unsupported)
}

/// PDFium writes `U+0002` for two things. Where a word is hyphenated at a
/// line end it writes the mark in place of the hyphen, with or without a
/// line break after it, and the two halves join.
///
/// Where a font maps its space glyph to a character PDFium cannot name, it
/// writes the mark between every two words, and a page of that has more
/// marks than real spaces: each mark is then a space. Line endings become
/// `\n`.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
fn clean(text: &str) -> String {
    let marks = text.matches('\u{2}').count();
    let between_words = marks > text.matches(' ').count();
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{2}' if between_words => out.push(' '),
            '\u{2}' => {
                if chars.peek() == Some(&'\r') {
                    chars.next();
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                } else if chars.peek() == Some(&'\n') {
                    chars.next();
                }
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(feature = "native")]
mod native {
    use std::sync::OnceLock;

    use pdfium_render::prelude::*;

    use super::clean;
    use crate::ocr::Session;
    use crate::pixels::MAX_OCR_PIXELS;
    use crate::{Clock, Options, Refusal, sink::Sink};

    /// The resolution a page is drawn at for OCR. On scanned pages read at 100,
    /// 150, 200 and 300 dpi, 200 read the same words as 300 and 150 and below
    /// misread more, while 300 took 40 % more memory for the same words.
    const RENDER_DPI: u32 = 200;

    const ALMOST_NO_TEXT: usize = 50;

    const SCAN_SHARE: f32 = 0.25;

    const OBJECTS_LOOKED_AT: usize = 4096;

    /// Returns whether the time budget cut the reading of a scanned page short.
    pub(crate) fn read(
        bytes: &[u8],
        options: &Options,
        clock: &Clock,
        sink: &mut Sink,
    ) -> Result<bool, Refusal> {
        let pdfium = engine()?;
        let document = pdfium
            .load_pdf_from_byte_slice(bytes, None)
            .map_err(opening)?;
        let mut session = options.ocr.as_ref().map(Session::new);
        let mut cut_short = false;
        let pages = document.pages();
        for index in 0..pages.len() {
            if sink.is_full() {
                break;
            }
            // A page PDFium cannot load is left out; the rest are still read.
            let Ok(mut page) = pages.get(index) else {
                continue;
            };
            let layer = page_text(&mut page)
                .map(|text| clean(&text))
                .unwrap_or_default();
            let visible = layer.chars().filter(|c| !c.is_whitespace()).count();
            let mut text = layer;
            if visible < ALMOST_NO_TEXT
                && let Some(session) = session.as_mut()
                && looks_scanned(&page, visible)
            {
                let (read, short) = ocr_page(&page, session, clock)?;
                cut_short |= short;
                if !read.trim().is_empty() {
                    text = read;
                }
            }
            sink.push_words(&text, true);
            sink.break_line();
        }
        Ok(cut_short)
    }

    fn page_text(page: &mut PdfPage) -> Result<String, PdfiumError> {
        // Not `text.all()`: it reads a box from zero to the size as shown, but
        // characters lie where the page stores them (pdfium-render 0.9.8).
        let bounds = page.boundaries().bounding()?.bounds;
        let rotation = page.rotation()?;
        if rotation != PdfPageRenderRotation::None {
            let text = page.text()?;
            if is_turned(&text, bounds) {
                return Ok(characters_within(&text, bounds));
            }
            drop(text);
            // PDFium orders lines by the page as shown. For text stored upright
            // that reverses them, and joins the wrong halves of hyphenated words
            // (PDFium chromium/8206).
            page.set_rotation(PdfPageRenderRotation::None);
        }
        let read = page.text().map(|text| text.inside_rect(bounds));
        // A scanned page is still drawn as it is shown.
        page.set_rotation(rotation);
        read
    }

    fn lies_on(character: &PdfPageTextChar, bounds: PdfRect) -> bool {
        character
            .tight_bounds()
            .is_ok_and(|at| at.does_overlap(&bounds))
    }

    fn is_turned(text: &PdfPageText, bounds: PdfRect) -> bool {
        let chars = text.chars();
        let balance: i64 = chars
            .iter()
            .filter(|c| !c.is_generated().unwrap_or(true) && lies_on(c, bounds))
            .map(|c| match c.angle_radians() {
                Ok(angle) if angle.cos() < 0.5 => 1,
                _ => -1,
            })
            .sum();
        balance > 0
    }

    // PDFium's read of a box breaks a line only where the height changes, which
    // joins the lines of turned text. Its characters carry its own line breaks.
    // Each `unicode_value` is one UTF-16 unit, so `unicode_char` would drop both
    // halves of a pair (PDFium chromium/8206).
    fn characters_within(text: &PdfPageText, bounds: PdfRect) -> String {
        let units: Vec<u16> = text
            .chars()
            .iter()
            .map(|c| {
                let unit = c.unicode_value() as u16;
                // A space's box can have almost no height, so one on an edge can be
                // outside. A character left out still ends the word before it.
                if c.is_generated().unwrap_or(false) || unit == 0x20 || lies_on(&c, bounds) {
                    unit
                } else {
                    u16::from(b'\n')
                }
            })
            .filter(|&unit| unit != 0)
            .collect();
        String::from_utf16_lossy(&units)
    }

    /// PDFium initializes once for the whole process, and its handle is shared by every reading.
    fn engine() -> Result<&'static Pdfium, Refusal> {
        static PDFIUM: OnceLock<Result<Pdfium, String>> = OnceLock::new();
        PDFIUM
            .get_or_init(|| {
                Pdfium::bind_to_statically_linked_library()
                    .map(Pdfium::new)
                    .map_err(|error| format!("{error:?}"))
            })
            .as_ref()
            .map_err(|reason| Refusal::Malformed(format!("PDFium did not start: {reason}")))
    }

    fn opening(error: PdfiumError) -> Refusal {
        match error {
            PdfiumError::PdfiumLibraryInternalError(
                PdfiumInternalError::PasswordError | PdfiumInternalError::SecurityError,
            ) => Refusal::Encrypted,
            error => Refusal::Malformed(format!("cannot open the PDF: {error:?}")),
        }
    }

    /// Whether a page with `visible` text characters is a picture to read: it
    /// holds an image that covers a good part of it, or it holds no text and
    /// something else is drawn (text turned into outlines). A few words over a
    /// blank page are not.
    fn looks_scanned(page: &PdfPage, visible: usize) -> bool {
        let area = page.width().value * page.height().value;
        let mut drawn = false;
        for object in page.objects().iter().take(OBJECTS_LOOKED_AT) {
            drawn = true;
            if matches!(
                object.object_type(),
                PdfPageObjectType::Image | PdfPageObjectType::XObjectForm
            ) && area > 0.0
                && object
                    .bounds()
                    .map(|bounds| bounds.width().value * bounds.height().value / area)
                    .is_ok_and(|share| share >= SCAN_SHARE)
            {
                return true;
            }
        }
        visible == 0 && drawn
    }

    fn ocr_page(
        page: &PdfPage,
        session: &mut Session,
        clock: &Clock,
    ) -> Result<(String, bool), Refusal> {
        if clock.remaining().is_some_and(|left| left.is_zero()) {
            return Ok((String::new(), true));
        }
        let (width, height) = target_size(page.width().value, page.height().value);
        let config = PdfRenderConfig::new()
            .set_target_size(width, height)
            .set_format(PdfBitmapFormat::BGRx)
            .set_clear_color(PdfColor::WHITE);
        let bitmap = page
            .render_with_config(&config)
            .map_err(|error| Refusal::Malformed(format!("cannot draw a page: {error:?}")))?;
        let gray = destride(
            &bitmap.as_raw_bytes(),
            bitmap.width() as usize,
            bitmap.height() as usize,
        )
        .ok_or_else(|| Refusal::Malformed("a drawn page has an unexpected layout".into()))?;
        drop(bitmap);
        let read = session.read(&gray, RENDER_DPI, clock)?;
        Ok((read.text, read.cut_short))
    }

    fn target_size(width: f32, height: f32) -> (i32, i32) {
        let scale = f64::from(RENDER_DPI) / 72.0;
        let (mut w, mut h) = (f64::from(width) * scale, f64::from(height) * scale);
        if !(w.is_finite() && h.is_finite()) || w <= 0.0 || h <= 0.0 {
            return (1, 1);
        }
        let pixels = w * h;
        if pixels > MAX_OCR_PIXELS as f64 {
            let shrink = (MAX_OCR_PIXELS as f64 / pixels).sqrt();
            w *= shrink;
            h *= shrink;
        }
        // One side of a very long page may round to nothing; keep one pixel.
        (w.max(1.0) as i32, h.max(1.0) as i32)
    }

    fn destride(buffer: &[u8], width: usize, height: usize) -> Option<image::GrayImage> {
        if width == 0 || height == 0 || !buffer.len().is_multiple_of(height) {
            return None;
        }
        let stride = buffer.len() / height;
        if stride < width * 4 {
            return None;
        }
        let mut pixels = Vec::with_capacity(width * height);
        for row in buffer.chunks_exact(stride) {
            for &[b, g, r, _] in row[..width * 4].as_chunks::<4>().0 {
                let (b, g, r) = (u32::from(b), u32::from(g), u32::from(r));
                pixels.push(((r * 77 + g * 151 + b * 28) >> 8) as u8);
            }
        }
        image::GrayImage::from_raw(width as u32, height as u32, pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn a_hyphenated_line_end_joins_the_word() {
        assert_eq!(
            clean("an inter\u{2}\r\nnational word"),
            "an international word"
        );
        assert_eq!(
            clean("an inter\u{2}\nnational word"),
            "an international word"
        );
    }

    #[test]
    fn line_endings_become_line_feeds() {
        assert_eq!(clean("one\r\ntwo\rthree\nfour"), "one\ntwo\nthree\nfour");
    }

    #[test]
    fn a_mark_in_the_middle_of_a_word_joins_it_when_the_page_has_real_spaces() {
        assert_eq!(
            clean("a learn\u{2}ing residual function with FAA\u{2}approved"),
            "a learning residual function with FAAapproved"
        );
    }

    #[test]
    fn a_page_with_a_mark_between_every_word_has_spaces_instead() {
        assert_eq!(
            clean("The\u{2}degree\u{2}to\u{2}which\u{2}\r\nNext"),
            "The degree to which \nNext"
        );
    }

    #[test]
    fn a_mark_at_the_very_end_leaves_nothing_behind() {
        assert_eq!(clean("a b\u{2}"), "a b");
    }
}
