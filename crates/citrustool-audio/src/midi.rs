//! A sequence as a standard MIDI file: its tracks are run as the sound engine runs them, calls
//! and loops unrolled, once through to the point where a song starts over, which markers name
//! ("loopStart", "loopEnd").
//!
//! What a game decides while it plays has no place in a MIDI file: a value picked at random is
//! the middle of its range, and variables start unset unless [`Setup::set`] sets them; a song
//! that plays nothing that way is written as it plays for the value that gives it the most notes.
//! [`Song::notes`] says where that, or a command MIDI has nothing for, may change how it sounds.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::AudioError;
use crate::seq::{Sequence, Value};

/// The tracks of a sequence.
const TRACKS: usize = 16;
/// What one sequence may come to: commands run, events written, ticks.
const MAX_STEPS: usize = 1 << 22;
const MAX_EVENTS: usize = 1 << 20;
const MAX_TICKS: u64 = 1 << 27;
/// How deep calls and loops nest in the engine.
const MAX_DEPTH: usize = 10;
/// How often a jump may lead back with variables that differ each time before it counts as the
/// song's loop.
const MAX_TURNS: usize = 256;
/// The most values tried for a song that plays nothing with its variables unset.
const MAX_VALUES: usize = 16;
/// The variables a track knows: 32 of the whole player and 16 of its own.
const VARIABLES: usize = 48;
/// What a variable holds that nothing has set.
const UNSET: i16 = -1;
/// How long a note is held that only the game would stop, in seconds.
const HELD: f64 = 10.0;
/// A note held longer than this goes on as far as a round is concerned, in seconds.
const LONG: f64 = 60.0;
/// The longest a song is played, in seconds.
pub(crate) const MOST: f64 = 15.0 * 60.0;
/// How the remark on notes held for that long goes on.
pub(crate) const GOES_ON: &str = "until the game stops it";
/// The fewest ticks a round has to be heard as one: at any tempo more than a frame of the engine.
const SHORT: u64 = 48;
/// Tracks whose rounds are not as long as each other's go round together after this many of the
/// longest at most, else that one counts.
const MAX_JOINED: u64 = 8;
/// The channel most players keep for drums.
const DRUMS: u8 = 9;
/// MIDI banks for each of a sound's (up to four) banks: programs go on in the next one after 127.
const BANKS_EACH: u32 = 32;

/// The MIDI bank and program of `program` in a sound's bank number `slot`.
pub fn place(slot: u8, program: u32) -> (u8, u8) {
    let bank = u32::from(slot) * BANKS_EACH + program / 128;
    (bank.min(127) as u8, (program % 128) as u8)
}

/// A sequence that ran: written as MIDI, or as what its tracks did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Song<T = Vec<u8>> {
    pub bytes: T,
    pub notes: Vec<String>,
    /// How many notes it plays.
    pub played: usize,
    /// The variables it compared before anything set them, and what with.
    asked: BTreeMap<u8, BTreeSet<i16>>,
}

/// What a track does to the voices that play it, its values worked out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// It starts: with everything as at first, or, where it runs already, with all it was set to.
    Start,
    /// It ends.
    End,
    Note {
        /// With the transposition, and as far off the keys as that leads.
        key: i32,
        velocity: u8,
        /// In ticks; 0 or less until its wave ends.
        length: i32,
        /// Whether it takes over the voice of the note before.
        tie: bool,
    },
    /// Any other command that has to do with the sound: its opcode, its value, and over how many
    /// ticks it gets there.
    Set { code: u16, value: i32, over: i32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Act {
    pub tick: u64,
    pub track: u8,
    pub what: What,
}

/// All that the tracks of a sequence did, in its order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Run {
    pub acts: Vec<Act>,
    /// The tick the song ends at.
    pub end: u64,
    /// The ticks it goes round between. What it does a second time is there too.
    pub looped: Option<(u64, u64)>,
}

/// How long a note lasts that no command ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wave {
    /// As long as its wave plays, in seconds.
    Ends(f64),
    /// Its wave goes round: until the game stops it.
    GoesOn,
    /// Nothing sounds: no instrument has the note.
    Nothing,
    Unknown,
}

pub type Lasts<'a> = &'a dyn Fn(Played) -> Wave;

/// What a sequence is played with.
pub struct Setup<'a> {
    /// What the song is called.
    pub name: &'a str,
    pub lasts: Lasts<'a>,
    /// The variables the game sets before it plays: number, value.
    pub set: &'a [(u8, i16)],
}

/// What a note plays with, for the ones that last as long as their wave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Played {
    /// Which of the sound's banks.
    pub slot: u8,
    pub program: u32,
    pub key: u8,
    pub velocity: u8,
}

/// The settings of a track that can move over time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Dial {
    Volume,
    Expression,
    Pan,
    InitialPan,
    Bend,
    BendRange,
    Depth,
    Range,
    Kind,
    LowPass,
    SendA,
    SendB,
    Portamento,
    PortamentoTime,
    Damper,
    // the whole song's
    Tempo,
    Quarter,
    Master,
}

impl Dial {
    /// The dial a command turns, and what it stands at before.
    fn of(code: u16) -> Option<Dial> {
        Some(match code {
            0xC1 => Dial::Volume,
            0xD5 => Dial::Expression,
            0xC0 => Dial::Pan,
            0xDC => Dial::InitialPan,
            0xC4 => Dial::Bend,
            0xC5 => Dial::BendRange,
            0xCA => Dial::Depth,
            0xCD => Dial::Range,
            0xCC => Dial::Kind,
            0xD8 => Dial::LowPass,
            0xD9 => Dial::SendA,
            0xDA => Dial::SendB,
            0xCE => Dial::Portamento,
            0xCF => Dial::PortamentoTime,
            0xDF => Dial::Damper,
            0xE1 => Dial::Tempo,
            0xB0 => Dial::Quarter,
            0xC2 => Dial::Master,
            _ => return None,
        })
    }

    fn start(self) -> i32 {
        match self {
            Dial::Volume | Dial::Expression | Dial::Master => 127,
            Dial::Pan | Dial::InitialPan | Dial::LowPass => 64,
            Dial::BendRange => 2,
            Dial::Range => 1,
            Dial::Tempo => 120,
            Dial::Quarter => 48,
            _ => 0,
        }
    }

    /// The dial that stands for all that make one MIDI message together.
    fn group(self) -> Dial {
        match self {
            Dial::InitialPan => Dial::Pan,
            Dial::Range | Dial::Kind => Dial::Depth,
            Dial::Quarter => Dial::Tempo,
            _ => self,
        }
    }

    fn whole_song(self) -> bool {
        self >= Dial::Tempo
    }
}

/// The commands that change the sound and that MIDI has nothing for.
const LEFT_OUT: &[(u16, &str)] = &[
    (0xB1, "envelopes set by the sequence"),
    (0xD0, "envelopes set by the sequence"),
    (0xD1, "envelopes set by the sequence"),
    (0xD2, "envelopes set by the sequence"),
    (0xD3, "envelopes set by the sequence"),
    (0xB5, "filters"),
    (0xE3, "pitch sweeps"),
];

/// What keeps a note sounding for as long as nothing in the sequence ends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    /// A tie, until the next note.
    Tie,
    /// Its wave, which goes round: it has no length.
    Wave,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Note {
    at: u64,
    /// Where nothing in the sequence ends it: when it does here.
    end: u64,
    hold: Option<Hold>,
    /// When its wave is over, if that is before its end.
    over: u64,
    /// Its wave goes round, and it is held for [`LONG`].
    long: bool,
    key: u8,
    velocity: u8,
    /// Its place among all that ran, as an event's.
    order: usize,
}

/// A message of a track: its tick, its place among all that ran (0: before all of the tick).
type Event = (u64, usize, Vec<u8>);

/// What lies on the stack of a track.
#[derive(Debug, Clone, Copy, Hash)]
enum Frame {
    Call { back: usize },
    Loop { start: usize, left: u8 },
}

/// What a track holds beside its variables that commands set and later ones go by, counted on
/// from the variables: a round is like another only when these are too.
mod state {
    use super::VARIABLES;

    pub const TRANSPOSE: usize = VARIABLES;
    pub const NOTES_WAIT: usize = VARIABLES + 1;
    pub const TIE: usize = VARIABLES + 2;
    pub const MUTED: usize = VARIABLES + 3;
    /// Whether the last comparison held.
    pub const FLAG: usize = VARIABLES + 4;
    pub const ALL: usize = VARIABLES + 5;
    /// What a note goes by.
    pub const OF_A_NOTE: [usize; 4] = [TRANSPOSE, NOTES_WAIT, TIE, MUTED];
}

/// When a track was at a command a jump can lead to, and what the variables and [`state`] held
/// then.
struct Visit {
    tick: u64,
    time: u64,
    held: [i32; state::ALL],
}

/// When a track asked for a variable or a [`state`]. Times count the commands run.
#[derive(Default)]
struct Asked {
    /// When the track last gave it a value that does not depend on the one before.
    set: u64,
    /// By the time it was last set before: when it was last asked for.
    asked: Vec<(u64, u64)>,
}

impl Asked {
    fn ask(&mut self, now: u64) {
        match self.asked.last_mut() {
            Some((set, last)) if *set == self.set => *last = now,
            _ => self.asked.push((self.set, now)),
        }
    }

    /// Whether anything since `time` asked for what it held then.
    fn since(&self, time: u64) -> bool {
        let before = self.asked.partition_point(|a| a.0 < time);
        before > 0 && self.asked[before - 1].1 >= time
    }
}

/// A track while it runs.
struct Track {
    /// The next command.
    pc: usize,
    tick: u64,
    stack: Vec<Frame>,
    variables: [i16; 16],
    /// Whether the last comparison held.
    flag: bool,
    notes_wait: bool,
    transpose: i32,
    slot: u8,
    program: u32,
    tie: bool,
    muted: bool,
    /// By [`Player::place`].
    visits: HashMap<u64, Vec<Visit>>,
    asked: [Asked; state::ALL],
    /// When it last changed each variable of the whole song.
    changed: [u64; 32],
    /// Commands run since time last went on.
    still: usize,
    /// The first time it started over: from which tick, at which.
    looped: Option<(u64, u64)>,
    /// Whether that is only where [`MAX_TURNS`] gave up.
    endless: bool,
    /// It waits for a note that only the game would stop.
    stuck: bool,
    done: bool,
    /// Whether it came to its end itself: such a track is not there any more.
    ended: bool,
}

impl Track {
    fn new(pc: usize, tick: u64) -> Track {
        Track {
            pc,
            tick,
            stack: Vec::new(),
            variables: [UNSET; 16],
            flag: true,
            notes_wait: true,
            transpose: 0,
            slot: 0,
            program: 0,
            tie: false,
            muted: false,
            visits: HashMap::new(),
            asked: std::array::from_fn(|_| Asked::default()),
            changed: [0; 32],
            still: 0,
            looped: None,
            endless: false,
            stuck: false,
            done: false,
            ended: false,
        }
    }

    /// Goes on from `pc` as another track wants it: with all it was set to.
    fn again(&mut self, pc: usize, tick: u64) {
        (self.pc, self.tick) = (pc, tick);
        self.stack.clear();
        self.visits.clear();
        self.still = 0;
        self.looped = None;
        (self.endless, self.stuck, self.done) = (false, false, false);
    }

    fn runs(&self) -> bool {
        !self.done && !self.stuck
    }
}

