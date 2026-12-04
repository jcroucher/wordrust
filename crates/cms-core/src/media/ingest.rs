//! What an upload becomes before it is stored (E05-02, E05-06).
//!
//! - **JPEG, PNG and static WebP** are decoded and re-encoded. EXIF (GPS, camera
//!   serial, …), XMP, IPTC, text chunks and anything appended after the image
//!   are dropped. The EXIF orientation is applied to the pixels first, so the
//!   picture still looks the right way up. The ICC colour profile is kept for
//!   JPEG and PNG (it is colour data, not metadata about the person).
//! - **GIF** is decoded to indexed frames and re-encoded losslessly with the same
//!   palettes, delays and loop count. Comments, application blocks and trailing
//!   bytes are dropped.
//! - **Animated WebP** is rebuilt from its image chunks only (no EXIF/XMP/ICC),
//!   after every frame has been decoded to prove it is a real image.
//! - **SVG** goes through the allow-list sanitiser in [`super::svg`].
//! - **AVIF** is refused: decoding it needs a C library (dav1d), so it can't be
//!   re-encoded with pure-Rust code yet.
//! - PDF, MP4, WebM and MP3 are stored as uploaded (served with `nosniff`).
//!
//! Everything here is CPU-bound and synchronous: call it from `spawn_blocking`.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::metadata::Orientation;
use image::{
    AnimationDecoder, DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageFormat,
    ImageReader, Limits,
};

use super::svg;

/// Longest side, in pixels, of an image we will decode.
pub const MAX_DIMENSION: u32 = 16_384;
/// Largest image, in pixels (50 MP), so a tiny file can't claim a huge canvas.
pub const MAX_PIXELS: u64 = 50_000_000;
/// Decoder allocation cap.
const MAX_ALLOC: u64 = 512 * 1024 * 1024;
/// Animated images: frames and total decoded bytes across frames.
const MAX_FRAMES: usize = 2_000;
const MAX_FRAME_BYTES: u64 = 256 * 1024 * 1024;
/// Largest ICC profile we carry over.
const MAX_ICC: usize = 1 << 20;
/// JPEG re-encode quality: visually lossless for photos.
pub const JPEG_QUALITY: u8 = 88;
/// Lossy WebP re-encode quality.
const WEBP_QUALITY: f32 = 90.0;

/// Mime types stored as uploaded (no re-encode).
const PASSTHROUGH: [&str; 4] = ["application/pdf", "video/mp4", "video/webm", "audio/mpeg"];

/// The file to store.
#[derive(Debug)]
pub struct Processed {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Rejected {
    /// Not a type we accept (415).
    #[error("{0}")]
    Unsupported(String),
    /// Claims to be an accepted type but doesn't decode (422).
    #[error("{0}")]
    Invalid(String),
}

const UNSUPPORTED: &str =
    "Upload an image (JPEG, PNG, GIF, WebP or SVG), a PDF, or MP4/WebM/MP3 media.";

/// Sniffs `data` by content (never by name) and returns what to store.
pub fn process(data: &[u8]) -> Result<Processed, Rejected> {
    match infer::get(data).map(|t| t.mime_type()) {
        Some("image/jpeg") => raster(data, ImageFormat::Jpeg),
        Some("image/png") => raster(data, ImageFormat::Png),
        Some("image/webp") => webp(data),
        Some("image/gif") => gif(data),
        Some("image/avif") => Err(Rejected::Unsupported(
            "AVIF uploads aren't supported yet: they can't be cleaned of metadata. Upload a JPEG, PNG or WebP."
                .into(),
        )),
        Some(m) if PASSTHROUGH.contains(&m) => Ok(Processed {
            bytes: data.to_vec(),
            mime: PASSTHROUGH.iter().find(|p| **p == m).copied().unwrap_or(""),
            width: None,
            height: None,
        }),
        None | Some("text/xml") if svg::looks_like_svg(data) => {
            let clean = svg::sanitize(data).map_err(Rejected::Invalid)?;
            Ok(Processed {
                bytes: clean.bytes,
                mime: "image/svg+xml",
                width: clean.width,
                height: clean.height,
            })
        }
        _ => Err(Rejected::Unsupported(UNSUPPORTED.into())),
    }
}

/// The decoder limits used for every untrusted image.
pub fn limits() -> Limits {
    let mut l = Limits::default();
    l.max_image_width = Some(MAX_DIMENSION);
    l.max_image_height = Some(MAX_DIMENSION);
    l.max_alloc = Some(MAX_ALLOC);
    l
}

fn invalid(what: &str) -> impl Fn(image::ImageError) -> Rejected + '_ {
    move |e| Rejected::Invalid(format!("This {what} file can't be read: {e}"))
}

