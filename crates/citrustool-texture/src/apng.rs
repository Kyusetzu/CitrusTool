//! Animated PNG files, for layouts and models alike.

use crate::TextureError;

fn fail(e: png::EncodingError) -> TextureError {
    TextureError::format("PNG", format!("it cannot be written: {e}"))
}

/// A PNG file of RGBA pixels, top row first.
pub fn encode_png(
    width: usize,
    height: usize,
    pixels: &[[u8; 4]],
) -> Result<Vec<u8>, TextureError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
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
    mut picture: impl FnMut(usize) -> Vec<[u8; 4]>,
) -> Result<Vec<u8>, TextureError> {
    if count == 0 {
        return Err(TextureError::format("PNG", "no picture to write"));
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_animated(count as u32, 0).map_err(fail)?;
    encoder.set_frame_delay(1, per_second).map_err(fail)?;
    let mut writer = encoder.write_header().map_err(fail)?;
    for i in 0..count {
        let raw: Vec<u8> = picture(i).iter().flatten().copied().collect();
        writer.write_image_data(&raw).map_err(fail)?;
    }
    writer.finish().map_err(fail)?;
    Ok(out)
}
