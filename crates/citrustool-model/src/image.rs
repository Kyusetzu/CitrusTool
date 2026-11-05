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

/// An animated PNG of `count` pictures of this size, at `per_second` a second, repeating without
/// end. Each is asked for when its turn comes and dropped once packed, so long ones fit in memory.
pub fn encode_apng(
    (width, height): (usize, usize),
    count: usize,
    per_second: u16,
    mut picture: impl FnMut(usize) -> Image,
) -> Result<Vec<u8>, ModelError> {
    if count == 0 {
        return Err(ModelError::Export("no picture to write".into()));
    }
    let fail = |e: png::EncodingError| ModelError::Export(format!("a PNG cannot be written: {e}"));
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_animated(count as u32, 0).map_err(fail)?;
    encoder.set_frame_delay(1, per_second).map_err(fail)?;
    let mut writer = encoder.write_header().map_err(fail)?;
    for i in 0..count {
        let raw: Vec<u8> = picture(i).pixels.iter().flatten().copied().collect();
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
        let bytes = encode_apng((2, 1), 3, 30, |i| image(i as u8)).unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let reader = decoder.read_info().unwrap();
        let info = reader.info();
        assert_eq!(info.animation_control().unwrap().num_frames, 3);
        assert!(encode_apng((2, 1), 0, 30, |i| image(i as u8)).is_err());
    }
}
