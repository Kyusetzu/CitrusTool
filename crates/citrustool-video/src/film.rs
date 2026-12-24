//! A video as a person sees it: moments, each a picture for one or both screens, for one eye or
//! both, and the sound beside them.

use std::sync::Arc;

use citrustool_audio::moflex::{self, Eyes, Kind, Movie, Stream};

use crate::VideoError;
use crate::mobiclip::{Decoder, Planes};
use crate::picture::Picture;

/// What a video shows on one screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    pub width: usize,
    pub height: usize,
    /// Whether it has a picture for each eye.
    pub two_eyes: bool,
    /// "400 x 240, 29.9 pictures a second, 0:12, 3D, left eye first".
    pub facts: String,
    /// The stream it comes from, and its moments.
    stream: usize,
    moments: usize,
}

/// Which eye's pictures to show, of a video in 3D.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Eye {
    #[default]
    Left,
    Right,
    /// Both, side by side.
    Both,
}

/// What to show of a video: one of its screens, or all, one above the other as on the console.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Look {
    pub screen: Option<usize>,
    pub eye: Eye,
}

/// A video, open for looking at any of its moments.
#[derive(Debug, Clone)]
pub struct Film {
    bytes: Arc<[u8]>,
    movie: Movie,
    screens: Vec<Screen>,
    /// Microseconds from one moment to the next.
    step: f64,
}

/// A video's sound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sound {
    /// Samples a second.
    pub rate: u32,
    pub channels: Vec<Vec<i16>>,
}

/// The pictures of a stream in one moment.
fn eyes(stream: &Stream) -> usize {
    match stream.kind {
        Kind::Video {
            eyes: Eyes::Alternate,
            ..
        } => 2,
        _ => 1,
    }
}

impl Film {
    /// Reads the container; the pictures are decoded as they are asked for.
    pub fn read(bytes: impl Into<Arc<[u8]>>) -> Result<Film, VideoError> {
        let bytes = bytes.into();
        let movie = moflex::read(&bytes)?;
        let mut screens = Vec::new();
        for (i, stream) in movie.streams.iter().enumerate() {
            let Kind::Video {
                codec,
                width,
                height,
                eyes: layout,
                ..
            } = stream.kind
            else {
                continue;
            };
            if stream.frames.is_empty() {
                continue;
            }
            if codec != 0 {
                return Err(VideoError::Unsupported(format!(
                    "pictures in codec {codec}"
                )));
            }
            if let Eyes::Other(n) = layout {
                return Err(VideoError::Unsupported(format!(
                    "3D pictures in layout {n}"
                )));
            }
            let (width, height) = (usize::from(width), usize::from(height));
            // refused here rather than at the first picture
            Decoder::new(width, height)?;
            screens.push(Screen {
                width,
                height,
                two_eyes: layout == Eyes::Alternate,
                facts: stream.facts(),
                stream: i,
                moments: stream.frames.len().div_ceil(eyes(stream)),
            });
        }
        if screens.is_empty() {
            return Err(VideoError::Damaged("no pictures".into()));
        }
        let longest = screens.iter().max_by_key(|s| s.moments).expect("not empty");
        let a_second = movie.streams[longest.stream].pictures_a_second();
        let step = a_second.map_or(33_333.0, |n| (1e6 / n).clamp(1000.0, 1e7));
        Ok(Film {
            bytes,
            movie,
            screens,
            step,
        })
    }

    pub fn screens(&self) -> &[Screen] {
        &self.screens
    }

    /// Whether any screen has a picture for each eye.
    pub fn two_eyes(&self) -> bool {
        self.screens.iter().any(|s| s.two_eyes)
    }

    /// How many moments it has.
    pub fn moments(&self) -> usize {
        self.screens.iter().map(|s| s.moments).max().unwrap_or(0)
    }

    /// Microseconds from one moment to the next.
    pub fn step(&self) -> f64 {
        self.step
    }

    /// The moment shown `seconds` from the start, or the last one.
    pub fn moment_at(&self, seconds: f64) -> usize {
        // a hair later, so that a moment's own time finds it
        let at = (seconds * 1e6 / self.step + 1e-3).max(0.0) as usize;
        at.min(self.moments().saturating_sub(1))
    }

    /// When a moment is shown, in seconds from the start.
    pub fn seconds(&self, moment: usize) -> f64 {
        moment as f64 * self.step / 1e6
    }