fn check_pixels(w: u32, h: u32) -> Result<(), Rejected> {
    if w == 0 || h == 0 {
        return Err(Rejected::Invalid("The image has no pixels.".into()));
    }
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(Rejected::Invalid(format!(
            "The image is {w}×{h} pixels; the limit is {} megapixels.",
            MAX_PIXELS / 1_000_000
        )));
    }
    Ok(())
}

/// A decoded still image with its orientation applied, plus its ICC profile.
pub struct Decoded {
    pub image: DynamicImage,
    pub icc: Option<Vec<u8>>,
}

/// Decodes a still image under [`limits`], applying the EXIF orientation.
pub fn decode(data: &[u8], format: ImageFormat) -> Result<Decoded, Rejected> {
    let what = format.extensions_str().first().copied().unwrap_or("image");
    let mut reader = ImageReader::with_format(Cursor::new(data), format);
    reader.limits(limits());
    let mut decoder = reader.into_decoder().map_err(invalid(what))?;
    let (w, h) = decoder.dimensions();
    check_pixels(w, h)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let icc = decoder
        .icc_profile()
        .ok()
        .flatten()
        .filter(|p| p.len() <= MAX_ICC);
    let mut image = DynamicImage::from_decoder(decoder).map_err(invalid(what))?;
    image.apply_orientation(orientation);
    Ok(Decoded { image, icc })
}

fn raster(data: &[u8], format: ImageFormat) -> Result<Processed, Rejected> {
    let Decoded { image, icc } = decode(data, format)?;
    let (bytes, mime) = match format {
        ImageFormat::Png => (encode_png(&image, icc), "image/png"),
        _ => (encode_jpeg(&image, icc, JPEG_QUALITY), "image/jpeg"),
    };
    let bytes = bytes.map_err(|e| Rejected::Invalid(format!("Re-encoding failed: {e}")))?;
    Ok(Processed {
        bytes,
        mime,
        width: Some(image.width()),
        height: Some(image.height()),
    })
}

/// Encodes as baseline JPEG (grey stays grey; anything else becomes RGB).
pub fn encode_jpeg(
    img: &DynamicImage,
    icc: Option<Vec<u8>>,
    quality: u8,
) -> image::ImageResult<Vec<u8>> {
    let mut out = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut out, quality);
    if let Some(p) = icc {
        let _ = enc.set_icc_profile(p);
    }
    let (w, h) = (img.width(), img.height());
    match img {
        DynamicImage::ImageLuma8(g) => enc.write_image(g.as_raw(), w, h, ExtendedColorType::L8)?,
        other => {
            let rgb = other.to_rgb8();
            enc.write_image(rgb.as_raw(), w, h, ExtendedColorType::Rgb8)?;
        }
    }
    Ok(out)
}

/// Encodes as PNG with only the image chunks (and iCCP when given).
pub fn encode_png(img: &DynamicImage, icc: Option<Vec<u8>>) -> image::ImageResult<Vec<u8>> {
    let mut out = Vec::new();
    let mut enc =
        PngEncoder::new_with_quality(&mut out, CompressionType::Default, FilterType::Adaptive);
    if let Some(p) = icc {
        let _ = enc.set_icc_profile(p);
    }
    enc.write_image(
        img.as_bytes(),
        img.width(),
        img.height(),
        img.color().into(),
    )?;
    Ok(out)
}

