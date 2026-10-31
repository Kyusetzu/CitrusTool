//! Audio files to import: WAV through [`crate::wav`] (it keeps the `smpl` loop), FLAC, OGG Vorbis
//! and MP3 through symphonia.

use std::io::Cursor;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::AudioError;
use crate::wav::{self, Audio};

/// The file names an import takes.
pub const EXTENSIONS: [&str; 4] = ["wav", "flac", "ogg", "mp3"];

/// The audio in `bytes`; `extension` is a hint for formats without a clear signature.
pub fn read(bytes: &[u8], extension: Option<&str>) -> Result<Audio, AudioError> {
    if wav::is_wav(bytes) {
        return wav::read(bytes);
    }
    other(bytes, extension)
}

/// FLAC, OGG Vorbis or MP3 (and WAV, which [`read`] handles itself).
fn other(bytes: &[u8], extension: Option<&str>) -> Result<Audio, AudioError> {
    let fail = |e: SymphoniaError| AudioError::Audio(format!("cannot decode the audio: {e}"));
    let mut hint = Hint::new();
    if let Some(e) = extension {
        hint.with_extension(e);
    }
    let source = MediaSourceStream::new(Box::new(Cursor::new(bytes.to_vec())), Default::default());
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            source,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(fail)?;
    let mut format = probed.format;
    let track = format
        .default_track()
        .ok_or_else(|| AudioError::Audio("the file has no audio track".into()))?;
    let id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(fail)?;
    let mut rate = track.codec_params.sample_rate.unwrap_or(0);
    let mut channels: Vec<Vec<f32>> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(SymphoniaError::ResetRequired) => break,
            Err(e) => return Err(fail(e)),
        };
        if packet.track_id() != id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            // a damaged packet is skipped, as players do
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(e) => return Err(fail(e)),
        };
        let spec = *decoded.spec();
        rate = spec.rate;
        let count = spec.channels.count();
        if channels.is_empty() {
            channels = vec![Vec::new(); count];
        }
        let mut buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        buffer.copy_interleaved_ref(decoded);
        for frame in buffer.samples().chunks_exact(count) {
            for (c, &s) in frame.iter().enumerate().take(channels.len()) {
                channels[c].push(s.clamp(-1.0, 1.0));
            }
        }
    }
    if channels.is_empty() || channels[0].is_empty() || rate == 0 {
        return Err(AudioError::Audio("the file holds no audio".into()));
    }
    Ok(Audio {
        rate,
        channels,
        looping: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symphonia_reads_what_the_wav_reader_reads() {
        let tone: Vec<i16> = (0..2000)
            .map(|i| ((i * 37) % 2000 - 1000) as i16 * 20)
            .collect();
        let b = wav::write(22_050, &[tone.clone(), tone], None);
        let ours = read(&b, Some("wav")).unwrap();
        let theirs = other(&b, Some("wav")).unwrap();
        assert_eq!(
            (theirs.rate, theirs.channels.len(), theirs.len()),
            (22_050, 2, 2000)
        );
        assert_eq!(ours.channels, theirs.channels);
    }

    #[test]
    fn something_else_is_an_error() {
        assert!(read(b"this is not audio at all, not even close", Some("mp3")).is_err());
    }
}
