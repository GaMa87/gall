//! Decodes the offered raster on the sender and re-encodes a bounded PNG.

use std::{
    io::{self, Cursor},
    path::Path,
};

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

pub(super) const MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
pub(super) const MAX_PNG_BYTES: u32 = 640 * 1024;
const MAX_PIXELS: u64 = 16_777_216;
const THUMBNAIL_EDGE: u32 = 384;

pub(super) fn supports_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(ImageFormat::from_extension)
        .is_some_and(supported_format)
}

pub(super) fn make_png(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    if !reader.format().is_some_and(supported_format) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported preview image",
        ));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(image_error)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PIXELS
        || decoder.total_bytes() > 128 * 1024 * 1024
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Preview image exceeds the dimension limit",
        ));
    }
    let orientation = decoder.orientation().map_err(image_error)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(image_error)?;
    image.apply_orientation(orientation);
    let thumbnail = if image.width() > THUMBNAIL_EDGE || image.height() > THUMBNAIL_EDGE {
        image.thumbnail(THUMBNAIL_EDGE, THUMBNAIL_EDGE)
    } else {
        image
    };
    let mut output = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(thumbnail.into_rgba8())
        .write_to(&mut output, ImageFormat::Png)
        .map_err(image_error)?;
    let png = output.into_inner();
    if png.len() > MAX_PNG_BYTES as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Generated thumbnail exceeds the size limit",
        ));
    }
    Ok(png)
}

pub(super) fn validate_png(bytes: &[u8]) -> io::Result<()> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid Drop Portal thumbnail PNG",
        )
    };
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(invalid());
    }
    let size = imagesize::blob_size(bytes).map_err(|_| invalid())?;
    if size.width == 0
        || size.height == 0
        || size.width > THUMBNAIL_EDGE as usize
        || size.height > THUMBNAIL_EDGE as usize
    {
        return Err(invalid());
    }
    Ok(())
}

fn supported_format(format: ImageFormat) -> bool {
    matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::Gif
            | ImageFormat::WebP
            | ImageFormat::Bmp
    )
}

fn image_error(error: image::ImageError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reencodes_a_large_raster_to_a_bounded_png() -> io::Result<()> {
        let mut source = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(768, 384)
            .write_to(&mut source, ImageFormat::Png)
            .map_err(image_error)?;
        let output = make_png(source.get_ref())?;
        let decoded = image::load_from_memory(&output).map_err(image_error)?;
        assert_eq!((decoded.width(), decoded.height()), (384, 192));
        assert!(make_png(b"<svg xmlns='http://www.w3.org/2000/svg'/>").is_err());
        Ok(())
    }
}