    /// How long it lasts, in seconds.
    pub fn length(&self) -> f64 {
        self.seconds(self.moments())
    }

    /// How wide and high its pictures are.
    pub fn size(&self, look: Look) -> (usize, usize) {
        let sizes = self.chosen(look).map(|(_, s)| {
            let wide = s.two_eyes && look.eye == Eye::Both;
            (if wide { 2 * s.width } else { s.width }, s.height)
        });
        sizes.fold((0, 0), |(w, h), s| (w.max(s.0), h + s.1))
    }

    /// The screens `look` shows, from the top.
    fn chosen(&self, look: Look) -> impl Iterator<Item = (usize, &Screen)> {
        let one = look.screen.map(|i| i.min(self.screens.len() - 1));
        (self.screens.iter().enumerate()).filter(move |(i, _)| one.is_none_or(|o| o == *i))
    }

    /// Whether it has sound.
    pub fn has_sound(&self) -> bool {
        self.movie.sounds().any(|s| !s.frames.is_empty())
    }

    /// Its sound, if it has any.
    pub fn sound(&self) -> Result<Option<Sound>, VideoError> {
        let Some(sound) = self.movie.sounds().find(|s| !s.frames.is_empty()) else {
            return Ok(None);
        };
        let Kind::Sound { rate, .. } = sound.kind else {
            return Ok(None);
        };
        let channels = self.movie.decode(&self.bytes, sound)?;
        Ok(Some(Sound { rate, channels }))
    }
}

/// Where a screen's decoder stands.
struct Reel {
    decoder: Decoder,
    /// The picture of the stream it decodes next.
    next: usize,
    /// The moment it shows.
    shown: Option<(usize, [Option<Arc<Planes>>; 2])>,
    /// Pictures that cannot be decoded, up to the next key picture, and why.
    broken: Option<(std::ops::Range<usize>, String)>,
}

/// Shows a film's moments, quickest one after the other.
pub struct Projector {
    film: Arc<Film>,
    reels: Vec<Reel>,
}

impl Projector {
    pub fn new(film: Arc<Film>) -> Projector {
        let reels = film.screens.iter().map(|s| Reel {
            decoder: Decoder::new(s.width, s.height).expect("its size was looked at"),
            next: 0,
            shown: None,
            broken: None,
        });
        Projector {
            reels: reels.collect(),
            film: film.clone(),
        }
    }

    pub fn film(&self) -> &Arc<Film> {
        &self.film
    }

    /// The picture of a moment. A screen that ends before the others keeps its last one.
    pub fn picture(&mut self, moment: usize, look: Look) -> Result<Picture, VideoError> {
        let film = self.film.clone();
        let (width, height) = film.size(look);
        let mut out = Picture::black(width, height);
        let mut top = 0;
        for (i, screen) in film.chosen(look) {
            let [left, right] = self.reels[i].at(&film, screen, moment)?;
            let both = [left.clone(), right.clone().or(left.clone())];
            let shown = match look.eye {
                _ if !screen.two_eyes => &both[..1],
                Eye::Left => &both[..1],
                Eye::Right => &both[1..],
                Eye::Both => &both[..],
            };
            let from = (width - shown.len() * screen.width) / 2;
            for (n, planes) in shown.iter().flatten().enumerate() {
                out.draw(planes, from + n * screen.width, top);
            }
            top += screen.height;
        }
        Ok(out)
    }
}

impl Reel {
    fn at(
        &mut self,
        film: &Film,
        screen: &Screen,
        moment: usize,
    ) -> Result<&[Option<Arc<Planes>>; 2], VideoError> {
        let moment = moment.min(screen.moments - 1);
        if self.shown.as_ref().is_none_or(|(m, _)| *m != moment) {
            self.shown = None;
            let planes = self.decode(film, screen, moment)?;
            self.shown = Some((moment, planes));
        }
        Ok(&self.shown.as_ref().expect("just set").1)
    }