/// What a track plays, kept apart from its state: a track may be started anew.
#[derive(Default)]
struct Part {
    used: bool,
    notes: Vec<Note>,
    /// When the last of them ends.
    until: u64,
    events: Vec<Event>,
    /// Where each dial stands, and the way it still has to go: ticks and values to come.
    dials: BTreeMap<Dial, i32>,
    ways: BTreeMap<Dial, VecDeque<(u64, i32)>>,
    bank: u8,
    vibrato: u8,
    /// The notes that may still sound, and how many they may be before that is looked at again.
    live: Vec<usize>,
    crowd: usize,
    /// Whether the next note takes over the one before.
    mono: bool,
}

impl Part {
    fn push(&mut self, note: Note) {
        if self.live.len() >= self.crowd {
            let notes = &self.notes;
            self.live
                .retain(|&n| notes[n].hold.is_some() || notes[n].end > note.at);
            self.crowd = 2 * self.live.len() + 32;
        }
        self.live.push(self.notes.len());
        self.notes.push(note);
    }

    /// Ends all that sounds: the track lets go of it.
    fn let_go(&mut self, tick: u64) {
        for n in self.live.drain(..) {
            let note = &mut self.notes[n];
            if note.hold.take().is_some() || note.end > tick {
                note.end = tick.max(note.at + 1);
            }
        }
    }

    /// Its notes up to tick `end` as MIDI has them, how many those are, and how many start
    /// together with another on their key.
    fn sounding(&self, end: u64) -> (Vec<Note>, (usize, usize)) {
        let mut notes = self.notes.clone();
        notes.retain(|n| n.at < end);
        notes.sort_by_key(|n| n.at);
        // a key cannot sound twice on a channel: the later note takes it over
        let mut doubled = 0;
        let mut last: HashMap<u8, usize> = HashMap::new();
        for n in 0..notes.len() {
            if let Some(before) = last.insert(notes[n].key, n)
                && notes[before].end > notes[n].at
            {
                doubled += usize::from(notes[before].at == notes[n].at);
                notes[before].end = notes[n].at;
            }
        }
        // two at once: the later alone
        notes.retain(|n| n.at < n.end);
        let played = notes.len();
        (notes, (played, doubled))
    }
}

struct Player<'a> {
    seq: &'a Sequence,
    lasts: Lasts<'a>,
    globals: [i16; 32],
    /// The commands that jumps and loops lead to.
    targets: Vec<bool>,
    tracks: Vec<Option<Track>>,
    parts: Vec<Part>,
    /// The whole song's dials, as [`Part::dials`].
    song: Part,
    /// Its tempo: from which tick on how many ticks a second.
    pace: Vec<(u64, f64)>,
    steps: usize,
    /// The commands run.
    time: u64,
    events: usize,
    /// What has run so far, for [`Event`].
    order: usize,
    /// Random values that the middle was taken for.
    middles: usize,
    unset: usize,
    asked: BTreeMap<u8, BTreeSet<i16>>,
    /// Notes without a length of waves nobody knows.
    guessed: usize,
    left_out: BTreeSet<&'static str>,
    /// What the tracks did, where that is asked for, and the state its random values come from.
    acts: Option<Vec<Act>>,
    seed: u32,
}

/// What a track keeps of the value of a command: mostly its lowest byte, some with a sign.
pub(crate) fn kept(code: u16, v: i32) -> i32 {
    match code {
        0xB3 | 0xC1 | 0xC2 | 0xD5 | 0xDB | 0xDD | 0xDF => i32::from(v as u8),
        0xC0 | 0xC4 => i32::from(v as i8),
        _ => v,
    }
}

/// Where the engine stops counting for us.
fn too_much() -> AudioError {
    AudioError::Audio("the sequence plays more than any real one".into())
}

/// A song that ran.
struct Whole {
    end: u64,
    /// Between which ticks it goes round.
    looped: Option<(u64, u64)>,
    /// Once through: the notes it plays, those that start with another on their key, and where it
    /// may not be what the game plays.
    played: usize,
    doubled: usize,
    remarks: Vec<String>,
    asked: BTreeMap<u8, BTreeSet<i16>>,
}

/// The sequence from `start` on as MIDI.
pub fn write(seq: &Sequence, start: u32, with: &Setup) -> Result<Song, AudioError> {
    chosen(with, &|with| {
        let mut p = player(seq, start, with)?;
        let whole = p.whole(false)?;
        Ok(p.file(with.name, whole))
    })
}

/// What the tracks of the sequence do from `start` on. A random value is one, but for those that
/// decide how a song goes on: they are the middle, as in [`write`], so that rounds are alike.
pub fn run(seq: &Sequence, start: u32, with: &Setup) -> Result<Song<Run>, AudioError> {
    chosen(with, &|with| {
        let mut p = player(seq, start, with)?;
        p.acts = Some(vec![Act {
            tick: 0,
            track: 0,
            what: What::Start,
        }]);
        let whole = p.whole(true)?;
        Ok(Song {
            notes: whole.remarks,
            played: whole.played,
            asked: whole.asked,
            bytes: Run {
                acts: p.acts.unwrap_or_default(),
                end: whole.end,
                looped: whole.looped,
            },
        })
    })
}

/// What `play` makes of the sequence, or, where nothing plays with the variables unset, of the
/// value that lets it play the most.
fn chosen<T>(
    with: &Setup,
    play: &dyn Fn(&Setup) -> Result<Song<T>, AudioError>,
) -> Result<Song<T>, AudioError> {
    let song = play(with)?;
    if song.played > 0 || !with.set.is_empty() {
        return Ok(song);
    }
    // it waits for the game to say what it plays
    let mut best: Option<((u8, i16), Song<T>)> = None;
    let values = song
        .asked
        .iter()
        .flat_map(|(&n, v)| v.iter().map(move |&v| (n, v)));
    for one in values.take(MAX_VALUES) {
        let set = &[one][..];
        let Ok(new) = play(&Setup { set, ..*with }) else {
            continue;
        };
        if new.played > best.as_ref().map_or(0, |b| b.1.played) {
            best = Some((one, new));
        }
    }
    let Some(((n, v), mut best)) = best else {
        return Ok(song);
    };
    let others: Vec<String> = (song.asked[&n].iter())
        .filter(|&&o| o != v)
        .map(ToString::to_string)
        .collect();
    let mut note = format!("the game picks what it plays by variable {n}: this is for {v}");
    if !others.is_empty() {
        note.push_str(&format!(
            ", the sequence also asks for {}",
            others.join(", ")
        ));
    }
    best.notes.insert(0, note);
    Ok(best)
}

/// A player about to run the sequence from `start` on.
fn player<'a>(seq: &'a Sequence, start: u32, with: &Setup<'a>) -> Result<Player<'a>, AudioError> {
    let first = seq
        .find(start)
        .ok_or_else(|| AudioError::Audio("it starts where its sequence has no command".into()))?;
    let mut globals = [UNSET; 32];
    for &(n, v) in with.set {
        if let Some(to) = globals.get_mut(usize::from(n)) {
            *to = v;
        }
    }
    let mut targets = vec![false; seq.commands.len() + 1];
    for (at, c) in seq.commands.iter().enumerate() {
        match c.code {
            0x89 => {
                if let Some(to) = c.target().and_then(|to| seq.find(to)) {
                    targets[to] = true;
                }
            }
            0xD4 => targets[at + 1] = true,
            _ => {}
        }
    }
    let mut p = Player {
        seq,
        lasts: with.lasts,
        globals,
        targets,
        tracks: (0..TRACKS).map(|_| None).collect(),
        parts: (0..TRACKS).map(|_| Part::default()).collect(),
        song: Part::default(),
        pace: Vec::new(),
        steps: 0,
        time: 0,
        events: 0,
        order: 0,
        middles: 0,
        unset: 0,
        asked: BTreeMap::new(),
        guessed: 0,
        left_out: BTreeSet::new(),
        acts: None,
        seed: 0x2545_F491,
    };
    p.start(0, first, 0);
    Ok(p)
}

