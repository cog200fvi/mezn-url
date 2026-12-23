//! Icon validation and re-encoding.
//!
//! Security model: never trust Content-Type, never store or serve the
//! original bytes. Only raster formats (PNG/JPEG/GIF/WebP/ICO) verified by
//! magic bytes are decoded under strict size/pixel/allocation limits and
//! re-encoded to a fresh 64x64 PNG. SVG is rejected outright: it is XML
//! that can carry scripts, and serving it from our own origin would turn a
//! direct visit to the icon URL into script execution under the app origin.

use sha2::{Digest, Sha256};
use std::io::Cursor;

pub const MAX_ICON_BYTES: usize = 2 * 1024 * 1024;
const MAX_DIMENSION: u32 = 1024;
const MAX_ALLOC: u64 = 16 * 1024 * 1024;

#[derive(Debug, PartialEq)]
enum Kind {
    Png,
    Jpeg,
    Gif,
    WebP,
    Ico,
    Svg,
    Unknown,
}

fn sniff(bytes: &[u8]) -> Kind {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Kind::Png;
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Kind::Jpeg;
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Kind::Gif;
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Kind::WebP;
    }
    if bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        return Kind::Ico;
    }
    // SVG: XML or bare <svg>, possibly after BOM/whitespace/comments/doctype.
    let head = &bytes[..bytes.len().min(1024)];
    let text = String::from_utf8_lossy(head);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if text.starts_with('<') && text.to_lowercase().contains("<svg") {
        return Kind::Svg;
    }
    Kind::Unknown
}

/// Validate + decode + re-encode to a 64x64 PNG (aspect preserved,
/// transparent padding). Returns PNG bytes.
pub fn process_icon(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.is_empty() {
        return Err("图标文件为空".into());
    }
    if bytes.len() > MAX_ICON_BYTES {
        return Err("图标文件过大（上限 2MB）".into());
    }
    let format = match sniff(bytes) {
        Kind::Png => image::ImageFormat::Png,
        Kind::Jpeg => image::ImageFormat::Jpeg,
        Kind::Gif => image::ImageFormat::Gif,
        Kind::WebP => image::ImageFormat::WebP,
        Kind::Ico => image::ImageFormat::Ico,
        Kind::Svg => {
            return Err(
                "不支持 SVG 图标（SVG 可携带脚本，有安全风险），请上传 PNG/JPEG/GIF/WebP/ICO"
                    .into(),
            )
        }
        Kind::Unknown => return Err("无法识别的图标格式，仅支持 PNG/JPEG/GIF/WebP/ICO".into()),
    };

    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| format!("图标解码失败：{e}"))?;
    if img.width() == 0 || img.height() == 0 {
        return Err("图标尺寸无效".into());
    }

    let thumb = img.thumbnail(64, 64);
    let mut canvas = image::RgbaImage::new(64, 64);
    let x = ((64 - thumb.width()) / 2) as i64;
    let y = ((64 - thumb.height()) / 2) as i64;
    image::imageops::overlay(&mut canvas, &thumb.to_rgba8(), x, y);

    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new_with_quality(
        Cursor::new(&mut out),
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    );
    image::ImageEncoder::write_image(encoder, &canvas, 64, 64, image::ExtendedColorType::Rgba8)
        .map_err(|e| format!("图标编码失败：{e}"))?;
    Ok(out)
}

/// Content-hash file name; user input never becomes a path component.
pub fn icon_filename(png_bytes: &[u8]) -> String {
    let digest = Sha256::digest(png_bytes);
    let mut name = String::with_capacity(68);
    for b in digest {
        name.push_str(&format!("{b:02x}"));
    }
    name.push_str(".png");
    name
}

pub fn is_valid_icon_filename(name: &str) -> bool {
    name.len() == 68 && name.ends_with(".png") && name[..64].chars().all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 30, 30, 255]));
        let mut out = Vec::new();
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(Cursor::new(&mut out)),
            &img,
            w,
            h,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
        out
    }

    #[test]
    fn reencodes_to_64_png() {
        let out = process_icon(&sample_png(200, 100)).unwrap();
        assert_eq!(sniff(&out), Kind::Png);
        let decoded = image::load_from_memory(&out).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (64, 64));
    }

    #[test]
    fn rejects_svg() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"></svg>"#;
        let err = process_icon(svg).unwrap_err();
        assert!(err.contains("SVG"), "{err}");
        let svg_xml = b"<?xml version=\"1.0\"?>\n<svg></svg>";
        assert!(process_icon(svg_xml).is_err());
    }

    #[test]
    fn rejects_forged_images() {
        // PNG magic + garbage must fail decode, not be stored.
        let mut fake = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        fake.extend_from_slice(b"<script>alert(1)</script>");
        assert!(process_icon(&fake).is_err());
        assert!(process_icon(b"not an image at all").is_err());
        assert!(process_icon(b"").is_err());
    }

    #[test]
    fn filename_validation() {
        let name = icon_filename(b"hello");
        assert!(is_valid_icon_filename(&name));
        assert!(!is_valid_icon_filename("../etc/passwd"));
        assert!(!is_valid_icon_filename("abc.png"));
    }
}