/// Encodes as WebP with libwebp: lossy at `quality`, or lossless. `method` is
/// libwebp's speed/size trade-off (0 fastest … 6 smallest; its default is 4).
pub fn encode_webp(img: &DynamicImage, quality: Option<f32>, method: i32) -> Vec<u8> {
    let (w, h) = (img.width(), img.height());
    let alpha = img.color().has_alpha();
    let pixels = if alpha {
        img.to_rgba8().into_raw()
    } else {
        img.to_rgb8().into_raw()
    };
    let enc = if alpha {
        webp::Encoder::from_rgba(&pixels, w, h)
    } else {
        webp::Encoder::from_rgb(&pixels, w, h)
    };
    let Ok(mut config) = webp::WebPConfig::new() else {
        // Only fails on a libwebp version mismatch; fall back to the defaults.
        return match quality {
            Some(q) => enc.encode(q).to_vec(),
            None => enc.encode_lossless().to_vec(),
        };
    };
    config.lossless = i32::from(quality.is_none());
    config.alpha_compression = i32::from(quality.is_some());
    config.quality = quality.unwrap_or(75.0);
    config.method = method.clamp(0, 6);
    match enc.encode_advanced(&config) {
        Ok(mem) => mem.to_vec(),
        Err(_) => match quality {
            Some(q) => enc.encode(q).to_vec(),
            None => enc.encode_lossless().to_vec(),
        },
    }
}

// --- GIF ---------------------------------------------------------------------

fn gif(data: &[u8]) -> Result<Processed, Rejected> {
    let bad = |e: &dyn std::fmt::Display| Rejected::Invalid(format!("This GIF can't be read: {e}"));
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::Indexed);
    opts.set_memory_limit(gif::MemoryLimit::Bytes(
        std::num::NonZeroU64::new(64 * 1024 * 1024).expect("non-zero"),
    ));
    let mut dec = opts.read_info(Cursor::new(data)).map_err(|e| bad(&e))?;
    let (w, h) = (dec.width(), dec.height());
    check_pixels(u32::from(w), u32::from(h))?;
    let global = dec.global_palette().map(<[u8]>::to_vec).unwrap_or_default();
    // Frames are kept as palette indices (one byte per pixel), so this is bounded
    // by MAX_FRAME_BYTES, not by canvas size × frames.
    let mut frames: Vec<gif::Frame<'static>> = Vec::new();
    let mut total = 0u64;
    while let Some(frame) = dec.read_next_frame().map_err(|e| bad(&e))? {
        total += frame.buffer.len() as u64;
        if frames.len() >= MAX_FRAMES || total > MAX_FRAME_BYTES {
            return Err(Rejected::Invalid(format!(
                "The GIF is too large to process (at most {MAX_FRAMES} frames)."
            )));
        }
        frames.push(frame.clone());
    }
    if frames.is_empty() {
        return Err(Rejected::Invalid("The GIF has no frames.".into()));
    }
    let mut out = Vec::new();
    {
        let mut enc = gif::Encoder::new(&mut out, w, h, &global).map_err(|e| bad(&e))?;
        if frames.len() > 1 {
            enc.set_repeat(dec.repeat()).map_err(|e| bad(&e))?;
        }
        for frame in &frames {
            enc.write_frame(frame).map_err(|e| bad(&e))?;
        }
    }
    Ok(Processed {
        bytes: out,
        mime: "image/gif",
        width: Some(u32::from(w)),
        height: Some(u32::from(h)),
    })
}

// --- WebP --------------------------------------------------------------------

/// VP8X flag bits that announce metadata chunks.
const VP8X_ICC: u8 = 0x20;
const VP8X_EXIF: u8 = 0x08;
const VP8X_XMP: u8 = 0x04;

/// RIFF chunks of a WebP file: `(fourcc, payload)`.
fn riff_chunks(data: &[u8]) -> Option<Vec<([u8; 4], &[u8])>> {
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return None;
    }
    let declared = u32::from_le_bytes(data[4..8].try_into().ok()?) as usize;
    let end = data.len().min(declared.checked_add(8)?);
    chunk_list(&data[12..end])
}