impl Player<'_> {
    fn start(&mut self, track: usize, pc: usize, tick: u64) {
        self.parts[track].let_go(tick);
        match &mut self.tracks[track] {
            Some(t) => t.again(pc, tick),
            none => *none = Some(Track::new(pc, tick)),
        }
        if !self.parts[track].used {
            self.parts[track].used = true;
            // MIDI's own default is quieter
            self.send(track, tick, vec![0xB0, 7, 127]);
        }
    }

    /// The track whose turn it is.
    fn next(&self) -> Option<usize> {
        (0..TRACKS)
            .filter(|&i| self.tracks[i].as_ref().is_some_and(Track::runs))
            .min_by_key(|&i| self.tracks[i].as_ref().map(|t| t.tick))
    }

    /// Runs one command of track `i`.
    fn turn_of(&mut self, i: usize) -> Result<(), AudioError> {
        let mut track = self.tracks[i].take().expect("a track that runs");
        let result = self.step(i, &mut track);
        if track.done && self.tracks[i].is_none() {
            self.parts[i].let_go(track.tick);
            self.act(i, track.tick, What::End);
        }
        // unless the track started itself anew
        self.tracks[i].get_or_insert(track);
        result
    }

    /// Runs on until tick `to`; false where that is too much.
    fn run_on(&mut self, to: u64) -> bool {
        while let Some(i) = self.next()
            && self.tracks[i].as_ref().is_some_and(|t| t.tick < to)
        {
            if self.turn_of(i).is_err() {
                return false;
            }
        }
        true
    }

    fn act(&mut self, i: usize, tick: u64, what: What) {
        if let Some(acts) = &mut self.acts {
            let track = i as u8;
            acts.push(Act { tick, track, what });
        }
    }

    /// Runs the song once through and on to where it only repeats itself. `heard`: as it sounds,
    /// so the round is a second one, which has what the one before left sounding.
    fn whole(&mut self, heard: bool) -> Result<Whole, AudioError> {
        let live = |t: &Track| t.runs() && t.looped.is_none();
        // once every track has ended or started over, that is the song
        while let Some(i) = self.next()
            && self.tracks.iter().flatten().any(live)
        {
            self.turn_of(i)?;
        }
        let tracks = || self.tracks.iter().flatten();
        let loops: Vec<(u64, u64)> = tracks().filter_map(|t| t.looped).collect();
        // where the last track is that does not go round
        let ended = tracks().filter(|t| t.looped.is_none()).map(|t| t.tick);
        let ended = ended.fold(0, u64::max);
        let once = match loops.iter().map(|l| l.1).max() {
            Some(to) => to.max(ended),
            None => self.last(ended),
        };
        let once = once.min(MAX_TICKS);
        let (played, doubled) = (self.parts.iter().map(|p| p.sounding(once).1))
            .fold((0, 0), |all, one| (all.0 + one.0, all.1 + one.1));
        let mut whole = Whole {
            end: once,
            looped: None,
            played,
            doubled,
            remarks: self.remarks(),
            asked: self.asked.clone(),
        };
        if loops.is_empty() {
            whole.remarks.extend(self.endless_notes(once));
            return Ok(whole);
        }
        whole.looped = self.round(&loops, ended, heard);
        whole.end = match whole.looped {
            Some((_, to)) => to,
            // nothing plays in it: the song is over
            None => self.last(ended).min(MAX_TICKS),
        };
        // the tracks go on for as long as something sounds that they change
        self.run_on(whole.end);
        // what the sequence itself ends in a later round does not go on
        whole.remarks.extend(self.endless_notes(once));
        Ok(whole)
    }

    /// When the last note ends, `ended` at the least.
    fn last(&self, ended: u64) -> u64 {
        let notes = self.parts.iter().flat_map(|p| &p.notes);
        notes.map(|n| n.end.min(n.over)).fold(ended, u64::max)
    }

    /// A round of the whole song whose tracks go round between `loops`, the others being at their
    /// end by `ended`; None where nothing plays in it. What plays only once is over before it.
    fn round(&mut self, loops: &[(u64, u64)], ended: u64, heard: bool) -> Option<(u64, u64)> {
        let from = loops.iter().map(|l| l.0).max()?;
        let longest = loops.iter().map(|l| l.1 - l.0).max()?;
        let together = loops.iter().try_fold(1, |all: u64, l| {
            let (mut a, mut b) = (all, l.1 - l.0);
            while b != 0 {
                (a, b) = (b, a % b);
            }
            Some(all / a * (l.1 - l.0)).filter(|&all| all <= longest * MAX_JOINED)
        });
        let mut round = None;
        for len in together.into_iter().chain([longest]) {
            round = self.round_of(len, from, ended, heard);
            // one that nobody would hear to its end is none
            if round.is_none_or(|(from, to)| self.seconds(2 * to - from) <= MOST) {
                break;
            }
        }
        round
    }

    /// [`Self::round`] for tracks that go round together every `len` ticks, all of them `from`
    /// there on.
    fn round_of(&mut self, mut len: u64, from: u64, ended: u64, heard: bool) -> Option<(u64, u64)> {
        // from here on there is only what goes round
        let base = from + ended.saturating_sub(from).div_ceil(len) * len;
        if !self.run_on(base + 2 * len) {
            return None;
        }
        let round = base + len..base + 2 * len;
        let silent = !(self.parts.iter()).any(|p| p.notes.iter().any(|n| round.contains(&n.at)));
        let mut again = HashSet::new();
        for (i, p) in self.parts.iter().enumerate() {
            let held = p.notes.iter().filter(|n| n.hold == Some(Hold::Wave));
            again.extend(held.map(|n| (i, n.at, n.key)));
        }
        // the round does not wait for the end of these: what is held and does not start anew
        let far = base + self.ticks(LONG);
        let goes_on = |i: usize, n: &Note| match n.hold {
            Some(Hold::Tie) => true,
            Some(Hold::Wave) => n.at < base + len && !again.contains(&(i, n.at + len, n.key)),
            None => n.long && n.at < base + len && n.end > far,
        };
        let mut parts = self.parts.iter().enumerate();
        if silent && !parts.any(|(i, p)| p.notes.iter().any(|n| goes_on(i, n))) {
            return None;
        }
        // as many of them as make a piece that can be heard going round
        let least = if silent { self.ticks(HELD) } else { SHORT };
        let longer = len * least.div_ceil(len);
        if !heard {
            // a file ends after the one round, and what is held with it
            let to = base + if silent { longer } else { len };
            return self.run_on(to).then_some((base, to));
        }
        // the round starts once what began before it, and does not begin again, is over
        let mut over = base + 1;
        for (i, p) in self.parts.iter().enumerate() {
            let others = p.notes.iter().filter(|n| !goes_on(i, n));
            for n in others.filter(|n| n.at < base + len) {
                let again = if n.at <= base { 0 } else { len };
                over = over.max(n.end.min(n.over).saturating_sub(again));
            }
        }
        len = longer;
        let start = base + (over - base).div_ceil(len) * len;
        self.run_on(start + len).then_some((start - len, start))
    }

    /// How many ticks a second has now.
    fn pace_now(&mut self) -> f64 {
        let quarter = f64::from(self.at(0, Dial::Quarter).max(1));
        let tempo = f64::from(self.at(0, Dial::Tempo).max(1));
        tempo * quarter / 60.0
    }

    /// How many ticks so many seconds are now.
    fn ticks(&mut self, seconds: f64) -> u64 {
        (seconds * self.pace_now()).clamp(1.0, 1e6) as u64
    }

    /// How many seconds the song takes to the tick `to`, as far as it has run.
    fn seconds(&self, to: u64) -> f64 {
        let first = f64::from(Dial::Tempo.start()) * f64::from(Dial::Quarter.start()) / 60.0;
        let (mut from, mut pace, mut seconds) = (0, first, 0.0);
        let mut changes = self.pace.clone();
        changes.sort_by_key(|c| c.0);
        for (tick, next) in changes.into_iter().chain([(to, 0.0)]) {
            let tick = tick.min(to);
            seconds += (tick - from) as f64 / pace;
            (from, pace) = (tick, next);
        }
        seconds
    }

    fn value(&mut self, t: &Track, v: Value) -> i32 {
        match v {
            Value::Is(v) => v,
            Value::Random(a, b) => {
                let (a, b) = (i32::from(a), i32::from(b));
                if self.acts.is_none() {
                    self.middles += 1;
                    return (a + b) / 2;
                }
                self.seed ^= self.seed << 13;
                self.seed ^= self.seed >> 17;
                self.seed ^= self.seed << 5;
                let wide = (b - a).unsigned_abs() + 1;
                a.min(b) + (self.seed >> 8).rem_euclid(wide) as i32
            }
            Value::Variable(n) => i32::from(match usize::from(n) {
                n @ 0..32 => self.globals[n],
                n @ 32..48 => t.variables[n - 32],
                _ => UNSET,
            }),
        }
    }

    /// Where track `t` is at the command `pc`, with the calls and loops it is in.
    fn place(t: &Track, pc: usize) -> u64 {
        let mut h = DefaultHasher::new();
        (pc, &t.stack).hash(&mut h);
        h.finish()
    }

    /// What all variables and [`state`]s hold for track `t`.
    fn held(&self, t: &Track) -> [i32; state::ALL] {
        let mut all = [0; state::ALL];
        let variables = self.globals.iter().chain(&t.variables);
        for (slot, v) in all.iter_mut().zip(variables) {
            *slot = i32::from(*v);
        }
        all[state::TRANSPOSE] = t.transpose;
        all[state::NOTES_WAIT] = i32::from(t.notes_wait);
        all[state::TIE] = i32::from(t.tie);
        all[state::MUTED] = i32::from(t.muted);
        all[state::FLAG] = i32::from(t.flag);
        all
    }

    /// Jumps to `to`. Where the track has been before and everything it asked for since then is
    /// as it was, it starts over; not so while it moves on what another track asks for.
    fn back(&mut self, t: &mut Track, to: usize) {
        t.pc = to;
        if t.looped.is_some() {
            return;
        }
        let Some(visits) = t.visits.get(&Self::place(t, to)) else {
            return;
        };
        self.steps += visits.len();
        let now = self.held(t);
        let waits = |n: usize, v: &Visit| {
            let mut others = self.tracks.iter().flatten().filter(|o| !o.done);
            (t.changed.get(n)).is_some_and(|at| *at >= v.time)
                && others.any(|o| o.asked[n].since(v.time))
        };
        let same = |v: &&Visit| {
            (0..state::ALL)
                .all(|n| v.held[n] == now[n] || !(t.asked[n].since(v.time) || waits(n, v)))
        };
        let round = visits.iter().rev().find(same);
        let endless = round.is_none() && visits.len() >= MAX_TURNS;
        if let Some(from) = round.or(visits.last().filter(|_| endless)).map(|v| v.tick) {
            if from == t.tick {
                // it would go round without ever playing on
                t.done = true;
            } else {
                t.looped = Some((from, t.tick));
                t.endless = endless;
            }
        }
    }

    /// Runs one command of track `i`.
    fn step(&mut self, i: usize, t: &mut Track) -> Result<(), AudioError> {
        self.steps += 1;
        self.time += 1;
        t.still += 1;
        if self.steps > MAX_STEPS || t.tick > MAX_TICKS || self.events > MAX_EVENTS {
            return Err(too_much());
        }
        let Some(&c) = self.seq.commands.get(t.pc) else {
            t.done = true;
            return Ok(());
        };
        // a track that never plays on
        if t.still > 1 << 16 {
            t.done = true;
            return Ok(());
        }
        let at = t.pc;
        if self.targets[at] {
            // as much work and memory as some commands
            self.steps += 8;
            let visit = Visit {
                tick: t.tick,
                time: self.time,
                held: self.held(t),
            };
            let place = Self::place(t, at);
            t.visits.entry(place).or_default().push(visit);
        }
        t.pc += 1;
        if c.only_if {
            t.asked[state::FLAG].ask(self.time);
            if !t.flag {
                return Ok(());
            }
        }
        let goes_by: &[usize] = match c.code {
            0..=0x7F => &state::OF_A_NOTE,
            0xC9 => &[state::TRANSPOSE],
            _ => &[],
        };
        for n in goes_by {
            t.asked[*n].ask(self.time);
        }
        let sets = match c.code {
            0xC3 => Some(state::TRANSPOSE),
            0xC7 => Some(state::NOTES_WAIT),
            0xC8 => Some(state::TIE),
            0xDD => Some(state::MUTED),
            0xF090..=0xF095 => Some(state::FLAG),
            _ => None,
        };
        if let Some(n) = sets {
            t.asked[n].set = self.time;
        }
        let compared = (0xF090..=0xF095).contains(&c.code).then_some(c.first);
        let used = [c.value, c.over].into_iter().filter_map(|v| match v {
            Some(Value::Variable(n)) => Some(n),
            _ => None,
        });
        // what the game is told is not played here
        for n in used.chain(compared).filter(|_| c.code != 0xF0E0) {
            if usize::from(n) < VARIABLES {
                t.asked[usize::from(n)].ask(self.time);
            }
        }
        let v = match c.value {
            // what a variable holds decides how a song goes on: the same each time round
            Some(Value::Random(a, b)) if c.code >= 0xF080 => {
                self.middles += 1;
                (i32::from(a) + i32::from(b)) / 2
            }
            Some(v) => self.value(t, v),
            None => 0,
        };
        match c.code {
            0..=0x7F => self.note(i, t, c.code as u8, c.first, v),
            0x80 => {
                t.tick += u64::try_from(v).unwrap_or(0);
                if v > 0 {
                    t.still = 0;
                }
            }
            0x81 => {
                // out of range it stays as it is
                if let Ok(program @ 0..=0xFFFF) = u32::try_from(v) {
                    t.program = program;
                }
                self.program(i, t);
                self.set(i, t.tick, c.code, v, 0);
            }
            0xB6 => {
                t.slot = v as u8;
                self.program(i, t);
                self.set(i, t.tick, c.code, v, 0);
            }
            0x88 => {
                let to = c.target().and_then(|to| self.seq.find(to));
                let n = usize::from(c.first);
                // one that came to its end is not there to be started any more
                let there = n < TRACKS
                    && n != i
                    && !self.tracks[n].as_ref().is_some_and(|other| other.ended);
                if let Some(to) = to.filter(|_| there) {
                    self.start(n, to, t.tick);
                    self.act(n, t.tick, What::Start);
                    // started by a track that goes round again, it is not the song's any more
                    if let Some(track) = &mut self.tracks[n] {
                        track.looped = t.looped;
                    }
                }
            }
            0x89 => match c.target().and_then(|to| self.seq.find(to)) {
                Some(to) => self.back(t, to),
                None => t.done = true,
            },
            0x8A => match c.target().and_then(|to| self.seq.find(to)) {
                Some(to) if t.stack.len() < MAX_DEPTH => {
                    t.stack.push(Frame::Call { back: t.pc });
                    t.pc = to;
                }
                _ => t.done = true,
            },
            0xFD => {
                // a return also leaves the loops begun since the call
                while let Some(frame) = t.stack.pop() {
                    if let Frame::Call { back } = frame {
                        t.pc = back;
                        break;
                    }
                }
            }
            0xD4 if t.stack.len() < MAX_DEPTH => t.stack.push(Frame::Loop {
                start: t.pc,
                left: v.clamp(0, 255) as u8,
            }),
            0xFC => match t.stack.last_mut() {
                Some(Frame::Loop { start, left: 0 }) => {
                    let start = *start;
                    self.back(t, start);
                }
                Some(Frame::Loop { start, left }) if *left > 1 => {
                    *left -= 1;
                    t.pc = *start;
                }
                Some(Frame::Loop { .. }) => {
                    t.stack.pop();
                }
                _ => {}
            },
            0xFF => (t.done, t.ended) = (true, true),
            0xC7 => t.notes_wait = v != 0,
            0xC3 => t.transpose = v,
            0xC8 => {
                t.tie = v != 0;
                self.parts[i].let_go(t.tick);
                self.set(i, t.tick, c.code, v, 0);
            }
            0xDD => {
                // anything else is no command of its own
                if let m @ 0..=3 = kept(c.code, v) {
                    t.muted = m != 0;
                    if m >= 2 {
                        self.parts[i].let_go(t.tick);
                    }
                }
                self.set(i, t.tick, c.code, v, 0);
            }
            0xB2 => {
                self.parts[i].mono = v != 0;
                if v != 0 {
                    self.parts[i].let_go(t.tick);
                }
                self.set(i, t.tick, c.code, v, 0);
            }
            0xC9 => {
                let key = (v + t.transpose).clamp(0, 127) as u8;
                self.send(i, t.tick, vec![0xB0, 84, key]);
                self.dial(i, t.tick, Dial::Portamento, 1, 0);
                self.set(i, t.tick, c.code, v + t.transpose, 0);
            }
            0xF080..=0xF08B => self.set_variable(t, c.code, c.first, v),
            0xF090..=0xF095 => {
                let own = self.value(t, Value::Variable(c.first));
                if own == i32::from(UNSET) {
                    self.unset += 1;
                    let asked = self.asked.entry(c.first).or_default();
                    // a made-up sequence could ask for anything
                    if asked.len() < MAX_VALUES {
                        asked.extend(i16::try_from(v));
                    }
                }
                t.flag = match c.code {
                    0xF090 => own == v,
                    0xF091 => own >= v,
                    0xF092 => own > v,
                    0xF093 => own <= v,
                    0xF094 => own < v,
                    _ => own != v,
                };
            }
            code => {
                let over = c.over.map_or(0, |o| self.value(t, o));
                self.set(i, t.tick, code, v, over);
                if let Some(dial) = Dial::of(code) {
                    self.dial(i, t.tick, dial, kept(code, v), over);
                } else if let Some((_, what)) = LEFT_OUT.iter().find(|l| l.0 == code) {
                    // an envelope past 127 is the bank's own; filter and sweep are off at 0
                    let set = match code {
                        0xB5 | 0xE3 => v != 0,
                        _ => (0..=127).contains(&v),
                    };
                    if set {
                        self.left_out.insert(what);
                    }
                }
            }
        }
        Ok(())
    }

    fn set(&mut self, i: usize, tick: u64, code: u16, value: i32, over: i32) {
        self.act(i, tick, What::Set { code, value, over });
    }

    fn set_variable(&mut self, t: &mut Track, code: u16, n: u8, v: i32) {
        let old = self.value(t, Value::Variable(n));
        let new = match code {
            0xF080 => v,
            0xF081 => old.wrapping_add(v),
            0xF082 => old.wrapping_sub(v),
            0xF083 => old.wrapping_mul(v),
            0xF084 if v != 0 => old / v,
            0xF085 if v >= 0 => old.wrapping_shl(v.min(15) as u32),
            0xF085 => old >> (-v).min(15),
            0xF086 => {
                self.middles += 1;
                v / 2
            }
            0xF087 => old & v,
            0xF088 => old | v,
            0xF089 => old ^ v,
            0xF08A => !v,
            0xF08B if v != 0 => old % v,
            _ => old,
        } as i16;
        // set anew, or made at random
        if matches!(code, 0xF080 | 0xF086) && usize::from(n) < VARIABLES {
            t.asked[usize::from(n)].set = self.time;
        }
        match usize::from(n) {
            n @ 0..32 => {
                // what another track waits for may be this
                if self.globals[n] != new && t.looped.is_none() {
                    let others = self.tracks.iter_mut().flatten();
                    for other in others.filter(|o| !o.asked[n].asked.is_empty()) {
                        other.looped = None;
                        other.endless = false;
                    }
                }
                self.globals[n] = new;
                t.changed[n] = self.time;
            }
            n @ 32..48 => t.variables[n - 32] = new,
            _ => {}
        }
    }

    fn note(&mut self, i: usize, t: &mut Track, key: u8, velocity: u8, length: i32) {
        let at = t.tick;
        let sounding = i32::from(key) + t.transpose;
        let lasts = self.lasts;
        let wave = || {
            lasts(Played {
                slot: t.slot,
                program: t.program,
                key: sounding.clamp(0, 127) as u8,
                velocity,
            })
        };
        let (mut over, mut long) = (u64::MAX, false);
        let mut hold = t.tie.then_some(Hold::Tie);
        let ticks = match u64::try_from(length) {
            Ok(n) if n > 0 => {
                self.advance(i, Dial::Tempo, at);
                if n > self.ticks(HELD) {
                    match wave() {
                        Wave::Ends(s) => over = at + self.ticks(s),
                        Wave::GoesOn => long = n > self.ticks(LONG),
                        Wave::Nothing | Wave::Unknown => {}
                    }
                }
                n
            }
            _ => {
                let wave = wave();
                self.advance(i, Dial::Tempo, at);
                match if t.muted { Wave::Nothing } else { wave } {
                    // it waits for what else sounds of its track, a tick at the least
                    Wave::Nothing => self.parts[i].until.max(at + 1) - at,
                    Wave::Ends(s) => self.ticks(s),
                    Wave::GoesOn => {
                        hold = Some(Hold::Wave);
                        // it waits for the note to end, which it never does
                        t.stuck = t.notes_wait;
                        self.ticks(HELD)
                    }
                    Wave::Unknown => {
                        self.guessed += 1;
                        self.at(i, Dial::Quarter).max(1) as u64
                    }
                }
            }
        };
        if t.notes_wait && !t.stuck {
            t.tick += ticks;
            t.still = 0;
        }
        let what = What::Note {
            key: sounding,
            velocity,
            length,
            tie: t.tie,
        };
        self.act(i, at, what);
        if t.muted {
            return;
        }
        // it takes over what sounds
        if t.tie || self.parts[i].mono {
            self.parts[i].let_go(at);
        }
        let (Ok(key @ 0..=127), 1..=127) = (u8::try_from(sounding), velocity) else {
            return;
        };
        self.events += 1;
        self.order += 1;
        let order = self.order;
        let part = &mut self.parts[i];
        part.until = part.until.max(at + ticks);
        part.push(Note {
            at,
            end: at + ticks,
            hold,
            over,
            long,
            key,
            velocity,
            order,
        });
    }

    fn send(&mut self, i: usize, tick: u64, message: Vec<u8>) {
        self.events += 1;
        self.order += 1;
        self.parts[i].events.push((tick, self.order, message));
    }

    fn program(&mut self, i: usize, t: &Track) {
        let (bank, program) = place(t.slot, t.program);
        if self.parts[i].bank != bank {
            self.parts[i].bank = bank;
            self.send(i, t.tick, vec![0xB0, 0, bank]);
        }
        self.send(i, t.tick, vec![0xC0, program]);
    }

    fn part(&mut self, i: usize, dial: Dial) -> &mut Part {
        if dial.whole_song() {
            &mut self.song
        } else {
            &mut self.parts[i]
        }
    }

    /// Where a dial stands (as far as [`Self::advance`] has taken it).
    fn at(&mut self, i: usize, dial: Dial) -> i32 {
        let part = self.part(i, dial);
        part.dials.get(&dial).copied().unwrap_or(dial.start())
    }

    /// Turns a dial to `to`, at once or over some ticks.
    fn dial(&mut self, i: usize, tick: u64, dial: Dial, to: i32, over: i32) {
        // those it makes a message with go on along their ways
        self.advance(i, dial, tick);
        self.part(i, dial).ways.remove(&dial);
        if over <= 0 {
            self.turn(i, tick, dial, to);
            return;
        }
        let from = self.at(i, dial);
        let over = i64::from(over);
        // the way is worked out tick by tick
        self.steps += over as usize / 16;
        let mut last = from;
        let mut way = VecDeque::new();
        for n in 1..=over {
            let v = from + (i64::from(to - from) * n / over) as i32;
            if v != last {
                way.push_back((tick + n as u64, v));
                last = v;
            }
        }
        self.events += way.len();
        self.part(i, dial).ways.insert(dial, way);
    }

    /// Takes a dial and those of its group along the ways they are on as far as `tick`.
    fn advance(&mut self, i: usize, dial: Dial, tick: u64) {
        loop {
            let ways = self.part(i, dial).ways.iter_mut();
            let next = ways
                .filter(|(d, way)| {
                    d.group() == dial.group() && way.front().is_some_and(|w| w.0 <= tick)
                })
                .min_by_key(|(_, way)| way.front().map(|w| w.0));
            let Some((&dial, way)) = next else {
                return;
            };
            let (at, v) = way.pop_front().expect("looked at above");
            // a step on the way comes before what runs at its tick
            let events = self.part(i, dial).events.len();
            self.turn(i, at, dial, v);
            for e in &mut self.part(i, dial).events[events..] {
                e.1 = 0;
            }
        }
    }

    fn turn(&mut self, i: usize, tick: u64, dial: Dial, to: i32) {
        self.part(i, dial).dials.insert(dial, to);
        if matches!(dial, Dial::Tempo | Dial::Quarter) {
            let pace = self.pace_now();
            self.pace.push((tick, pace));
        }
        let to7 = to.clamp(0, 127) as u8;
        let control = |n: u8, v: u8| vec![0xB0, n, v];
        let message = match dial {
            Dial::Volume => control(7, to7),
            Dial::Expression => control(11, to7),
            Dial::Pan | Dial::InitialPan => {
                let both = self.at(i, Dial::Pan) + self.at(i, Dial::InitialPan) - 64;
                control(10, both.clamp(0, 127) as u8)
            }
            Dial::Bend => {
                let v = (8192 + 64 * to.clamp(-128, 127)).clamp(0, 16_383) as u16;
                vec![0xE0, (v & 0x7F) as u8, (v >> 7) as u8]
            }
            Dial::BendRange => {
                for m in [control(101, 0), control(100, 0), control(6, to7)] {
                    self.send(i, tick, m);
                }
                control(38, 0)
            }
            Dial::Depth | Dial::Range | Dial::Kind => {
                // as vibrato: SF2 players give the wheel half a semitone
                let deep = 2 * self.at(i, Dial::Depth) * self.at(i, Dial::Range);
                let v = match self.at(i, Dial::Kind) {
                    0 => deep.clamp(0, 127) as u8,
                    _ => {
                        if deep != 0 {
                            self.left_out.insert("volume and pan modulation");
                        }
                        0
                    }
                };
                if self.parts[i].vibrato == v {
                    return;
                }
                self.parts[i].vibrato = v;
                control(1, v)
            }
            Dial::LowPass => control(74, to7),
            Dial::SendA => control(91, to7),
            Dial::SendB => control(93, to7),
            Dial::Portamento => control(65, if to != 0 { 127 } else { 0 }),
            Dial::PortamentoTime => control(5, to7),
            Dial::Damper => control(64, to7),
            Dial::Tempo | Dial::Quarter => {
                // worked out once the file's own quarter is known
                let both = [self.at(i, Dial::Tempo), self.at(i, Dial::Quarter)];
                both.iter().flat_map(|v| v.max(&1).to_le_bytes()).collect()
            }
            Dial::Master => vec![0xF0, 7, 0x7F, 0x7F, 4, 1, 0, to7, 0xF7],
        };
        if dial.whole_song() {
            self.events += 1;
            self.order += 1;
            self.song.events.push((tick, self.order, message));
        } else {
            self.send(i, tick, message);
        }
    }

    /// The file of what was played.
    fn file(mut self, name: &str, whole: Whole) -> Song {
        let end = whole.end;
        for i in 0..TRACKS {
            for dial in self.parts[i].ways.keys().copied().collect::<Vec<_>>() {
                self.advance(i, dial, end);
            }
            // what nothing ends goes on
            for n in &mut self.parts[i].notes {
                if n.hold.is_some() && n.at < end {
                    n.end = end;
                }
            }
        }
        for dial in self.song.ways.keys().copied().collect::<Vec<_>>() {
            self.advance(0, dial, end);
        }
        // it ran on past its end to see how it does
        let within = |e: &Event| e.0 < end || (e.0 == end && whole.looped.is_none());
        self.song.events.retain(within);
        for part in &mut self.parts {
            part.events.retain(within);
        }
        // in the order of their ticks; `rfind` below takes the last of the first tick
        self.song.events.sort_by_key(|e| (e.0, e.1));
        let used: Vec<usize> = (0..TRACKS).filter(|&i| self.parts[i].used).collect();
        // the file's ticks are the sequence's; a quarter is what it is at the start
        let is_tempo = |m: &Vec<u8>| m.len() == 8;
        let quarter_of = |m: &[u8]| i32::from_le_bytes([m[4], m[5], m[6], m[7]]);
        let division = (self.song.events.iter())
            .rfind(|(at, _, m)| *at == 0 && is_tempo(m))
            .map_or(Dial::Quarter.start(), |(_, _, m)| quarter_of(m));

        let mut out = b"MThd".to_vec();
        out.extend(6u32.to_be_bytes());
        out.extend(1u16.to_be_bytes());
        out.extend((used.len() as u16 + 1).to_be_bytes());
        out.extend((division as u16).to_be_bytes());

        // named first; then what stops, then what runs
        const RUNS: u8 = 2;
        let mut song = vec![(0, 0, 0, meta(3, name.as_bytes()))];
        for (at, order, m) in &self.song.events {
            let message = if is_tempo(m) {
                let bpm = i32::from_le_bytes([m[0], m[1], m[2], m[3]]);
                let us = 60e6 * f64::from(division) / (f64::from(bpm) * f64::from(quarter_of(m)));
                let us = us.round().clamp(1.0, 16_777_215.0) as u32;
                meta(0x51, &us.to_be_bytes()[1..])
            } else {
                m.clone()
            };
            song.push((*at, RUNS, *order, message));
        }
        if let Some((from, to)) = whole.looped {
            song.push((from, RUNS, usize::MAX, meta(6, b"loopStart")));
            song.push((to, RUNS, usize::MAX, meta(6, b"loopEnd")));
        }
        chunk(&mut out, song, end);

        // the channel for drums comes last
        let mut channels = (0..16).filter(|&c| c != DRUMS).chain([DRUMS]);
        for &i in &used {
            let channel = channels.next().unwrap_or(DRUMS);
            let part = &self.parts[i];
            let mut events = vec![(0, 0, 0, meta(3, format!("Track {i}").as_bytes()))];
            for (at, order, m) in &part.events {
                let mut m = m.clone();
                m[0] |= channel;
                events.push((*at, RUNS, *order, m));
            }
            for n in part.sounding(end).0 {
                events.push((n.at, RUNS, n.order, vec![0x90 | channel, n.key, n.velocity]));
                events.push((n.end, 1, 0, vec![0x80 | channel, n.key, 64]));
            }
            chunk(&mut out, events, end);
        }

        let mut notes = whole.remarks;
        if whole.doubled > 0 {
            notes.push(format!(
                "{} together with another on the same key of a track, which MIDI plays once",
                count(whole.doubled, "note starts", "notes start")
            ));
        }
        for what in &self.left_out {
            notes.push(format!("not in MIDI: {what}"));
        }
        if used.len() == TRACKS {
            notes.push("16 tracks: the last plays on the channel for drums".into());
        }
        Song {
            bytes: out,
            notes,
            played: whole.played,
            asked: whole.asked,
        }
    }

    /// Where what ran may not be what the game plays.
    fn remarks(&self) -> Vec<String> {
        let mut notes = Vec::new();
        if self.middles > 0 {
            notes.push(format!(
                "{} the game picks at random: the middle is taken",
                count(self.middles, "value", "values")
            ));
        }
        if self.unset > 0 {
            notes.push(format!(
                "{} on what the game sets while it plays (variable {}): taken as if nothing were set",
                count(self.unset, "decision", "decisions"),
                (self.asked.iter())
                    .map(|(n, values)| {
                        let values: Vec<String> = values.iter().map(ToString::to_string).collect();
                        format!("{n} against {}", values.join(", "))
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            ));
        }
        if self.guessed > 0 {
            notes.push(format!(
                "{} until the wave ends, and how long that is is not known: a quarter each",
                count(self.guessed, "note plays", "notes play")
            ));
        }
        let endless = self.tracks.iter().flatten().filter(|t| t.endless).count();
        if endless > 0 {
            notes.push(format!(
                "{} in which no round is like another: {MAX_TURNS} rounds",
                count(endless, "loop", "loops")
            ));
        }
        notes
    }

    /// What there is to say of the notes up to the tick `until` that nothing has ended.
    fn endless_notes(&self, until: u64) -> Option<String> {
        let held = |(part, track): (&Part, &Option<Track>)| {
            // a track that stands still does so at the note it holds
            let stands = track.as_ref().is_some_and(|t| t.stuck);
            let until = until + u64::from(stands);
            let notes = part.notes.iter();
            let held = notes.filter(|n| n.hold == Some(Hold::Wave) && n.at < until);
            held.count()
        };
        match self.parts.iter().zip(&self.tracks).map(held).sum() {
            0 => None,
            n => Some(format!(
                "{} {GOES_ON}: here for {HELD} seconds, or as long as the rest plays",
                count(n, "note goes on", "notes go on, each")
            )),
        }
    }
}

fn count(n: usize, one: &str, more: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {more}"),
    }
}