    fn decode(
        &mut self,
        film: &Film,
        screen: &Screen,
        moment: usize,
    ) -> Result<[Option<Arc<Planes>>; 2], VideoError> {
        let stream = &film.movie.streams[screen.stream];
        let eyes = eyes(stream);
        let from = moment * eyes;
        let to = (from + eyes).min(stream.frames.len());
        // go on from where the decoder is, unless a key picture is nearer
        let key = stream.frames[..=from].iter().rposition(|f| f.key);
        let key = key.unwrap_or(0);
        if self.next > from || self.next < key {
            self.decoder.restart();
            self.next = key;
        }
        let mut out = [None, None];
        for i in self.next..to {
            if let Some((range, why)) = &self.broken
                && range.contains(&i)
            {
                return Err(VideoError::Damaged(why.clone()));
            }
            let bytes = film.movie.frame(&film.bytes, &stream.frames[i]);
            match self.decoder.picture(&bytes) {
                Ok(p) if i >= from => out[i - from] = Some(p),
                Ok(_) => {}
                Err(e) => {
                    // all that build on it are lost too
                    let next = stream.frames[i + 1..].iter().position(|f| f.key);
                    let end = next.map_or(stream.frames.len(), |n| i + 1 + n);
                    let why = match &e {
                        VideoError::Damaged(why) => format!("picture {}: {why}", i + 1),
                        other => other.to_string(),
                    };
                    self.broken = Some((i..end, why.clone()));
                    self.next = usize::MAX;
                    return Err(match e {
                        VideoError::Damaged(_) => VideoError::Damaged(why),
                        other => other,
                    });
                }
            }
            self.next = i + 1;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{colour, film_bytes, key_picture, same_picture};
    use citrustool_audio::testing::moflex_of;

    fn open(bytes: Vec<u8>) -> Projector {
        Projector::new(Arc::new(Film::read(bytes).unwrap()))
    }

    #[test]
    fn a_film_shows_any_moment_for_either_eye() {
        let mut p = open(film_bytes(true, true));
        let film = p.film().clone();
        assert_eq!((film.moments(), film.screens().len()), (10, 1));
        assert!(film.two_eyes() && film.has_sound());
        assert!(film.screens()[0].facts.starts_with("64 x 48, 29.9"));
        assert!((film.length() - 0.334).abs() < 1e-3);
        for n in 0..10 {
            assert_eq!(film.moment_at(film.seconds(n)), n);
        }
        assert_eq!((film.moment_at(-1.0), film.moment_at(1e9)), (0, 9));
        // there and back
        for n in [0, 3, 4, 9, 2, 2, 5] {
            let look = |eye| Look { screen: None, eye };
            let left = p.picture(n, look(Eye::Left)).unwrap();
            assert_eq!((left.width, left.height), (64, 48));
            assert_eq!(left.planes[0][0], colour(n, 0, false)[0]);
            assert_eq!(left.planes[1][0], 128);
            let right = p.picture(n, look(Eye::Right)).unwrap();
            assert_eq!(right.planes[1][0], 90);
            let both = p.picture(n, look(Eye::Both)).unwrap();
            assert_eq!((both.width, both.height), (128, 48));
            assert_eq!((both.planes[1][0], both.planes[1][32]), (128, 90));
        }
        let sound = film.sound().unwrap().unwrap();
        assert_eq!((sound.rate, sound.channels.len()), (32_728, 2));
        assert_eq!(sound.channels[0].len(), 10_240);
    }

    #[test]
    fn a_damaged_picture_is_told_and_the_next_key_picture_shows() {
        let red = key_picture(2, &[[81, 90, 240]; 2]);
        let grey = key_picture(2, &[[100, 128, 128]; 2]);
        let list = [
            red,
            same_picture(2),
            vec![0; 4],
            same_picture(2),
            grey,
            same_picture(2),
        ];
        let mut p = open(moflex_of((32, 16), false, &list, None));
        let mut at = |n| p.picture(n, Look::default()).map(|p| p.planes[0][0]);
        assert_eq!(at(1).unwrap(), 81);
        for n in [2, 3] {
            let err = at(n).unwrap_err().to_string();
            assert!(err.starts_with("video: picture 3: "), "{err}");
        }
        assert_eq!(at(5).unwrap(), 100);
        assert!(at(3).is_err());
        assert_eq!(at(0).unwrap(), 81);
    }

    #[test]
    fn what_is_no_film_says_so() {
        let odd = moflex_of((40, 48), false, &[vec![0; 40]], None);
        let err = Film::read(odd).unwrap_err().to_string();
        assert_eq!(err, "pictures of 40 x 48 are not supported");
        assert!(Film::read(vec![0; 100]).is_err());
    }
}
