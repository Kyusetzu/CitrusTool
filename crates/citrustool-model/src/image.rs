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

impl Image {
    /// The picture as a PNG file.
    pub fn png(&self) -> Result<Vec<u8>, ModelError> {
        encode_png(self.width, self.height, &self.pixels)
    }
}