fn variable(out: &mut Vec<u8>, v: u32) {
    for shift in [21, 14, 7] {
        if v >> shift != 0 {
            out.push((v >> shift & 0x7F) as u8 | 0x80);
        }
    }
    out.push((v & 0x7F) as u8);
}

fn meta(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFF, kind];
    variable(&mut out, data.len() as u32);
    out.extend(data);
    out
}

/// A track of `events` (tick, order within the tick, message) that ends at `end`.
fn chunk(out: &mut Vec<u8>, mut events: Vec<(u64, u8, usize, Vec<u8>)>, end: u64) {
    for e in &mut events {
        e.0 = e.0.min(end);
    }
    events.sort_by_key(|e| (e.0, e.1, e.2));
    let mut body = Vec::new();
    let mut now = 0;
    for (at, _, _, message) in events {
        variable(&mut body, (at - now) as u32);
        now = at;
        body.extend(message);
    }
    variable(&mut body, (end - now) as u32);
    body.extend([0xFF, 0x2F, 0]);
    out.extend(b"MTrk");
    out.extend((body.len() as u32).to_be_bytes());
    out.extend(body);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seq;
    use crate::testing::{cseq_bytes, midi_events};

    fn with<'a>(lasts: Lasts<'a>, set: &'a [(u8, i16)]) -> Setup<'a> {
        Setup {
            name: "SONG",
            lasts,
            set,
        }
    }

    /// The song of a stream, and its events: track, tick, message.
    fn song(stream: &[u8]) -> (Song, Vec<(usize, u64, Vec<u8>)>) {
        let s = seq::read(&cseq_bytes(stream, &[])).unwrap();
        let song = write(&s, 0, &with(&|_| Wave::Unknown, &[])).unwrap();
        let (_, events) = midi_events(&song.bytes);
        (song, events)
    }

    /// Tick and key of the notes that start on `track`.
    fn notes(events: &[(usize, u64, Vec<u8>)], track: usize) -> Vec<(u64, u8)> {
        let on = |e: &&(usize, u64, Vec<u8>)| e.0 == track && e.2[0] & 0xF0 == 0x90;
        events.iter().filter(on).map(|e| (e.1, e.2[1])).collect()
    }

    fn markers(events: &[(usize, u64, Vec<u8>)]) -> Vec<(u64, String)> {
        let marker = |e: &&(usize, u64, Vec<u8>)| e.2.starts_with(&[0xFF, 6]);
        let text = |m: &[u8]| String::from_utf8_lossy(&m[3..]).into_owned();
        events
            .iter()
            .filter(marker)
            .map(|e| (e.1, text(&e.2)))
            .collect()
    }

    #[test]
    fn a_song_that_starts_over_is_written_once_and_marked() {
        // tempo 90, 96 ticks a quarter, a note before the loop, two in it
        let (song, events) = song(&[
            0xB0, 96, 0xE1, 0, 90, 60, 100, 48, 62, 100, 24, 64, 90, 24, 0x89, 0, 0, 8, 0xFF,
        ]);
        assert_eq!(notes(&events, 1), [(0, 60), (48, 62), (72, 64)]);
        assert_eq!(
            markers(&events),
            [(48, "loopStart".into()), (96, "loopEnd".into())]
        );
        assert_eq!(song.bytes[12..14], [0, 96]);
        // 666,667 microseconds a quarter
        assert!(
            events
                .iter()
                .any(|e| e.2 == [0xFF, 0x51, 3, 0x0A, 0x2C, 0x2B])
        );
        assert!(song.notes.is_empty(), "{:?}", song.notes);
        assert!(events.iter().all(|e| e.1 <= 96));
    }

    #[test]
    fn calls_and_loops_are_played_as_often_as_they_say() {
        // three times: call 0x0C (one note), wait; then the end
        let (_, events) = song(&[
            0xD4, 3, 0x8A, 0, 0, 0x0A, 0x80, 12, 0xFC, 0xFF, 60, 100, 12, 0xFD, 0xFF,
        ]);
        assert_eq!(notes(&events, 1), [(0, 60), (24, 60), (48, 60)]);
        assert!(markers(&events).is_empty());
        // an endless one is the song's loop
        let (_, events) = song(&[0xD4, 0, 60, 100, 12, 0xFC, 0xFF]);
        assert_eq!(notes(&events, 1), [(0, 60)]);
        assert_eq!(markers(&events).len(), 2);
    }

    #[test]
    fn tracks_play_side_by_side_and_the_longest_loop_counts() {
        // track 1 (at 0x11) goes round every 24 ticks, the first one every 48
        let stream = [
            0xFE, 0, 3, 0x88, 1, 0, 0, 0x11, 0xC3, 12, 60, 100, 48, 0x89, 0, 0, 8, // 0x11
            0xC1, 64, 72, 80, 24, 0x89, 0, 0, 0x11, 0xFF,
        ];
        let (song, events) = song(&stream);
        assert_eq!(notes(&events, 1), [(0, 72)], "transposed by an octave");
        assert_eq!(notes(&events, 2), [(0, 72), (24, 72)]);
        assert_eq!(markers(&events)[1].0, 48);
        assert_eq!(song.bytes[10..12], [0, 3], "the song's track and two");
        // each on a channel of its own
        assert!(events.iter().any(|e| e.0 == 2 && e.2 == [0xB1, 7, 64]));
    }

    #[test]
    fn a_track_that_starts_another_each_round_makes_the_loop() {
        // the first track starts the second (at 0x0B) every 24 ticks, which plays 12 and waits
        let stream = |waits| {
            [
                0x88, 1, 0, 0, 0x0B, 0x80, 24, 0x89, 0, 0, 0, 60, 100, 12, 0x80, waits, 0xFF,
            ]
        };
        let (_, events) = song(&stream(100));
        assert_eq!(notes(&events, 2), [(0, 60)]);
        assert_eq!(
            markers(&events),
            [(0, "loopStart".into()), (24, "loopEnd".into())]
        );
        // one that came to its end is not there to be started again
        let (_, events) = song(&stream(6));
        assert_eq!(notes(&events, 2), [(0, 60)]);
        assert!(markers(&events).is_empty());
    }

    #[test]
    fn a_track_started_again_keeps_what_it_was_set_to() {
        // the first track starts the second (at 18) twice; it transposes itself the first time
        let (_, events) = song(&[
            0xF0, 0x80, 0, 0, 0, 0x88, 1, 0, 0, 18, 0x80, 24, 0x88, 1, 0, 0, 20, 0xFF, 0xC3, 5, 60,
            100, 12, 0x80, 100, 0xFF,
        ]);
        assert_eq!(notes(&events, 2), [(0, 65), (24, 65)]);
    }

    fn ran(stream: &[u8], lasts: Lasts, set: &[(u8, i16)]) -> Song<Run> {
        let s = seq::read(&cseq_bytes(stream, &[])).unwrap();
        run(&s, 0, &with(lasts, set)).unwrap()
    }

    #[test]
    fn a_song_goes_round_once_nothing_is_left_of_what_plays_once() {
        // the first track only waits, 24 ticks a round; the second (at 11) plays 20 notes once
        let once = [
            0x88, 1, 0, 0, 11, 0x80, 24, 0x89, 0, 0, 5, 0xD4, 20, 60, 100, 48, 0xFC, 0xFF,
        ];
        let song_ = ran(&once, &|_| Wave::Unknown, &[]);
        assert_eq!((song_.bytes.end, song_.bytes.looped), (960, None));
        assert_eq!(song_.played, 20);
        let (_, events) = song(&once);
        assert_eq!(notes(&events, 2).len(), 20);
        assert!(markers(&events).is_empty());
        // with a note in its round (60, for 24 ticks) it goes on after them
        let goes_on = [
            0x88, 1, 0, 0, 12, 72, 90, 24, 0x89, 0, 0, 5, 0xD4, 20, 60, 100, 47, 0xFC, 0xFF,
        ];
        let song_ = ran(&goes_on, &|_| Wave::Unknown, &[]);
        // after 940 ticks, two of the 24s a round, so that it can be heard
        assert_eq!(song_.bytes.looped, Some((960, 1008)));
        let last = song_.bytes.acts.last().unwrap();
        assert!((1008..1056).contains(&last.tick), "{}", last.tick);
        let (_, events) = song(&goes_on);
        assert_eq!(
            markers(&events),
            [(960, "loopStart".into()), (984, "loopEnd".into())]
        );
        assert_eq!(notes(&events, 1).last(), Some(&(960, 72)));
    }

    #[test]
    fn a_note_longer_than_the_round_is_heard_to_its_end() {
        // notes that nothing waits for: one of 100 ticks before a round of 48 with one of 60
        let song_ = ran(
            &[
                0xC7, 0, 60, 100, 100, 62, 100, 60, 0x80, 48, 0x89, 0, 0, 5, 0xFF,
            ],
            &|_| Wave::Unknown,
            &[],
        );
        assert_eq!(song_.bytes.looped, Some((96, 144)));
        // and one over nothing but waiting
        let song_ = ran(
            &[0xC7, 0, 60, 100, 96, 0x80, 1, 0x89, 0, 0, 5, 0xFF],
            &|_| Wave::Unknown,
            &[],
        );
        assert_eq!((song_.bytes.end, song_.bytes.looped), (96, None));
    }

    #[test]
    fn a_very_long_note_goes_on_through_the_round() {
        // a note of 100000 ticks, and the pitch goes up and down under it
        let b = [
            0xC7, 0, 60, 100, 0x86, 0x8D, 0x20, 0xC4, 8, 0x80, 12, 0xC4, 0, 0x80, 12, 0x89, 0, 0,
            7, 0xFF,
        ];
        let song_ = ran(&b, &|_| Wave::GoesOn, &[]);
        assert_eq!(song_.bytes.looped, Some((0, 960)));
        let s = seq::read(&cseq_bytes(&b, &[])).unwrap();
        let file = write(&s, 0, &with(&|_| Wave::GoesOn, &[])).unwrap();
        let marks: Vec<u64> = (markers(&midi_events(&file.bytes).1).iter().map(|m| m.0)).collect();
        assert_eq!(marks, [0, 960]);
        // a wave that ends has long been over
        let song_ = ran(&b, &|_| Wave::Ends(1.0), &[]);
        assert_eq!((song_.bytes.end, song_.bytes.looped), (96, None));
        // one of 30 seconds is waited for
        let b = [0xC7, 0, 60, 100, 0x96, 0x40, 0x80, 12, 0x89, 0, 0, 6, 0xFF];
        let song_ = ran(&b, &|_| Wave::GoesOn, &[]);
        assert_eq!((song_.bytes.end, song_.bytes.looped), (2880, None));
    }

    #[test]
    fn what_moves_under_a_note_without_a_length_makes_the_round() {
        // notes that nothing waits for: one until its wave ends, which goes round, and the pitch
        // goes up and down under it
        let b = [
            0xC7, 0, 60, 100, 0, 0xC4, 8, 0x80, 24, 0xC4, 0, 0x80, 24, 0x89, 0, 0, 5, 0xFF,
        ];
        let song_ = ran(&b, &|_| Wave::GoesOn, &[]);
        assert_eq!(song_.bytes.looped, Some((0, 960)));
        assert!(song_.bytes.acts.last().unwrap().tick >= 1896);
        assert!(song_.notes[0].starts_with("1 note goes on until the game stops it"));
        let (marks, offs) = written(&b, &|_| Wave::GoesOn);
        assert_eq!((marks, offs), (vec![0, 960], vec![960]));
        // however short the round is
        let b = [0xC7, 0, 60, 100, 0, 0x80, 1, 0x89, 0, 0, 5, 0xFF];
        let (marks, offs) = written(&b, &|_| Wave::GoesOn);
        assert_eq!((marks, offs), (vec![0, 960], vec![960]));
        // one voice alone, which every round takes over: nothing goes on by itself
        let b = [0xB2, 1, 0xC7, 0, 60, 100, 0, 0x80, 48, 0x89, 0, 0, 4, 0xFF];
        let song_ = ran(&b, &|_| Wave::GoesOn, &[]);
        assert!(
            song_.bytes.looped.is_some() && song_.notes.is_empty(),
            "{:?}",
            song_.notes
        );
        // the track stops at such a note, and another moves on (at 15)
        let other = [
            0x88, 1, 0, 0, 12, 60, 100, 48, 0x89, 0, 0, 5, 62, 100, 0, 0xFF,
        ];
        let song_ = ran(&other, &|_| Wave::GoesOn, &[]);
        assert_eq!(song_.bytes.looped, Some((0, 48)));
        // a new one in every round is waited for as long as each is held
        let every = [0xC7, 0, 60, 100, 0, 0x80, 48, 0x89, 0, 0, 2, 0xFF];
        let song_ = ran(&every, &|_| Wave::GoesOn, &[]);
        assert_eq!(song_.bytes.looped, Some((912, 960)));
        // one that a track comes to when the others have gone round already is said too
        let late = [
            0x88, 1, 0, 0, 13, 60, 100, 0x60, 62, 100, 0, 0xFF, 0xFF, 64, 100, 48, 0x89, 0, 0, 13,
            0xFF,
        ];
        let song_ = ran(
            &late,
            &|p| {
                if p.key == 62 {
                    Wave::GoesOn
                } else {
                    Wave::Unknown
                }
            },
            &[],
        );
        assert_eq!(song_.bytes.looped, Some((96, 144)));
        assert_eq!(song_.notes.len(), 1);
        assert!(song_.notes[0].starts_with("1 note goes on"));
        // one of 480 ticks: it ends, and the pitch moves until then
        let long = [
            0xC7, 0, 60, 100, 0x83, 0x60, 0xC4, 8, 0x80, 12, 0xC4, 0, 0x80, 12, 0x89, 0, 0, 6, 0xFF,
        ];
        let song_ = ran(&long, &|_| Wave::GoesOn, &[]);
        assert_eq!((song_.bytes.end, song_.bytes.looped), (480, None));
        assert!(song_.bytes.acts.last().unwrap().tick >= 468);
    }

    /// Where the markers of the written song are, and where its notes end.
    fn written(stream: &[u8], lasts: Lasts) -> (Vec<u64>, Vec<u64>) {
        let s = seq::read(&cseq_bytes(stream, &[])).unwrap();
        let file = write(&s, 0, &with(lasts, &[])).unwrap();
        let (_, events) = midi_events(&file.bytes);
        let offs = events.iter().filter(|e| e.2[0] & 0xF0 == 0x80);
        (
            markers(&events).iter().map(|m| m.0).collect(),
            offs.map(|e| e.1).collect(),
        )
    }

    #[test]
    fn a_track_lets_go_of_what_it_plays() {
        // a note until its wave ends, which goes round; after 24 ticks `what`, and 24 more
        let after = |what: &[u8]| {
            let b = [&[0xC7, 0, 60, 100, 0, 0x80, 24], what, &[0x80, 24, 0xFF]].concat();
            let song_ = ran(&b, &|_| Wave::GoesOn, &[]);
            assert!(song_.notes.is_empty(), "{:?}", song_.notes);
            assert_eq!((song_.bytes.end, song_.bytes.looped), (48, None));
            written(&b, &|_| Wave::GoesOn).1
        };
        assert_eq!(after(&[]), [48]);
        for lets_go in [[0xC8, 1], [0xC8, 0], [0xB2, 1], [0xDD, 2], [0xDD, 3]] {
            assert_eq!(after(&lets_go), [24], "{lets_go:?}");
        }
        for goes_on in [[0xB2, 0], [0xDD, 1], [0xC1, 0]] {
            assert_eq!(after(&goes_on), [48], "{goes_on:?}");
        }
        // one with a length too; the song is over with its track
        let b = [0xC7, 0, 60, 100, 100, 0x80, 24, 0xFF];
        assert_eq!(ran(&b, &|_| Wave::Unknown, &[]).bytes.end, 24);
        assert_eq!(written(&b, &|_| Wave::Unknown).1, [24]);
        // a track started anew (at 15) lets go as well
        let b = [
            0x88, 1, 0, 0, 15, 0x80, 24, 0x88, 1, 0, 0, 20, 0x80, 24, 0xFF, 0xC7, 0, 60, 100, 0,
            0x80, 48, 0xFF,
        ];
        assert_eq!(written(&b, &|_| Wave::GoesOn).1, [24]);
        // one voice alone: the next note takes it over
        let b = [
            0xB2, 1, 0xC7, 0, 60, 100, 0, 0x80, 12, 62, 100, 48, 0x80, 12, 64, 100, 12, 0x80, 24,
            0xFF,
        ];
        assert_eq!(written(&b, &|_| Wave::GoesOn).1, [12, 24, 36]);
        // muted, it takes over nothing
        let b = [0xC8, 1, 60, 100, 12, 0xDD, 1, 62, 100, 12, 0xFF];
        assert_eq!(written(&b, &|_| Wave::Unknown).1, [24]);
    }

    #[test]
    fn rounds_go_together_only_where_that_can_be_heard() {
        // 6912 and (at 14) 6144 ticks: together only after 9 minutes and a half
        let two = [
            0x88, 1, 0, 0, 14, 60, 100, 0xB6, 0, 0x89, 0, 0, 5, 0xFF, 62, 100, 0xB0, 0, 0x89, 0, 0,
            14, 0xFF,
        ];
        let song_ = ran(&two, &|_| Wave::Unknown, &[]);
        assert_eq!(song_.bytes.looped, Some((0, 6912)));
        assert_eq!(written(&two, &|_| Wave::Unknown).0, [0, 6912]);
        // 17280 and (at 24) 11520 ticks, 6 minutes together: slower in the last bar only
        let slows = [
            0x88, 1, 0, 0, 24, 0xE1, 0, 120, 60, 100, 0x81, 0x85, 0x40, 0xE1, 0, 80, 62, 100, 0x81,
            0x40, 0x89, 0, 0, 5, 64, 100, 0xDA, 0, 0x89, 0, 0, 24, 0xFF,
        ];
        let song_ = ran(&slows, &|_| Wave::Unknown, &[]);
        assert_eq!(song_.bytes.looped, Some((0, 34_560)));
        // the first two, faster in the last bar: still too long
        let hurries = [
            0x88, 1, 0, 0, 23, 0xE1, 0, 120, 60, 100, 0xB4, 0x40, 0xE1, 0, 200, 62, 100, 0x81,
            0x40, 0x89, 0, 0, 5, 64, 100, 0xB0, 0, 0x89, 0, 0, 23, 0xFF,
        ];
        let song_ = ran(&hurries, &|_| Wave::Unknown, &[]);
        assert_eq!(song_.bytes.looped, Some((0, 6912)));
    }

    #[test]
    fn a_value_past_a_byte_is_what_the_track_keeps_of_it() {
        // the volume and the pitch by variable 0, which nothing sets
        let (song, events) = song(&[0xA1, 0xC1, 0, 0xA1, 0xC4, 0, 60, 100, 48, 0xFF]);
        assert_eq!(song.played, 1);
        let last = |kind: u8, n: Option<u8>| {
            let is = |m: &[u8]| m[0] & 0xF0 == kind && n.is_none_or(|n| m[1] == n);
            events.iter().rfind(|e| is(&e.2)).unwrap().2.clone()
        };
        assert_eq!(last(0xB0, Some(7))[2], 127);
        // -1 of 128 down
        assert_eq!(last(0xE0, None)[1..], [64, 63]);
        assert_eq!(
            [kept(0xC1, 256), kept(0xC4, 255), kept(0xC5, 300)],
            [0, -1, 300]
        );
    }

    #[test]
    fn tracks_with_rounds_of_their_own_go_round_together() {
        // 36 ticks and (at 12) 48 ticks: together after 144
        let two = [
            0x88, 1, 0, 0, 12, 60, 100, 36, 0x89, 0, 0, 5, 62, 100, 48, 0x89, 0, 0, 12, 0xFF,
        ];
        let song_ = ran(&two, &|_| Wave::Unknown, &[]);
        assert_eq!(song_.bytes.looped, Some((0, 144)));
        let (_, events) = song(&two);
        assert_eq!(markers(&events)[1].0, 144);
        assert_eq!((notes(&events, 1).len(), notes(&events, 2).len()), (4, 3));
        // 47 and 48 would take too long: the longer one counts
        let mut two = two;
        two[7] = 47;
        let song_ = ran(&two, &|_| Wave::Unknown, &[]);
        assert_eq!(song_.bytes.looped, Some((0, 48)));
    }

    #[test]
    fn a_note_whose_wave_goes_round_holds_its_track() {
        let stream = [60, 100, 0, 62, 100, 12, 0xFF];
        let song_ = ran(&stream, &|_| Wave::GoesOn, &[]);
        // ten seconds of it, and the next one never comes
        assert_eq!((song_.played, song_.bytes.end), (1, 960));
        assert!(song_.bytes.acts.iter().all(|a| a.what != What::End));
        assert!(song_.notes[0].contains("until the game stops it"));
        let s = seq::read(&cseq_bytes(&stream, &[])).unwrap();
        let file = write(&s, 0, &with(&|_| Wave::GoesOn, &[])).unwrap();
        let (_, events) = midi_events(&file.bytes);
        assert_eq!(notes(&events, 1), [(0, 60)]);
        assert!(events.iter().any(|e| e.1 == 960 && e.2[0] == 0x80));
        // where notes do not wait, the track goes on
        let on = [&[0xC7, 0][..], &stream, &[0x80, 24, 0xFF]].concat();
        let song_ = ran(&on, &|_| Wave::GoesOn, &[]);
        assert_eq!(song_.played, 2);
        // one that nothing plays takes a tick, or as long as what else sounds of its track
        let after = |stream: &[u8]| {
            let song_ = ran(stream, &|_| Wave::Nothing, &[]);
            assert!(song_.notes.is_empty());
            let mut acts = song_.bytes.acts.iter().rev();
            let last = acts.find(|a| matches!(a.what, What::Note { .. }));
            last.unwrap().tick
        };
        assert_eq!(after(&stream), 1);
        let others = [0xC7, 0, 48, 100, 30, 0xC7, 1, 60, 100, 0, 62, 100, 12, 0xFF];
        assert_eq!(after(&others), 30);
    }

    #[test]
    fn what_is_heard_is_what_the_midi_file_has() {
        // variable 0 at 1: two notes in a round (at 21); at 2: three, and the end (at 30)
        let mut b = vec![0xF0, 0x90, 0, 0, 1, 0xA2, 0x89, 0, 0, 21];
        b.extend([0xF0, 0x90, 0, 0, 2, 0xA2, 0x89, 0, 0, 30, 0xFF]);
        b.extend([60, 100, 4, 62, 100, 4, 0x89, 0, 0]);
        b.push(21);
        b[19] = b.len() as u8;
        b.extend([60, 100, 4, 62, 100, 4, 64, 100, 4, 0xFF]);
        let (file, _) = song(&b);
        let song_ = ran(&b, &|_| Wave::Unknown, &[]);
        assert_eq!((song_.played, song_.notes), (file.played, file.notes));
        assert_eq!(file.played, 3);
        // a question asked in every round is one
        let asks = [0xF0, 0x90, 0, 0, 1, 60, 100, 48, 0x89, 0, 0, 0, 0xFF];
        let song_ = ran(&asks, &|_| Wave::Unknown, &[]);
        assert_eq!(song_.notes, song(&asks).0.notes);
        assert!(song_.notes[0].starts_with("1 decision"));
    }

    #[test]
    fn a_choice_by_chance_is_the_middle_and_said() {
        // variable 0 = at random up to 3; a note of random length
        let song_ = ran(
            &[0xF0, 0x86, 0, 0, 3, 0xA0, 60, 100, 0, 10, 0, 20, 0xFF],
            &|_| Wave::Unknown,
            &[],
        );
        assert_eq!(song_.notes.len(), 1);
        assert!(song_.notes[0].starts_with("1 value the game picks at random"));
    }

    #[test]
    fn a_mute_the_console_does_not_know_is_none() {
        let played = |value: u8, high: u8| {
            let muted = [0xA1, 0xDD, 0, 60, 100, 48, 0xFF];
            let v = i16::from_be_bytes([high, value]);
            ran(&muted, &|_| Wave::Unknown, &[(0, v)]).played
        };
        assert_eq!([played(0, 0), played(1, 0), played(3, 0)], [1, 0, 0]);
        assert_eq!([played(4, 0), played(255, 255)], [1, 1]);
    }

    #[test]
    fn dials_move_over_time_and_a_later_turn_ends_the_way() {
        // volume to 0 over 4 ticks, after two of them 100 at once
        let (_, events) = song(&[
            0xC1, 8, 0xA3, 0xC1, 0, 0, 4, 0x80, 2, 0xC1, 100, 0x80, 8, 0xFF,
        ]);
        let volume: Vec<(u64, u8)> = (events.iter())
            .filter(|e| e.2.starts_with(&[0xB0, 7]))
            .map(|e| (e.1, e.2[2]))
            .collect();
        assert_eq!(volume, [(0, 127), (0, 8), (1, 6), (2, 4), (2, 100)]);
    }

    #[test]
    fn what_a_game_decides_is_said() {
        // a note of random length; variable 3 compared (unset), a jump on it, a note
        let (song, events) = song(&[
            0xA0, 60, 100, 0, 10, 0, 20, 0xF0, 0x90, 3, 0, 1, 0xA2, 0x89, 0, 0, 0x14, 62, 100, 5,
            0xFF,
        ]);
        assert_eq!(notes(&events, 1), [(0, 60), (15, 62)]);
        assert_eq!(song.notes.len(), 2, "{:?}", song.notes);
        // a note as long as its wave: known, and not
        let s = seq::read(&cseq_bytes(&[60, 100, 0, 62, 1, 1, 0xFF], &[])).unwrap();
        let one = |p: Played| match p.key {
            60 => Wave::Ends(1.0),
            _ => Wave::Unknown,
        };
        let known = write(&s, 0, &with(&one, &[])).unwrap();
        assert_eq!(
            notes(&midi_events(&known.bytes).1, 1),
            [(0, 60), (96, 62)],
            "a second at 120 beats"
        );
        let guessed = write(&s, 0, &with(&|_| Wave::Unknown, &[])).unwrap();
        assert_eq!(notes(&midi_events(&guessed.bytes).1, 1)[1].0, 48);
        assert!(guessed.notes[0].contains("until the wave ends"));
    }

    #[test]
    fn a_song_that_waits_for_the_game_is_written_for_what_plays_most() {
        // variable 0 against 0 (one note) and 1 (two notes), else round and round
        let mut b = vec![0xF0, 0x90, 0, 0, 0, 0xA2, 0x89, 0, 0, 0];
        b.extend([0xF0, 0x90, 0, 0, 1, 0xA2, 0x89, 0, 0, 0]);
        b.extend([0x80, 1, 0x89, 0, 0, 0]);
        // where both parts start
        let one = b.len() as u8;
        b.extend([60, 100, 4, 0xFF]);
        let two = b.len() as u8;
        b.extend([62, 100, 4, 64, 100, 4, 0xFF]);
        (b[9], b[19]) = (one, two);
        let (song_, events) = song(&b);
        assert_eq!(notes(&events, 1), [(0, 62), (4, 64)]);
        assert_eq!(
            song_.notes,
            [
                "the game picks what it plays by variable 0: this is for 1, the sequence also asks for 0"
            ]
        );
        let s = seq::read(&cseq_bytes(&b, &[])).unwrap();
        let zero = write(&s, 0, &with(&|_| Wave::Unknown, &[(0, 0)])).unwrap();
        assert_eq!((zero.played, zero.notes.len()), (1, 0));
        assert_eq!(notes(&midi_events(&zero.bytes).1, 1), [(0, 60)]);
    }

    #[test]
    fn programs_past_127_and_the_other_banks_have_places_of_their_own() {
        assert_eq!(place(0, 5), (0, 5));
        assert_eq!(place(0, 300), (2, 44));
        assert_eq!(place(3, 128), (97, 0));
        let (_, events) = song(&[0x81, 0x82, 0x2C, 0xB6, 1, 60, 100, 4, 0xFF]);
        let of = |status: u8| -> Vec<Vec<u8>> {
            let mut all = events.iter().filter(|e| e.0 == 1).map(|e| e.2.clone());
            all.by_ref().filter(|m| m[0] == status).collect()
        };
        assert_eq!(of(0xC0), [[0xC0, 44], [0xC0, 44]]);
        assert!(of(0xB0).contains(&vec![0xB0, 0, 2]) && of(0xB0).contains(&vec![0xB0, 0, 34]));
    }

    #[test]
    fn a_jump_run_twice_is_no_loop_of_the_song() {
        // two calls of a part with a jump on to its next command
        let (_, events) = song(&[
            0x8A, 0, 0, 9, 0x8A, 0, 0, 9, 0xFF, 60, 100, 12, 0x89, 0, 0, 16, 64, 100, 12, 0xFD,
            0xFF,
        ]);
        let want = [(0, 60), (12, 64), (24, 60), (36, 64)];
        assert_eq!(notes(&events, 1), want);
        assert!(markers(&events).is_empty());
        // the same in a loop of two rounds
        let (_, events) = song(&[0xD4, 2, 60, 100, 12, 0x89, 0, 0, 9, 64, 100, 12, 0xFC, 0xFF]);
        assert_eq!(notes(&events, 1), want);
        assert!(markers(&events).is_empty());
    }

    #[test]
    fn a_loop_counted_by_a_variable_ends_as_it_says() {
        // variable 0 from 0: at 3 out of the loop, else a note, one more, and back
        let (counted, events) = song(&[
            0xF0, 0x80, 0, 0, 0, 0xF0, 0x91, 0, 0, 3, 0xA2, 0x89, 0, 0, 27, 60, 100, 12, 0xF0,
            0x81, 0, 0, 1, 0x89, 0, 0, 5, 72, 100, 12, 0xFF,
        ]);
        assert_eq!(notes(&events, 1), [(0, 60), (12, 60), (24, 60), (36, 72)]);
        assert!(markers(&events).is_empty() && counted.notes.is_empty());
        // counted on and on, but nothing asks: that is the song's loop
        let count = [60, 100, 12, 0xF0, 0x81, 0, 0, 1];
        let from = [&[0xF0, 0x80, 0, 0, 0][..], &count].concat();
        let (_, events) = song(&[&from[..], &[0x89, 0, 0, 5, 0xFF]].concat());
        assert_eq!((notes(&events, 1).len(), markers(&events).len()), (1, 2));
        // and with a question whose answer never comes round again
        let (long, events) =
            song(&[&from[..], &[0xF0, 0x90, 0, 0, 0, 0x89, 0, 0, 5, 0xFF]].concat());
        assert_eq!(notes(&events, 1).len(), MAX_TURNS);
        assert!(long.notes[0].contains("256 rounds"), "{:?}", long.notes);
    }

    #[test]
    fn a_loop_starts_over_when_what_it_asks_for_is_as_before() {
        // variable 0 anew in each round, transposed by it, then one more: nobody asks for that
        let (_, events) = song(&[
            0xD4, 0, 0xF0, 0x80, 0, 0, 5, 0xA1, 0xC3, 0, 60, 100, 12, 0xF0, 0x81, 0, 0, 1, 0xFC,
            0xFF,
        ]);
        assert_eq!(notes(&events, 1), [(0, 65)]);
        assert_eq!(markers(&events)[1].0, 12);
        // asked for first, then turned over (^ 1): every second round is the same
        let (_, events) = song(&[
            0xF0, 0x80, 0, 0, 0, 0xD4, 0, 0xA1, 0xC3, 0, 60, 100, 12, 0xF0, 0x89, 0, 0, 1, 0xFC,
            0xFF,
        ]);
        assert_eq!(notes(&events, 1), [(0, 60), (12, 61)]);
        assert_eq!(markers(&events)[1].0, 24);
        // the game is told how many rounds were played
        let (_, events) = song(&[
            0xF0, 0x80, 0, 0, 0, 0xD4, 0, 0xA1, 0xF0, 0xE0, 0, 0xF0, 0x81, 0, 0, 1, 60, 100, 12,
            0xFC, 0xFF,
        ]);
        assert_eq!(notes(&events, 1), [(0, 60)]);
        assert_eq!(markers(&events)[1].0, 12);
    }

    #[test]
    fn a_track_that_waits_for_another_goes_on() {
        // the second track (at 20) waits until the first sets variable 0 to 1, at tick 24
        let (_, events) = song(&[
            0x88, 1, 0, 0, 20, 0xF0, 0x80, 0, 0, 0, 0x80, 24, 0xF0, 0x80, 0, 0, 1, 0x80, 24, 0xFF,
            0xF0, 0x90, 0, 0, 1, 0xA2, 0x89, 0, 0, 36, 0x80, 6, 0x89, 0, 0, 20, 72, 100, 12, 0xFF,
        ]);
        assert_eq!(notes(&events, 2), [(24, 72)]);
        assert!(markers(&events).is_empty());
    }

    #[test]
    fn a_track_that_waits_for_a_looping_one_goes_on() {
        // the first track counts variable 0 up each round; the second (at 22) asks for it every
        // 6 ticks until it is 3
        let (_, events) = song(&[
            0xF0, 0x80, 0, 0, 0, 0x88, 1, 0, 0, 22, 60, 100, 12, 0xF0, 0x81, 0, 0, 1, 0x89, 0, 0,
            10, 0x80, 6, 0xF0, 0x94, 0, 0, 3, 0xA2, 0x89, 0, 0, 22, 72, 100, 12, 0xFF,
        ]);
        assert_eq!(notes(&events, 2), [(36, 72)]);
        assert_eq!(markers(&events).len(), 2);
    }

    #[test]
    fn a_round_under_another_transposition_or_tie_is_another_round() {
        // transposed by 5 after its first note, for good: the second round repeats
        let (_, events) = song(&[60, 100, 12, 0xC3, 5, 62, 100, 12, 0x89, 0, 0, 0, 0xFF]);
        assert_eq!(notes(&events, 1), [(0, 60), (12, 67), (24, 65), (36, 67)]);
        let at = |events| -> Vec<u64> { markers(events).iter().map(|m| m.0).collect() };
        assert_eq!(at(&events), [24, 48]);
        // transposed anew before its first note, every round is the same
        let (_, events) = song(&[
            0xC3, 5, 60, 100, 12, 0xC3, 0, 62, 100, 12, 0x89, 0, 0, 0, 0xFF,
        ]);
        assert_eq!(at(&events), [0, 24]);
        // a note on a condition that the first round starts with and the later ones do not
        let (_, events) = song(&[
            0xA2, 60, 100, 12, 62, 100, 12, 0xF0, 0x90, 0, 0, 5, 0x89, 0, 0, 0, 0xFF,
        ]);
        assert_eq!(notes(&events, 1), [(0, 60), (12, 62), (24, 62)]);
        assert_eq!(at(&events), [24, 36]);
    }

    #[test]
    fn notes_of_one_tick_keep_the_programs_before_them() {
        let layers = |key| {
            song(&[
                0xC7, 0, 0x81, 1, 60, 100, 12, 0x81, 2, key, 100, 12, 0x80, 12, 0xFF,
            ])
        };
        let (two, events) = layers(64);
        let first: Vec<&[u8]> = (events.iter())
            .filter(|e| e.0 == 1 && matches!(e.2[0], 0x90 | 0xC0))
            .map(|e| &e.2[..2])
            .collect();
        assert_eq!(first, [[0xC0, 1], [0x90, 60], [0xC0, 2], [0x90, 64]]);
        assert!(two.notes.is_empty());
        let (one, events) = layers(60);
        assert_eq!(notes(&events, 1), [(0, 60)]);
        assert!(one.notes[0].contains("same key"), "{:?}", one.notes);
    }

    #[test]
    fn a_way_goes_on_when_its_partner_is_turned() {
        // pan to 0 over 4 ticks; at tick 8 the initial pan to 74
        let (_, events) = song(&[0xA3, 0xC0, 0, 0, 4, 0x80, 8, 0xDC, 74, 60, 100, 4, 0xFF]);
        let pan: Vec<(u64, u8)> = (events.iter())
            .filter(|e| e.2.starts_with(&[0xB0, 10]))
            .map(|e| (e.1, e.2[2]))
            .collect();
        assert_eq!(pan, [(1, 48), (2, 32), (3, 16), (4, 0), (8, 10)]);
    }

    #[test]
    fn what_midi_has_nothing_for_is_said() {
        for (stream, says) in [
            (&[0xCC, 1, 0xCA, 100][..], "volume and pan modulation"),
            (&[0xCC, 0, 0xCA, 100], ""),
            // a release of 0 is the slowest, 255 the bank's own
            (&[0xD3, 0], "envelopes"),
            (&[0xD3, 1], "envelopes"),
            (&[0xD3, 255], ""),
            (&[0xB5, 0], ""),
            (&[0xB5, 1], "filters"),
        ] {
            let (song, _) = song(&[stream, &[60, 100, 4, 0xFF]].concat());
            assert_eq!(song.notes.is_empty(), says.is_empty(), "{stream:?}");
            assert!(song.notes.iter().all(|n| n.contains(says)), "{stream:?}");
        }
    }

    #[test]
    fn a_tie_holds_its_note_until_the_track_ends() {
        let ends = |stream: &[u8]| -> Vec<u64> {
            let (_, events) = song(stream);
            let off = events.iter().filter(|e| e.2[0] == 0x80);
            off.map(|e| e.1).collect()
        };
        assert_eq!(ends(&[0xC8, 0, 24, 100, 12, 0x80, 72, 0xFF]), [12]);
        assert_eq!(ends(&[0xC8, 1, 24, 100, 12, 0x80, 72, 0xFF]), [84]);
        assert_eq!(
            ends(&[0xC8, 1, 24, 100, 12, 0x80, 8, 0xC8, 0, 0x80, 8, 0xFF]),
            [20]
        );
        // over a loop without end: ten seconds of it
        let round = [0xC8, 1, 24, 100, 12, 0xD4, 0, 0x80, 30, 0xFC, 0xFF];
        assert_eq!(ends(&round), [12 + 960]);
    }

    #[test]
    fn sequences_that_never_end_or_play_on_stop() {
        // a jump to itself
        let (_, events) = song(&[0x89, 0, 0, 0, 0xFF]);
        assert!(notes(&events, 1).is_empty());
        // a loop in a loop in a loop …
        let mut stream = [0xD4, 255].repeat(9);
        stream.extend([0x80, 1]);
        stream.extend([0xFC].repeat(9));
        stream.push(0xFF);
        let s = seq::read(&cseq_bytes(&stream, &[])).unwrap();
        assert!(write(&s, 0, &with(&|_| Wave::Unknown, &[])).is_err());
        // two tracks that start each other for ever
        let each_other = [
            0x88, 1, 0, 0, 9, 0x89, 0, 0, 5, 0x88, 0, 0, 0, 0, 0x89, 0, 0, 5, 0xFF,
        ];
        let each_other = cseq_bytes(&each_other, &[]);
        assert!(
            write(
                &seq::read(&each_other).unwrap(),
                0,
                &with(&|_| Wave::Unknown, &[])
            )
            .is_err()
        );
        // a call without an end, a return and a loop's end without a start
        song(&[0x8A, 0, 0, 0, 0xFF]);
        song(&[0xFD, 0xFC, 0xFF]);
    }
}
