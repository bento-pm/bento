//! Uploaded images made as small as they are drawn, so no client downloads more than it shows.

use std::io::Cursor;

use actix_web::web::Bytes;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{DynamicImage, ImageReader, Limits};
use tokio::sync::Semaphore;

/// A photo or logo is drawn at 28 px: twice that for sharp screens, and some.
pub const PHOTO_SIDE: u32 = 128;
/// A preview is drawn at 40 px, a page capture at 160 by 100: twice the capture for sharp screens.
pub const PREVIEW_SIDE: u32 = 320;

/// A few bytes can claim a huge image: the decoder stops past these, before it allocates.
const DECODE_SIDE: u32 = 8192;
const DECODE_ALLOC: u64 = 128 * 1024 * 1024;
/// So that many uploads at once hold at most this many times `DECODE_ALLOC`.
static DECODING: Semaphore = Semaphore::const_new(4);

/// The image made to fit in `side` px, as a PNG when it has transparency and a JPEG otherwise; `None` when it
/// fits already. An error when its bytes do not decode as one, or it is too big to.
pub async fn shrink(data: Bytes, side: u32) -> Result<Option<(Bytes, &'static str)>, String> {
    let _turn = DECODING.acquire().await.map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || shrink_now(&data, side)).await.map_err(|e| e.to_string())?
}

fn shrink_now(data: &[u8], side: u32) -> Result<Option<(Bytes, &'static str)>, String> {
    let mut reader = ImageReader::new(Cursor::new(data)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(DECODE_SIDE);
    limits.max_image_height = Some(DECODE_SIDE);
    limits.max_alloc = Some(DECODE_ALLOC);
    reader.limits(limits);
    let image = reader.decode().map_err(|e| e.to_string())?;
    if image.width() <= side && image.height() <= side {
        return Ok(None);
    }
    let image = image.thumbnail(side, side);
    let mut out = Vec::new();
    let kind = if image.color().has_alpha() {
        image.write_with_encoder(PngEncoder::new(&mut out)).map_err(|e| e.to_string())?;
        "image/png"
    } else {
        let rgb = DynamicImage::ImageRgb8(image.to_rgb8());
        rgb.write_with_encoder(JpegEncoder::new_with_quality(&mut out, 80)).map_err(|e| e.to_string())?;
        "image/jpeg"
    };
    Ok(Some((out.into(), kind)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Bytes {
        let mut out = Vec::new();
        DynamicImage::new_rgb8(width, height).write_with_encoder(PngEncoder::new(&mut out)).unwrap();
        out.into()
    }

    #[tokio::test]
    async fn an_image_is_shrunk_to_fit_and_a_bomb_is_refused() {
        let (small, kind) = shrink(png(1000, 500), PREVIEW_SIDE).await.unwrap().unwrap();
        assert_eq!(kind, "image/jpeg");
        let back = image::load_from_memory(&small).unwrap();
        assert_eq!((back.width(), back.height()), (320, 160));
        assert!(shrink(png(100, 100), PREVIEW_SIDE).await.unwrap().is_none(), "small enough already");
        assert!(shrink(png(DECODE_SIDE + 1, 1), PREVIEW_SIDE).await.is_err(), "past the limits");
        assert!(shrink(Bytes::from_static(b"\x89PNG\r\n\x1a\n"), PREVIEW_SIDE).await.is_err());
    }
}
