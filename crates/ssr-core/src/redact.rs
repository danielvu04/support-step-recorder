//! Permanent redaction of a screenshot: the pixels of a region are replaced
//! by solid black in the image data itself, and the result is a new image.
//!
//! This is not an overlay. The caller stores the returned bytes as a new
//! content-addressed asset, so the original pixels are not in it.
//!
//! The result is encoded as lossless WebP. A lossy encoder would not give an
//! exact black inside the region (ringing at block edges) and would alter
//! pixels outside it.

use std::fmt;

use image::{Rgba, RgbaImage};

use crate::assets::{validate_image, ImageError};

/// What a redacted pixel becomes.
pub const BLACK: Rgba<u8> = Rgba([0, 0, 0, 255]);

/// A rectangle in **image pixels** (origin top-left), never screen points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Region {
    pub fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    /// The part of the region inside a `width` × `height` image, or `None`
    /// when nothing is left.
    pub fn clamped(self, width: u32, height: u32) -> Option<Region> {
        let x0 = self.x.min(width);
        let y0 = self.y.min(height);
        let x1 = self.x.saturating_add(self.w).min(width);
        let y1 = self.y.saturating_add(self.h).min(height);
        (x1 > x0 && y1 > y0).then(|| Region::new(x0, y0, x1 - x0, y1 - y0))
    }
}

/// Why a redaction was refused.
#[derive(Debug)]
pub enum RedactError {
    /// The source bytes are not a usable image.
    Image(ImageError),
    /// No region touches the image (empty, or entirely outside).
    NothingToRedact,
    /// The result could not be encoded.
    Encode,
}

impl fmt::Display for RedactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RedactError::Image(e) => write!(f, "{e}"),
            RedactError::NothingToRedact => write!(f, "no region inside the image"),
            RedactError::Encode => write!(f, "the redacted image could not be encoded"),
        }
    }
}

impl std::error::Error for RedactError {}

/// `bytes` (PNG, JPEG or WebP, at most `max_pixels`) with every region filled
/// with solid black, as lossless WebP.
pub fn blackout(bytes: &[u8], regions: &[Region], max_pixels: u64) -> Result<Vec<u8>, RedactError> {
    let (_, width, height) = validate_image(bytes, max_pixels).map_err(RedactError::Image)?;
    let regions: Vec<Region> = regions
        .iter()
        .filter_map(|r| r.clamped(width, height))
        .collect();
    if regions.is_empty() {
        return Err(RedactError::NothingToRedact);
    }
    let mut img = image::load_from_memory(bytes)
        .map_err(|e| RedactError::Image(ImageError::Corrupt(e.to_string())))?
        .to_rgba8();
    for r in &regions {
        fill(&mut img, *r);
    }
    encode_lossless(&img)
}

/// `bytes` (PNG, JPEG or WebP, at most `max_pixels`) with the red click ring
/// drawn centred on the image pixel `(x, y)`, as lossless WebP. The ring is
/// the one the recorder draws on a captured step, sized to the image width,
/// so a screenshot added by hand looks like the others. `(x, y)` may be
/// near an edge (the ring is clipped) but must be inside the image.
pub fn click_marker(bytes: &[u8], x: u32, y: u32, max_pixels: u64) -> Result<Vec<u8>, RedactError> {
    let (_, width, height) = validate_image(bytes, max_pixels).map_err(RedactError::Image)?;
    if x >= width || y >= height {
        return Err(RedactError::NothingToRedact);
    }
    let mut img = image::load_from_memory(bytes)
        .map_err(|e| RedactError::Image(ImageError::Corrupt(e.to_string())))?
        .to_rgba8();
    crate::capture::draw_click_marker(&mut img, x as i32, y as i32);
    encode_lossless(&img)
}

fn fill(img: &mut RgbaImage, r: Region) {
    for y in r.y..r.y + r.h {
        for x in r.x..r.x + r.w {
            img.put_pixel(x, y, BLACK);
        }
    }
}

