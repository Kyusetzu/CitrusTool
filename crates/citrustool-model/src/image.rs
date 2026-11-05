//! Writing pictures as PNG.

use crate::ModelError;
use crate::render::Image;

fn fail(e: citrustool_texture::TextureError) -> ModelError {
    ModelError::Export(format!("a picture cannot be written: {e}"))
}

/// A PNG file of RGBA pixels (`[u8; 4]`, top row first).
pub fn encode_png(width: usize, height: usize, pixels: &[[u8; 4]]) -> Result<Vec<u8>, ModelError> {
    citrustool_texture::apng::encode_png(width, height, pixels).map_err(fail)
}

/// An animated PNG of `count` pictures of this size, at `per_second` a second, repeating without
/// end. Each is asked for when its turn comes and dropped once packed, so long ones fit in memory.
pub fn encode_apng(
    size: (usize, usize),
    count: usize,
    per_second: u16,
    mut picture: impl FnMut(usize) -> Image,
) -> Result<Vec<u8>, ModelError> {
    citrustool_texture::apng::encode_apng(size, count, per_second, |i| picture(i).pixels)
        .map_err(fail)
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
