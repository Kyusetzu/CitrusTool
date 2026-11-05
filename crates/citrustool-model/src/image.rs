//! Writing pictures as PNG.

use crate::ModelError;
use crate::render::Image;

/// A PNG file of RGBA pixels (`[u8; 4]`, top row first).
pub fn encode_png(width: usize, height: usize, pixels: &[[u8; 4]]) -> Result<Vec<u8>, ModelError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let fail = |e: png::EncodingError| ModelError::Export(format!("a PNG cannot be written: {e}"));
    let mut writer = encoder.write_header().map_err(fail)?;
    let raw: Vec<u8> = pixels.iter().flatten().copied().collect();
    writer.write_image_data(&raw).map_err(fail)?;
    writer.finish().map_err(fail)?;
    Ok(out)
}

/// An animated PNG of pictures of one size, at `per_second` a second, repeating without end.
pub fn encode_apng(images: &[Image], per_second: u16) -> Result<Vec<u8>, ModelError> {
    let first = images
        .first()
        .ok_or_else(|| ModelError::Export("no picture to write".into()))?;
    let fail = |e: png::EncodingError| ModelError::Export(format!("a PNG cannot be written: {e}"));
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, first.width as u32, first.height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_animated(images.len() as u32, 0).map_err(fail)?;
    encoder.set_frame_delay(1, per_second).map_err(fail)?;
    let mut writer = encoder.write_header().map_err(fail)?;
    for image in images {
        let raw: Vec<u8> = image.pixels.iter().flatten().copied().collect();
        writer.write_image_data(&raw).map_err(fail)?;
    }
    writer.finish().map_err(fail)?;
    Ok(out)
}

impl Image {
    /// The picture as a PNG file.
    pub fn png(&self) -> Result<Vec<u8>, ModelError> {
        encode_png(self.width, self.height, &self.pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_animated_png_holds_its_frames() {
        let image = |v: u8| Image {
            width: 2,
            height: 1,
            pixels: vec![[v; 4]; 2],
        };
        let bytes = encode_apng(&[image(1), image(2), image(3)], 30).unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let reader = decoder.read_info().unwrap();
        let info = reader.info();
        assert_eq!(info.animation_control().unwrap().num_frames, 3);
        assert!(encode_apng(&[], 30).is_err());
    }
}