/// A run of `fourcc, length, payload[, pad]` chunks filling `data`.
fn chunk_list(data: &[u8]) -> Option<Vec<([u8; 4], &[u8])>> {
    let end = data.len();
    let mut chunks = Vec::new();
    let mut at = 0;
    while at + 8 <= end {
        let fourcc: [u8; 4] = data[at..at + 4].try_into().ok()?;
        let len = u32::from_le_bytes(data[at + 4..at + 8].try_into().ok()?) as usize;
        let start = at + 8;
        let stop = start.checked_add(len)?;
        if stop > end {
            return None;
        }
        chunks.push((fourcc, &data[start..stop]));
        at = stop + (len & 1);
    }
    Some(chunks)
}

/// Bytes before an ANMF frame's sub-chunks: position, size, duration, flags.
const ANMF_HEADER: usize = 16;

/// An ANMF payload with only its image data (ALPH, `VP8 `, VP8L) kept: unknown
/// sub-chunks could carry anything. `None` when malformed.
fn clean_anmf(payload: &[u8]) -> Option<Vec<u8>> {
    let header = payload.get(..ANMF_HEADER)?;
    let mut out = header.to_vec();
    for (fourcc, data) in chunk_list(&payload[ANMF_HEADER..])? {
        if !matches!(&fourcc, b"ALPH" | b"VP8 " | b"VP8L") {
            continue;
        }
        out.extend_from_slice(&fourcc);
        out.extend_from_slice(&u32::try_from(data.len()).ok()?.to_le_bytes());
        out.extend_from_slice(data);
        if data.len() % 2 == 1 {
            out.push(0);
        }
    }
    Some(out)
}

