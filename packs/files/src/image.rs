//! Encode a fresh, metadata-free PNG after decoding the local file.
use base64::prelude::*;
use rmt_image::{BAD_IMAGE, IMAGE_SIZE, MAX_IMAGE};
use rmt_local_path::check;
use serde_json::{Value, json};
use std::{io::Cursor, path::Path, sync::atomic::AtomicBool};

pub(super) fn view_image(path: &Path, cancelled: &AtomicBool) -> Result<Value, String> {
    let pixels = rmt_image::load(path, cancelled)?;
    // Start a fresh PNG from pixel samples only. A fixed slice bounds output
    // even when a small JPEG expands substantially after conversion.
    let mut output = vec![0; MAX_IMAGE];
    let mut cursor = Cursor::new(output.as_mut_slice());
    let mut encoder = png::Encoder::new(&mut cursor, pixels.width, pixels.height);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_color(pixels.color);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|_| BAD_IMAGE)?;
    writer
        .write_image_data(&pixels.data)
        .map_err(|_| IMAGE_SIZE)?;
    writer.finish().map_err(|_| IMAGE_SIZE)?;
    let size = cursor.position() as usize;
    check(cancelled)?;
    let image = format!(
        "data:image/png;base64,{}",
        BASE64_STANDARD.encode(&output[..size])
    );
    Ok(json!({"image":image,"width":pixels.width,"height":pixels.height}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{call, isolated};
    use rmt_image::{MAX_SIDE, decode_png, image_dimensions};
    use std::fs;
    fn sample_png(width: u32) -> Vec<u8> {
        let mut data = Vec::new();
        let mut encoder = png::Encoder::new(&mut data, width, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .add_text_chunk("Author".into(), "private-metadata".into())
            .unwrap();
        let mut writer = encoder.write_header().unwrap();
        let mut pixels = [10, 20, 30, 0].repeat(width as usize);
        pixels[3] = 255;
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();
        data
    }

    fn image_bytes(value: &Value) -> Vec<u8> {
        let uri = value["image"].as_str().unwrap();
        BASE64_STANDARD
            .decode(uri.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap()
    }

    #[test]
    fn image_is_cancellable_and_reencodes_only_visible_samples() {
        isolated(|root| {
            let path = root.join("sample.PNG");
            let view = || call("view_image", json!({"path":path}));
            assert_eq!(
                crate::execute(
                    "view_image",
                    &json!({"path":path}).to_string(),
                    &AtomicBool::new(true)
                )
                .unwrap_err(),
                "已取消"
            );
            let original = sample_png(2);
            fs::write(&path, &original).unwrap();
            let result = view().unwrap();
            assert_eq!(result["width"], 2);
            assert_eq!(result["height"], 1);
            assert_eq!(result.as_object().unwrap().len(), 3);
            let bytes = image_bytes(&result);
            assert!(!bytes.windows(4).any(|w| w == b"tEXt"));
            let decoded = decode_png(&bytes, &AtomicBool::new(false)).unwrap();
            assert_eq!(decoded.data, [10, 20, 30, 255, 0, 0, 0, 0]);
            assert_eq!(fs::read(&path).unwrap(), original);
            fs::hard_link(&path, root.join("other.png")).unwrap();
            assert!(view().is_err());
        });
    }

    #[test]
    fn invalid_images_and_both_size_limits_are_rejected() {
        isolated(|root| {
            let path = root.join("sample.png");
            let view = || call("view_image", json!({"path":path}));
            for name in ["other.svg", "test.txt", "credentials.jpg"] {
                assert!(call("view_image", json!({"path":root.join(name)})).is_err());
            }
            fs::write(&path, b"not a png").unwrap();
            assert_eq!(view().unwrap_err(), BAD_IMAGE);
            let mut incomplete = sample_png(1);
            incomplete.truncate(incomplete.len() - 12);
            fs::write(&path, incomplete).unwrap();
            assert!(view().is_err());
            fs::write(&path, sample_png(MAX_SIDE as u32 + 1)).unwrap();
            assert_eq!(view().unwrap_err(), IMAGE_SIZE);
            assert!(image_dimensions(3100, 3100).is_err());
            fs::write(&path, vec![0; MAX_IMAGE + 1]).unwrap();
            assert_eq!(view().unwrap_err(), IMAGE_SIZE);
        });
    }

    #[test]
    fn baseline_jpeg_is_decoded_and_returned_as_png() {
        isolated(|root| {
            // A single gray pixel encoded as one all-zero baseline JPEG block.
            let mut jpeg = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
            jpeg.extend([1; 64]);
            jpeg.extend([0xff, 0xc0, 0, 11, 8, 0, 1, 0, 1, 1, 1, 0x11, 0]);
            jpeg.extend([0xff, 0xc4, 0, 38]);
            for table in [0, 0x10] {
                jpeg.extend([table, 1]);
                jpeg.extend([0; 16]);
            }
            jpeg.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0, 0x3f, 0xff, 0xd9]);
            let path = root.join("gray.jpg");
            let view = || call("view_image", json!({"path":path}));
            fs::write(&path, &jpeg).unwrap();
            let decoded =
                decode_png(&image_bytes(&view().unwrap()), &AtomicBool::new(false)).unwrap();
            assert_eq!((decoded.width, decoded.height), (1, 1));
            assert!(decoded.data.iter().all(|&x| x == 128));
            jpeg.pop();
            fs::write(&path, jpeg).unwrap();
            assert!(view().is_err());
            fs::write(&path, sample_png(1)).unwrap();
            assert!(view().is_err());
        });
    }
}
