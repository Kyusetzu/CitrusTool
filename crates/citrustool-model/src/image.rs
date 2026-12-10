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

/// The most pictures one animated PNG or folder of PNG files takes: the frames one exported
/// clip may have.
pub const MAX_PICTURES: usize = 65536;

/// How many pictures an animation of `frames` frames is drawn as: one a frame, at least one,
/// and at most [`MAX_PICTURES`].
pub fn picture_frames(frames: f32) -> Result<usize, ModelError> {
    if frames.is_nan() || frames > MAX_PICTURES as f32 {
        return Err(ModelError::Export(format!(
            "the animation has {frames} frames; a picture export takes 65,536 at most"
        )));
    }
    Ok(frames.ceil().max(1.0) as usize)
}

/// An animated PNG of `count` pictures of this size, at `per_second` a second, repeating without
/// end. Each is asked for when its turn comes and dropped once packed, so long ones fit in memory.
pub fn encode_apng(
    size: (usize, usize),
    count: usize,
    per_second: u16,
    mut picture: impl FnMut(usize) -> Image,
) -> Result<Vec<u8>, ModelError> {
    if count > MAX_PICTURES {
        return Err(ModelError::Export(format!(
            "{count} pictures; an animated PNG takes 65,536 at most"
        )));
    }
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

    #[test]
    fn pictures_of_more_than_65536_frames_are_refused() {
        assert_eq!(picture_frames(30.0).unwrap(), 30);
        assert_eq!(picture_frames(0.0).unwrap(), 1);
        assert_eq!(picture_frames(65536.0).unwrap(), 65536);
        for frames in [65536.5, 1e6, f32::NAN, f32::INFINITY] {
            assert!(picture_frames(frames).is_err(), "{frames}");
        }
        // the encoder refuses as well, before it draws one picture
        let mut drawn = 0;
        let r = encode_apng((2, 1), MAX_PICTURES + 1, 30, |_| {
            drawn += 1;
            Image {
                width: 2,
                height: 1,
                pixels: vec![[0; 4]; 2],
            }
        });
        assert!(r.is_err());
        assert_eq!(drawn, 0);
    }
}
