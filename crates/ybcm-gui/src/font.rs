use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use memmap2::Mmap;
use std::fs::File;
use tiny_skia::{Color, Pixmap};

struct MappedFont {
    _mmap: Mmap,
    // Safety: points into `_mmap` which lives as long as `MappedFont` and is pinned in a Box.
    font: FontRef<'static>,
}

pub struct FontSet {
    latin: Option<Box<MappedFont>>,
    cjk_regular: Option<Box<MappedFont>>,
    cjk_bold: Option<Box<MappedFont>>,
}

impl FontSet {
    pub fn load() -> Self {
        let latin = load_font("/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf", 0)
            .or_else(|| load_font("/usr/share/fonts/TTF/DejaVuSans.ttf", 0));
        let cjk_regular = load_font("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 2)
            .or_else(|| load_font("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 0));
        let cjk_bold = load_font("/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc", 2)
            .or_else(|| load_font("/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc", 0));

        Self {
            latin,
            cjk_regular,
            cjk_bold,
        }
    }

    fn pick_font(&self, ch: char, bold: bool) -> Option<&FontRef<'static>> {
        let prefer_latin = ch.is_ascii() || ('\u{00A0}'..='\u{024F}').contains(&ch);
        if prefer_latin
            && !bold
            && let Some(ref f) = self.latin
            && f.font.glyph_id(ch).0 != 0
        {
            return Some(&f.font);
        }
        if bold
            && let Some(ref f) = self.cjk_bold
            && f.font.glyph_id(ch).0 != 0
        {
            return Some(&f.font);
        }
        if let Some(ref f) = self.cjk_regular
            && f.font.glyph_id(ch).0 != 0
        {
            return Some(&f.font);
        }
        if let Some(ref f) = self.latin {
            return Some(&f.font);
        }
        None
    }

    pub fn measure(&self, text: &str, size: f32, bold: bool) -> f32 {
        let scale = PxScale::from(size);
        let mut width = 0.0f32;
        for ch in text.chars() {
            if let Some(font) = self.pick_font(ch, bold) {
                let sf = font.as_scaled(scale);
                width += sf.h_advance(font.glyph_id(ch));
            }
        }
        width
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_ellipsized(
        &self,
        pixmap: &mut Pixmap,
        text: &str,
        x: f32,
        y_center: f32,
        max_width: f32,
        size: f32,
        color: Color,
        bold: bool,
    ) {
        if max_width <= 4.0 || text.is_empty() {
            return;
        }
        let full_w = self.measure(text, size, bold);
        if full_w <= max_width {
            self.draw_text(pixmap, text, x, y_center, size, color, bold);
            return;
        }

        let ellipsis = "…";
        let ell_w = self.measure(ellipsis, size, bold);
        let budget = (max_width - ell_w).max(0.0);
        let scale = PxScale::from(size);
        let mut acc = 0.0f32;
        let mut clipped = String::new();
        for ch in text.chars() {
            let adv = self
                .pick_font(ch, bold)
                .map(|f| f.as_scaled(scale).h_advance(f.glyph_id(ch)))
                .unwrap_or(0.0);
            if acc + adv > budget {
                break;
            }
            acc += adv;
            clipped.push(ch);
        }
        clipped.push_str(ellipsis);
        self.draw_text(pixmap, &clipped, x, y_center, size, color, bold);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &self,
        pixmap: &mut Pixmap,
        text: &str,
        x: f32,
        y_center: f32,
        size: f32,
        color: Color,
        bold: bool,
    ) {
        let scale = PxScale::from(size);
        // Optical vertical centering based on cap height (~0.36 * size below center)
        let baseline_y = y_center + size * 0.35;

        let cr = (color.red() * 255.0).round() as u32;
        let cg = (color.green() * 255.0).round() as u32;
        let cb = (color.blue() * 255.0).round() as u32;
        let ca = color.alpha();

        let pw = pixmap.width() as i32;
        let ph = pixmap.height() as i32;
        let data = pixmap.data_mut();

        let mut pen_x = x;
        for ch in text.chars() {
            let Some(font) = self.pick_font(ch, bold) else {
                continue;
            };
            let gid = font.glyph_id(ch);
            let sf = font.as_scaled(scale);
            let advance = sf.h_advance(gid);
            let glyph = gid.with_scale_and_position(scale, ab_glyph::point(pen_x, baseline_y));

            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                let gx0 = bounds.min.x.floor() as i32;
                let gy0 = bounds.min.y.floor() as i32;

                outlined.draw(|rx, ry, cov| {
                    let a = cov * ca;
                    if a <= 0.004 {
                        return;
                    }
                    let px = gx0 + rx as i32;
                    let py = gy0 + ry as i32;
                    if px < 0 || py < 0 || px >= pw || py >= ph {
                        return;
                    }
                    let idx = ((py * pw + px) * 4) as usize;
                    let sa = (a * 255.0).round() as u32;
                    let inv = 255 - sa;

                    // tiny-skia stores premultiplied RGBA
                    let sr = (cr * sa + 127) / 255;
                    let sg = (cg * sa + 127) / 255;
                    let sb = (cb * sa + 127) / 255;

                    let dr = data[idx] as u32;
                    let dg = data[idx + 1] as u32;
                    let db = data[idx + 2] as u32;
                    let da = data[idx + 3] as u32;

                    data[idx] = (sr + (dr * inv + 127) / 255).min(255) as u8;
                    data[idx + 1] = (sg + (dg * inv + 127) / 255).min(255) as u8;
                    data[idx + 2] = (sb + (db * inv + 127) / 255).min(255) as u8;
                    data[idx + 3] = (sa + (da * inv + 127) / 255).min(255) as u8;
                });
            }
            pen_x += advance;
        }
    }
}

fn load_font(path: &str, index: u32) -> Option<Box<MappedFont>> {
    let file = File::open(path).ok()?;
    let mmap = unsafe { Mmap::map(&file).ok()? };
    let slice: &'static [u8] = unsafe { std::slice::from_raw_parts(mmap.as_ptr(), mmap.len()) };
    let font = FontRef::try_from_slice_and_index(slice, index).ok()?;
    Some(Box::new(MappedFont { _mmap: mmap, font }))
}
