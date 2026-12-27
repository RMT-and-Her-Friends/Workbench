//! Decode static images for the file viewer and local recognition.
use rmt_local_path::{ACCESS, check, identity, open_path};
use std::{
    io::{Cursor, Read},
    path::Path,
    sync::atomic::AtomicBool,
};

pub const MAX_IMAGE: usize = 3 * 1024 * 1024;
pub const MAX_SIDE: usize = 4096;
pub const MAX_PIXELS: usize = 9_000_000;
pub const BAD_IMAGE: &str = "仅支持完整、静态的 PNG 或 JPEG 图片。";
pub const IMAGE_SIZE: &str =
    "原文件和转换后的 PNG 均不能超过 3 MiB，单边最多 4096 像素，总计最多 900 万像素。";

enum ImageFormat {
    Png,
    Jpeg,
}

pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub color: png::ColorType,
    pub data: Vec<u8>,
}

pub fn image_dimensions(width: usize, height: usize) -> Result<(), String> {
    if !(1..=MAX_SIDE).contains(&width)
        || !(1..=MAX_SIDE).contains(&height)
        || width * height > MAX_PIXELS
    {
        return Err(IMAGE_SIZE.into());
    }
    Ok(())
}

pub fn decode_png(bytes: &[u8], cancelled: &AtomicBool) -> Result<Pixels, String> {
    let limits = png::Limits {
        bytes: 16 * 1024 * 1024,
    };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(bytes), limits);
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let info = decoder.read_header_info().map_err(|_| BAD_IMAGE)?;
    image_dimensions(info.width as usize, info.height as usize)?;
    let mut reader = decoder.read_info().map_err(|_| BAD_IMAGE)?;
    if reader.info().animation_control.is_some() || reader.info().frame_control.is_some() {
        return Err(BAD_IMAGE.into());
    }
    let size = reader
        .output_buffer_size()
        .filter(|&n| n <= 4 * MAX_PIXELS)
        .ok_or(IMAGE_SIZE)?;
    check(cancelled)?;
    let mut data = vec![0; size];
    let frame = reader.next_frame(&mut data).map_err(|_| BAD_IMAGE)?;
    reader.finish().map_err(|_| BAD_IMAGE)?;
    if frame.bit_depth != png::BitDepth::Eight
        || frame.color_type == png::ColorType::Indexed
        || frame.buffer_size() != data.len()
    {
        return Err(BAD_IMAGE.into());
    }
    // Transparent samples can contain invisible color values. Do not transmit
    // those channels alongside the visible image.
    if matches!(
        frame.color_type,
        png::ColorType::Rgba | png::ColorType::GrayscaleAlpha
    ) {
        for pixel in data.chunks_exact_mut(frame.color_type.samples()) {
            if pixel.last() == Some(&0) {
                pixel.fill(0);
            }
        }
    }
    Ok(Pixels {
        width: frame.width,
        height: frame.height,
        color: frame.color_type,
        data,
    })
}

fn decode_jpeg(bytes: &[u8], cancelled: &AtomicBool) -> Result<Pixels, String> {
    use zune_jpeg::{
        JpegDecoder,
        zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
    };
    if !bytes.starts_with(&[0xff, 0xd8]) || !bytes.ends_with(&[0xff, 0xd9]) {
        return Err(BAD_IMAGE.into());
    }
    let options = DecoderOptions::default()
        .set_max_width(MAX_SIDE)
        .set_max_height(MAX_SIDE)
        .set_strict_mode(true)
        .jpeg_set_max_scans(64)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().map_err(|_| BAD_IMAGE)?;
    let (width, height) = decoder.dimensions().ok_or(BAD_IMAGE)?;
    image_dimensions(width, height)?;
    check(cancelled)?;
    let data = decoder.decode().map_err(|_| BAD_IMAGE)?;
    let color = match decoder.output_colorspace() {
        Some(ColorSpace::RGB) => png::ColorType::Rgb,
        Some(ColorSpace::Luma) => png::ColorType::Grayscale,
        _ => return Err(BAD_IMAGE.into()),
    };
    if data.len() != width * height * color.samples() {
        return Err(BAD_IMAGE.into());
    }
    Ok(Pixels {
        width: width as u32,
        height: height as u32,
        color,
        data,
    })
}

pub fn load(path: &Path, cancelled: &AtomicBool) -> Result<Pixels, String> {
    let extension = path.extension().and_then(|s| s.to_str()).ok_or(BAD_IMAGE)?;
    let format = match extension.to_ascii_lowercase().as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        _ => return Err(BAD_IMAGE.into()),
    };
    let handles = open_path(path, false, cancelled)?;
    let file = handles.last().ok_or(ACCESS)?;
    identity(file)?; // Reject additional hard links just as for text files.
    let len = file.metadata().map_err(|_| ACCESS)?.len();
    if len > MAX_IMAGE as u64 {
        return Err(IMAGE_SIZE.into());
    }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take((MAX_IMAGE + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| ACCESS)?;
    if bytes.len() > MAX_IMAGE {
        return Err(IMAGE_SIZE.into());
    }
    check(cancelled)?;
    let pixels = match format {
        ImageFormat::Png => decode_png(&bytes, cancelled)?,
        ImageFormat::Jpeg => decode_jpeg(&bytes, cancelled)?,
    };
    check(cancelled)?;
    Ok(pixels)
}

impl Pixels {
    /// Serialize decoded samples only, without metadata or private chunks.
    pub fn clean_png(&self, cancelled: &AtomicBool) -> Result<Vec<u8>, String> {
        // Start a fresh PNG from pixel samples only. A fixed slice bounds output
        // even when a small JPEG expands substantially after conversion.
        let mut output = vec![0; MAX_IMAGE];
        let mut cursor = Cursor::new(output.as_mut_slice());
        let mut encoder = png::Encoder::new(&mut cursor, self.width, self.height);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_color(self.color);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|_| BAD_IMAGE)?;
        writer
            .write_image_data(&self.data)
            .map_err(|_| IMAGE_SIZE)?;
        writer.finish().map_err(|_| IMAGE_SIZE)?;
        let size = cursor.position() as usize;
        check(cancelled)?;
        output.truncate(size);
        Ok(output)
    }

    pub fn into_rgba(self) -> Vec<u8> {
        if self.color == png::ColorType::Rgba {
            return self.data;
        }
        let mut out = Vec::with_capacity(self.width as usize * self.height as usize * 4);
        for p in self.data.chunks_exact(self.color.samples()) {
            let rgba = match *p {
                [y] => [y, y, y, 255],
                [y, a] => [y, y, y, a],
                [r, g, b] => [r, g, b, 255],
                _ => unreachable!("decoder normalizes palette images"),
            };
            out.extend_from_slice(&rgba);
        }
        out
    }
}