/// Lossless WebP, tuned for speed: `method` 1 and `quality` 0 halve the time
/// of the library default on a Retina-size screenshot (about 0.5 s instead of
/// 1 s, release build) for a file about 8 % larger. The pixels are the same.
fn encode_lossless(img: &RgbaImage) -> Result<Vec<u8>, RedactError> {
    let mut config = webp::WebPConfig::new().map_err(|()| RedactError::Encode)?;
    config.lossless = 1;
    config.method = 1;
    config.quality = 0.0;
    let out = webp::Encoder::from_rgba(img.as_raw(), img.width(), img.height())
        .encode_advanced(&config)
        .map_err(|_| RedactError::Encode)?;
    Ok(out.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::ImageKind;
    use std::io::Cursor;

    const MAX: u64 = 100_000_000;

    /// A picture where no two neighbouring pixels are alike, so a wrong pixel
    /// is always visible.
    fn pattern(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            Rgba([
                (x * 7 + 40) as u8,
                (y * 11 + 90) as u8,
                (x * 3 + y * 5 + 130) as u8,
                255,
            ])
        })
    }

    fn lossless_webp(img: &RgbaImage) -> Vec<u8> {
        encode_lossless(img).unwrap()
    }

    fn decode(bytes: &[u8]) -> RgbaImage {
        image::load_from_memory(bytes).unwrap().to_rgba8()
    }

    #[test]
    fn pixels_inside_the_region_are_black_and_outside_are_unchanged() {
        let original = pattern(40, 30);
        let region = Region::new(10, 5, 12, 8);
        let out = blackout(&lossless_webp(&original), &[region], MAX).unwrap();
        let got = decode(&out);
        assert_eq!(got.dimensions(), original.dimensions());
        for (x, y, px) in got.enumerate_pixels() {
            let inside = (10..22).contains(&x) && (5..13).contains(&y);
            if inside {
                assert_eq!(*px, BLACK, "({x},{y}) must be black");
            } else {
                assert_eq!(px, original.get_pixel(x, y), "({x},{y}) must be unchanged");
            }
        }
    }

    #[test]
    fn a_lossy_original_gives_exactly_its_decoded_pixels_outside_the_region() {
        // The capture path writes lossy WebP: "unchanged" means unchanged
        // relative to what the original decodes to.
        let lossy = crate::capture::encode_webp(&pattern(48, 32), 70.0);
        let decoded = decode(&lossy);
        let out = blackout(&lossy, &[Region::new(0, 0, 16, 16)], MAX).unwrap();
        let got = decode(&out);
        for (x, y, px) in got.enumerate_pixels() {
            if x < 16 && y < 16 {
                assert_eq!(*px, BLACK);
            } else {
                assert_eq!(px, decoded.get_pixel(x, y), "({x},{y})");
            }
        }
    }

    #[test]
    fn several_overlapping_regions_and_every_edge() {
        let original = pattern(20, 20);
        let regions = [
            Region::new(0, 0, 4, 4),   // top-left corner
            Region::new(16, 16, 4, 4), // bottom-right corner
            Region::new(2, 2, 6, 6),   // overlaps the first
            Region::new(0, 10, 20, 1), // full-width line
            Region::new(10, 0, 1, 20), // full-height line
        ];
        let got = decode(&blackout(&lossless_webp(&original), &regions, MAX).unwrap());
        let covered = |x: u32, y: u32| {
            regions
                .iter()
                .any(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)
        };
        for (x, y, px) in got.enumerate_pixels() {
            if covered(x, y) {
                assert_eq!(*px, BLACK, "({x},{y})");
            } else {
                assert_eq!(px, original.get_pixel(x, y), "({x},{y})");
            }
        }
    }

    #[test]
    fn a_region_larger_than_the_image_is_clamped() {
        let got = decode(
            &blackout(
                &lossless_webp(&pattern(10, 10)),
                &[Region::new(5, 5, 1000, 1000)],
                MAX,
            )
            .unwrap(),
        );
        assert_eq!(got.dimensions(), (10, 10));
        assert_eq!(*got.get_pixel(9, 9), BLACK);
        assert_eq!(*got.get_pixel(5, 5), BLACK);
        assert_ne!(*got.get_pixel(4, 4), BLACK);
    }

    #[test]
    fn a_region_with_nothing_inside_the_image_is_refused() {
        let src = lossless_webp(&pattern(10, 10));
        for r in [
            Region::new(0, 0, 0, 5),
            Region::new(0, 0, 5, 0),
            Region::new(10, 0, 5, 5),
            Region::new(0, 10, 5, 5),
            Region::new(u32::MAX, u32::MAX, 5, 5),
        ] {
            assert!(
                matches!(blackout(&src, &[r], MAX), Err(RedactError::NothingToRedact)),
                "{r:?}"
            );
        }
        assert!(matches!(
            blackout(&src, &[], MAX),
            Err(RedactError::NothingToRedact)
        ));
    }

    #[test]
    fn the_result_is_a_new_webp_of_the_same_size() {
        let src = lossless_webp(&pattern(16, 16));
        let out = blackout(&src, &[Region::new(1, 1, 3, 3)], MAX).unwrap();
        assert_eq!(ImageKind::sniff(&out), Some(ImageKind::Webp));
        assert_ne!(
            crate::assets::sha256_hex(&src),
            crate::assets::sha256_hex(&out)
        );
        assert_eq!(decode(&out).dimensions(), (16, 16));
    }

    #[test]
    fn png_and_jpeg_originals_come_out_as_webp() {
        let img = pattern(16, 16);
        for fmt in [image::ImageFormat::Png, image::ImageFormat::Jpeg] {
            let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
            let mut src = Cursor::new(Vec::new());
            rgb.write_to(&mut src, fmt).unwrap();
            let out = blackout(&src.into_inner(), &[Region::new(0, 0, 8, 8)], MAX).unwrap();
            assert_eq!(ImageKind::sniff(&out), Some(ImageKind::Webp), "{fmt:?}");
            assert_eq!(*decode(&out).get_pixel(3, 3), BLACK);
        }
    }

    #[test]
    fn oversized_and_non_image_input_is_refused() {
        let src = lossless_webp(&pattern(20, 20));
        assert!(matches!(
            blackout(&src, &[Region::new(0, 0, 5, 5)], 100),
            Err(RedactError::Image(ImageError::TooManyPixels { .. }))
        ));
        assert!(matches!(
            blackout(b"not an image", &[Region::new(0, 0, 5, 5)], MAX),
            Err(RedactError::Image(ImageError::UnsupportedFormat))
        ));
    }

    #[test]
    fn clamped_keeps_only_the_part_inside() {
        assert_eq!(
            Region::new(3, 4, 10, 10).clamped(8, 8),
            Some(Region::new(3, 4, 5, 4))
        );
        assert_eq!(Region::new(8, 0, 2, 2).clamped(8, 8), None);
    }
}