fn riff_build(chunks: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(b"WEBP");
    for (fourcc, payload) in chunks {
        body.extend_from_slice(fourcc);
        body.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        body.extend_from_slice(payload);
        if payload.len() % 2 == 1 {
            body.push(0);
        }
    }
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn webp(data: &[u8]) -> Result<Processed, Rejected> {
    let chunks = riff_chunks(data)
        .ok_or_else(|| Rejected::Invalid("This WebP file is malformed.".into()))?;
    if chunks.iter().any(|(c, _)| c == b"ANIM") {
        return animated_webp(data, &chunks);
    }
    let Decoded { image, .. } = decode(data, ImageFormat::WebP)?;
    let lossless = chunks.iter().any(|(c, _)| c == b"VP8L");
    let bytes = encode_webp(&image, if lossless { None } else { Some(WEBP_QUALITY) }, 4);
    Ok(Processed {
        bytes,
        mime: "image/webp",
        width: Some(image.width()),
        height: Some(image.height()),
    })
}

/// Keeps only VP8X (metadata flags cleared), ANIM and ANMF (with only their
/// image sub-chunks), after decoding every frame under the frame limits.
fn animated_webp(data: &[u8], chunks: &[([u8; 4], &[u8])]) -> Result<Processed, Rejected> {
    let bad = |e: image::ImageError| Rejected::Invalid(format!("This WebP can't be read: {e}"));
    let mut decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(data)).map_err(bad)?;
    decoder.set_limits(limits()).map_err(bad)?;
    let (w, h) = decoder.dimensions();
    check_pixels(w, h)?;
    let per_frame = u64::from(w) * u64::from(h) * 4;
    let mut frames = 0usize;
    for frame in decoder.into_frames() {
        frame.map_err(bad)?;
        frames += 1;
        if frames > MAX_FRAMES || per_frame * frames as u64 > MAX_FRAME_BYTES * 4 {
            return Err(Rejected::Invalid(format!(
                "The WebP is too large to process (at most {MAX_FRAMES} frames)."
            )));
        }
    }
    let mut kept: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    for (c, p) in chunks {
        let p = match c {
            b"VP8X" => {
                let mut p = p.to_vec();
                if let Some(flags) = p.first_mut() {
                    *flags &= !(VP8X_ICC | VP8X_EXIF | VP8X_XMP);
                }
                p
            }
            b"ANIM" => p.to_vec(),
            b"ANMF" => clean_anmf(p)
                .ok_or_else(|| Rejected::Invalid("This WebP file is malformed.".into()))?,
            _ => continue,
        };
        kept.push((*c, p));
    }
    Ok(Processed {
        bytes: riff_build(&kept),
        mime: "image/webp",
        width: Some(w),
        height: Some(h),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn php_is_not_an_image() {
        let err = process(b"<?php system($_GET['c']); ?>").unwrap_err();
        assert!(matches!(err, Rejected::Unsupported(_)));
    }

    #[test]
    fn a_jpeg_header_with_garbage_is_invalid() {
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 16];
        data.extend_from_slice(b"JFIF\0garbage garbage garbage");
        assert!(matches!(process(&data), Err(Rejected::Invalid(_))));
    }

    use image::{Rgb, RgbImage};

    /// A TIFF/EXIF blob: Orientation = `orientation` and a GPS IFD with a latitude.
    pub(crate) fn exif_blob(orientation: u16) -> Vec<u8> {
        let mut t = b"II*\0".to_vec();
        t.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset
        t.extend_from_slice(&2u16.to_le_bytes()); // two entries
        // Orientation, SHORT, 1, value
        t.extend_from_slice(&0x0112u16.to_le_bytes());
        t.extend_from_slice(&3u16.to_le_bytes());
        t.extend_from_slice(&1u32.to_le_bytes());
        t.extend_from_slice(&orientation.to_le_bytes());
        t.extend_from_slice(&[0, 0]);
        // GPSInfo, LONG, 1, offset of the GPS IFD (8 + 2 + 24 + 4 = 38)
        t.extend_from_slice(&0x8825u16.to_le_bytes());
        t.extend_from_slice(&4u16.to_le_bytes());
        t.extend_from_slice(&1u32.to_le_bytes());
        t.extend_from_slice(&38u32.to_le_bytes());
        t.extend_from_slice(&0u32.to_le_bytes()); // no next IFD
        // GPS IFD: GPSLatitudeRef "N", GPSVersionID
        t.extend_from_slice(&2u16.to_le_bytes());
        t.extend_from_slice(&0x0001u16.to_le_bytes());
        t.extend_from_slice(&2u16.to_le_bytes());
        t.extend_from_slice(&2u32.to_le_bytes());
        t.extend_from_slice(b"N\0\0\0");
        t.extend_from_slice(&0x0000u16.to_le_bytes());
        t.extend_from_slice(&1u16.to_le_bytes());
        t.extend_from_slice(&4u32.to_le_bytes());
        t.extend_from_slice(&[2, 3, 0, 0]);
        t.extend_from_slice(&0u32.to_le_bytes());
        t
    }

    /// A 64×32 JPEG, left half red and right half blue, with a GPS EXIF segment
    /// and a PHP comment segment.
    fn camera_jpeg(orientation: u16) -> Vec<u8> {
        let img = RgbImage::from_fn(64, 32, |x, _| {
            if x < 32 {
                Rgb([230, 20, 20])
            } else {
                Rgb([20, 20, 230])
            }
        });
        let plain = encode_jpeg(&DynamicImage::ImageRgb8(img), None, 95).unwrap();
        let mut exif = b"Exif\0\0".to_vec();
        exif.extend_from_slice(&exif_blob(orientation));
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
        out.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&exif);
        let comment = b"<?php system($_GET['c']); ?>";
        out.extend_from_slice(&[0xFF, 0xFE]);
        out.extend_from_slice(&((comment.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(comment);
        out.extend_from_slice(&plain[2..]);
        out
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn has(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn exif_and_gps_are_stripped_and_orientation_applied() {
        let input = camera_jpeg(6);
        // The fixture really carries what we want gone.
        let mut d = ImageReader::with_format(Cursor::new(&input), ImageFormat::Jpeg)
            .into_decoder()
            .unwrap();
        assert!(d.exif_metadata().unwrap().is_some());
        assert_eq!(d.orientation().unwrap(), Orientation::Rotate90);

        let out = process(&input).unwrap();
        assert_eq!(out.mime, "image/jpeg");
        assert!(!has(&out.bytes, b"Exif"), "EXIF survived");
        assert!(!has(&out.bytes, b"<?php"), "comment survived");
        let mut d = ImageReader::with_format(Cursor::new(&out.bytes), ImageFormat::Jpeg)
            .into_decoder()
            .unwrap();
        assert_eq!(d.exif_metadata().unwrap(), None);
        // Rotate90 (clockwise): the 64×32 image is now 32×64, with the left
        // (red) half on top.
        assert_eq!((out.width, out.height), (Some(32), Some(64)));
        let px = DynamicImage::from_decoder(d).unwrap().to_rgb8();
        assert_eq!(px.dimensions(), (32, 64));
        let top = px.get_pixel(16, 8).0;
        let bottom = px.get_pixel(16, 56).0;
        assert!(top[0] > 180 && top[2] < 80, "top {top:?}");
        assert!(bottom[2] > 180 && bottom[0] < 80, "bottom {bottom:?}");
    }

    #[test]
    fn png_text_chunks_and_trailers_are_dropped() {
        let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(4, 4, Rgb([1, 2, 3])));
        let png = encode_png(&img, None).unwrap();
        // tEXt chunk with a secret, inserted after IHDR (8 + 25 bytes), then a
        // PHP trailer after IEND.
        let mut chunk = Vec::new();
        let data = b"Comment\0GPS 51.5N secret";
        chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
        chunk.extend_from_slice(b"tEXt");
        chunk.extend_from_slice(data);
        let mut crc_input = b"tEXt".to_vec();
        crc_input.extend_from_slice(data);
        chunk.extend_from_slice(&crc32(&crc_input).to_be_bytes());
        let mut input = png[..33].to_vec();
        input.extend_from_slice(&chunk);
        input.extend_from_slice(&png[33..]);
        input.extend_from_slice(b"<?php echo 1; ?>");
        let out = process(&input).unwrap();
        assert_eq!(out.mime, "image/png");
        assert!(!has(&out.bytes, b"secret"));
        assert!(!has(&out.bytes, b"<?php"));
    }

    #[test]
    fn gif_polyglot_loses_its_payload_but_keeps_frames() {
        let mut gif_bytes = Vec::new();
        {
            let mut enc =
                gif::Encoder::new(&mut gif_bytes, 2, 2, &[0, 0, 0, 255, 255, 255]).unwrap();
            enc.set_repeat(gif::Repeat::Infinite).unwrap();
            for i in 0..3u8 {
                let f = gif::Frame {
                    width: 2,
                    height: 2,
                    delay: 10,
                    buffer: std::borrow::Cow::Owned(vec![i % 2, 1, 0, 1]),
                    ..gif::Frame::default()
                };
                enc.write_frame(&f).unwrap();
            }
        }
        // A GIFAR-style polyglot: script appended after the trailer.
        let mut input = gif_bytes.clone();
        input.extend_from_slice(b"<script>alert(1)</script><?php ?>");
        let out = process(&input).unwrap();
        assert_eq!(out.mime, "image/gif");
        assert!(!has(&out.bytes, b"<script"));
        assert!(!has(&out.bytes, b"<?php"));
        let mut opts = gif::DecodeOptions::new();
        opts.set_color_output(gif::ColorOutput::Indexed);
        let mut d = opts.read_info(Cursor::new(&out.bytes)).unwrap();
        let mut frames = 0;
        while d.read_next_frame().unwrap().is_some() {
            frames += 1;
        }
        assert_eq!(frames, 3);
        assert_eq!(d.repeat(), gif::Repeat::Infinite);
    }

    #[test]
    fn webp_metadata_is_dropped() {
        let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(8, 8, Rgb([9, 99, 199])));
        let plain = encode_webp(&img, Some(90.0), 4);
        let chunks = riff_chunks(&plain).unwrap();
        let mut owned: Vec<([u8; 4], Vec<u8>)> =
            chunks.iter().map(|(c, p)| (*c, p.to_vec())).collect();
        owned.push((*b"EXIF", exif_blob(1)));
        owned.push((*b"XMP ", b"<x:xmpmeta>GPS secret</x:xmpmeta>".to_vec()));
        let input = riff_build(&owned);
        let out = process(&input).unwrap();
        assert_eq!(out.mime, "image/webp");
        assert!(!has(&out.bytes, b"EXIF") && !has(&out.bytes, b"secret"));
        assert_eq!((out.width, out.height), (Some(8), Some(8)));
    }

    #[test]
    fn huge_canvas_is_refused() {
        // A PNG header claiming 20000×20000 pixels.
        let img = DynamicImage::ImageRgb8(RgbImage::new(1, 1));
        let mut png = encode_png(&img, None).unwrap();
        png[16..20].copy_from_slice(&20_000u32.to_be_bytes());
        png[20..24].copy_from_slice(&20_000u32.to_be_bytes());
        assert!(matches!(process(&png), Err(Rejected::Invalid(_))));
    }

    #[test]
    fn avif_is_refused_and_pdf_passes_through() {
        let mut avif = vec![0, 0, 0, 0x1C];
        avif.extend_from_slice(b"ftypavif\0\0\0\0avifmif1miaf");
        assert!(matches!(process(&avif), Err(Rejected::Unsupported(_))));
        let pdf = b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF";
        let out = process(pdf).unwrap();
        assert_eq!(out.mime, "application/pdf");
        assert_eq!(out.bytes, pdf);
    }

    #[test]
    fn riff_round_trips() {
        let built = riff_build(&[
            (*b"VP8X", vec![0x2C, 0, 0, 0, 1, 2, 3, 4, 5, 6]),
            (*b"EXIF", vec![1, 2, 3]),
        ]);
        let chunks = riff_chunks(&built).unwrap();
        assert_eq!(chunks.len(), 2);
        assert_eq!(&chunks[1].0, b"EXIF");
        assert_eq!(chunks[1].1, &[1, 2, 3]);
    }

    #[test]
    fn animated_webp_frames_keep_only_image_data() {
        let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(8, 8, Rgb([9, 99, 199])));
        let still = encode_webp(&img, None, 4);
        let (fourcc, bitstream) = riff_chunks(&still)
            .unwrap()
            .into_iter()
            .find(|(c, _)| matches!(c, b"VP8 " | b"VP8L"))
            .unwrap();
        // ANMF: x, y, width-1, height-1, duration (3 bytes each), flags.
        let mut frame = vec![0, 0, 0, 0, 0, 0, 7, 0, 0, 7, 0, 0, 100, 0, 0, 0];
        // The decoder wants the bitstream first; trailing sub-chunks it skips.
        for (c, p) in [
            (fourcc, bitstream.to_vec()),
            (*b"XMP ", b"<x:xmpmeta>GPS secret</x:xmpmeta>".to_vec()),
            (*b"JUNK", b"smuggled payload".to_vec()),
        ] {
            frame.extend_from_slice(&c);
            frame.extend_from_slice(&(p.len() as u32).to_le_bytes());
            frame.extend_from_slice(&p);
            if p.len() % 2 == 1 {
                frame.push(0);
            }
        }
        let cleaned = clean_anmf(&frame).unwrap();
        assert_eq!(&cleaned[..ANMF_HEADER], &frame[..ANMF_HEADER]);
        let subs = chunk_list(&cleaned[ANMF_HEADER..]).unwrap();
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].0, fourcc);
        assert_eq!(subs[0].1, bitstream);
        assert!(clean_anmf(&frame[..10]).is_none(), "short header");
        let mut truncated = frame.clone();
        truncated.truncate(frame.len() - 3);
        assert!(clean_anmf(&truncated).is_none(), "sub-chunk past the end");

        // The whole file: VP8X (animation flag) + ANIM + that frame.
        let mut vp8x = vec![0x02, 0, 0, 0];
        vp8x.extend_from_slice(&[7, 0, 0, 7, 0, 0]);
        let anim = vec![0, 0, 0, 0, 0, 0];
        let input = riff_build(&[(*b"VP8X", vp8x), (*b"ANIM", anim), (*b"ANMF", frame)]);
        let out = process(&input).unwrap();
        assert!(!has(&out.bytes, b"secret") && !has(&out.bytes, b"smuggled"));
        assert!(has(&out.bytes, bitstream));
        assert_eq!((out.width, out.height), (Some(8), Some(8)));
    }
}
