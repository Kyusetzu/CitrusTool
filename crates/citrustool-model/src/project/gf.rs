//! What a GF model ([`gfmodel`]) takes from the files beside it: its fragment shaders and its
//! textures. Many in one archive have the same name and another content, so a name alone does
//! not tell which one is meant; the place does:
//!
//! - in the same entry of the archive the one with the most levels in common with the model,
//!   which is its own pack where it has one;
//! - else in the entries that follow, up to the next model: there a Pokémon's textures lie;
//! - else, for the blocks of the maps, in another archive of the same folder: the first entry
//!   that holds every name the model asks for.

use std::sync::Arc;

use citrustool_archive::{address, gfmodel as pack};

use super::*;
use crate::gfanim;
use crate::gfmodel::{Shader, Wants};

/// What was found beside a model, by name.
#[derive(Debug, Default)]
pub(super) struct Beside {
    pub shaders: BTreeMap<String, Shader>,
    /// GF textures as their files are.
    pub textures: BTreeMap<String, Vec<u8>>,
    /// What to say of where it was found.
    pub note: Option<String>,
}

/// An entry of an archive, and the names of the shaders and textures that lie loose in it.
#[derive(Debug)]
pub(super) struct Entry {
    at: String,
    has: Wants,
}

/// The entries with loose shaders or textures of the archives looked through so far, by file,
/// each for the size and time the file had then.
pub(super) type Entries = HashMap<String, ((u64, Option<std::time::SystemTime>), Arc<Vec<Entry>>)>;

/// What a file is for a model, by its first bytes.
enum Part {
    Shader(String),
    Texture(String),
}

/// How many first bytes [`part`] needs to see the name.
const TELLS: usize = 0x80;

fn part(head: &[u8]) -> Option<Part> {
    if let Some(name) = gfmodel::fragment_shader(head) {
        return Some(Part::Shader(name));
    }
    gftex::name(head).map(Part::Texture)
}

/// How many levels two addresses have in common, from the file on.
fn shared(a: &str, b: &str) -> usize {
    (a.split(address::JOIN).zip(b.split(address::JOIN)))
        .take_while(|(a, b)| a == b)
        .count()
}

/// Shows `visit` the motions, and packs of them, in the plain bytes of what is at `at`, at any
/// depth.
fn motions_in(at: &str, bytes: &[u8], visit: &mut dyn FnMut(&str, &[u8])) {
    if gfanim::is_motions(bytes, bytes.len() as u64) {
        return visit(at, bytes);
    }
    members::walk_in(at, bytes, &mut |m| {
        if !gfanim::is_motions(m.head, m.len) {
            return members::Step::Enter;
        }
        if !m.whole {
            return members::Step::Whole;
        }
        visit(m.address, m.head);
        members::Step::Skip
    });
}

fn motions_of(at: &str, bytes: &[u8]) -> Vec<AnimationInfo> {
    together(at, gfanim::animations(at, bytes).unwrap_or_default())
}

/// The name the pack around it gives the GF model at `path`.
pub(super) fn name(path: &str) -> Option<String> {
    let (_, last) = path.rsplit_once(address::JOIN)?;
    last.strip_prefix("models/").map(str::to_string)
}

/// A search for what a model wants.
struct Search<'a> {
    /// The model's address.
    path: &'a str,
    wants: &'a Wants,
    /// Each with how much its address has in common with the model's.
    shaders: BTreeMap<String, (usize, Shader)>,
    textures: BTreeMap<String, (usize, Vec<u8>)>,
}

impl Search<'_> {
    fn complete(&self) -> bool {
        self.shaders.len() == self.wants.shaders.len()
            && self.textures.len() == self.wants.textures.len()
    }

    /// Whether what lies at `at` and starts as `head` is wanted and closer than what is there.
    fn wanted(&self, at: &str, head: &[u8]) -> bool {
        let common = shared(at, self.path);
        let closer = |had: Option<usize>| had.is_none_or(|had| common > had);
        match part(head) {
            Some(Part::Shader(n)) => {
                self.wants.shaders.contains(&n) && closer(self.shaders.get(&n).map(|s| s.0))
            }
            Some(Part::Texture(n)) => {
                self.wants.textures.contains(&n) && closer(self.textures.get(&n).map(|t| t.0))
            }
            None => false,
        }
    }

    fn take(&mut self, at: &str, bytes: &[u8]) {
        let common = shared(at, self.path);
        match part(bytes) {
            Some(Part::Shader(n)) => {
                if let Some(shader) = gfmodel::shader(bytes) {
                    self.shaders.insert(n, (common, shader));
                }
            }
            Some(Part::Texture(n)) => {
                self.textures.insert(n, (common, bytes.to_vec()));
            }
            None => {}
        }
    }

    /// Looks through the plain bytes of what is at `at`, at any depth.
    fn look(&mut self, at: &str, bytes: &[u8]) {
        if self.wanted(at, bytes) {
            self.take(at, bytes);
        }
        members::walk_in(at, bytes, &mut |m| {
            if part(m.head).is_none() {
                return members::Step::Enter;
            }
            if !self.wanted(m.address, m.head) {
                return members::Step::Skip;
            }
            if !m.whole {
                return members::Step::Whole;
            }
            self.take(m.address, m.head);
            members::Step::Skip
        });
    }
}

impl ModelProject {
    /// The GF model whose plain bytes are `bytes`, under the name its pack gives it and with the
    /// shaders beside it.
    pub(super) fn gf_model(&self, path: &str, bytes: &[u8]) -> Result<Model, ModelError> {
        let beside = self.gf_beside(path, bytes, &[])?;
        let mut model = gfmodel::model(bytes, &beside.shaders)?;
        if let Some(name) = name(path) {
            model.name = name;
        }
        model.notes.extend(beside.note);
        Ok(model)
    }

    /// What the GF model at `path`, whose plain bytes are `bytes`, takes from beside it, and the
    /// `more` textures its motions switch to.
    pub(super) fn gf_beside(
        &self,
        path: &str,
        bytes: &[u8],
        more: &[String],
    ) -> Result<Beside, ModelError> {
        let own = gfmodel::wants(bytes)?;
        let mut wants = own.clone();
        wants.textures.extend(more.iter().cloned());
        let mut search = Search {
            path,
            wants: &wants,
            shaders: BTreeMap::new(),
            textures: BTreeMap::new(),
        };
        let mut note = None;
        if let Some(entry) = self.gf_entry(path) {
            if let Some(bytes) = self.gf_plain(&entry)? {
                search.look(&entry, &bytes);
            }
            if !search.complete() {
                self.after(path, &mut |at, bytes| {
                    search.look(&at, &bytes);
                    !search.complete()
                });
            }
            if own != Wants::default()
                && search.shaders.is_empty()
                && search.textures.is_empty()
                && let Some((at, of)) = self.gf_elsewhere(path, &own)
                && let Some(bytes) = self.member_bytes(&at)?
            {
                search.look(&at, &bytes);
                if of > 1 {
                    let at = romfs_path(&at);
                    note = Some(format!(
                        "its textures and shaders are those of {at}, the first of {of} entries \
                         that have all of them"
                    ));
                }
            }
        }
        Ok(Beside {
            shaders: (search.shaders.into_iter())
                .map(|(n, (_, s))| (n, s))
                .collect(),
            textures: (search.textures.into_iter())
                .map(|(n, (_, t))| (n, t))
                .collect(),
            note,
        })
    }

    /// The motions that lie beside the GF model at `path`: in its entry those with the most levels
    /// in common with it, else all of the entries that follow, up to the next model.
    pub(super) fn gf_motions(&self, path: &str) -> Vec<AnimationInfo> {
        let mut out = Vec::new();
        let Some(entry) = self.gf_entry(path) else {
            return out;
        };
        if let Ok(Some(bytes)) = self.gf_plain(&entry) {
            let mut closest = 0;
            motions_in(&entry, &bytes, &mut |at, bytes| {
                let common = shared(at, path);
                if common > closest {
                    closest = common;
                    out.clear();
                }
                if common == closest {
                    out.extend(motions_of(at, bytes));
                }
            });
        }
        if out.is_empty() {
            self.after(path, &mut |at, bytes| {
                motions_in(&at, &bytes, &mut |at, bytes| {
                    out.extend(motions_of(at, bytes))
                });
                true
            });
        }
        out
    }

    /// What of the archive the model at `path` is in belongs together: the entry of a GARC, all
    /// of any other container.
    fn gf_entry(&self, path: &str) -> Option<String> {
        if !members::is_member(&self.root, path) {
            return None;
        }
        let place = address::split(path)?;
        if !self.is_garc(&place.file) {
            return Some(place.file);
        }
        Some(address::join(&address::Path {
            file: place.file,
            segments: vec![place.segments.first()?.clone()],
        }))
    }

    /// The plain bytes of what [`Self::gf_entry`] gives.
    fn gf_plain(&self, entry: &str) -> Result<Option<Vec<u8>>, ModelError> {
        if entry.contains(address::JOIN) {
            return self.member_bytes(entry);
        }
        Ok(self.top_plain(entry)?.map(|b| b.to_vec()))
    }

    fn is_garc(&self, file: &str) -> bool {
        use std::io::Read;
        let mut magic = [0; 4];
        std::fs::File::open(self.root.join(file))
            .and_then(|mut f| f.read_exact(&mut magic))
            .is_ok_and(|()| magic == *b"CRAG")
    }

    /// The first entry of another archive of the same folder that holds all the model at `path`
    /// wants, the archive with the closest number first, and how many of that archive do.
    fn gf_elsewhere(&self, path: &str, wants: &Wants) -> Option<(String, usize)> {
        let file = address::top(path);
        let (folder, own) = file.rsplit_once('/')?;
        let number = |name: &str| name.parse::<i64>().ok();
        let mut others: Vec<(i64, String)> = std::fs::read_dir(self.root.join(folder))
            .ok()?
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|name| name != own)
            .filter_map(|name| Some(((number(&name)? - number(own)?).abs(), name)))
            .collect();
        others.sort();
        for (_, name) in others {
            let entries = self.gf_entries(&format!("{folder}/{name}"));
            let mut all = entries.iter().filter(|e| {
                wants.shaders.is_subset(&e.has.shaders) && wants.textures.is_subset(&e.has.textures)
            });
            if let Some(first) = all.next() {
                return Some((first.at.clone(), 1 + all.count()));
            }
        }
        None
    }

    /// The entries of the archive `file` with loose shaders or textures, looked through once.
    fn gf_entries(&self, file: &str) -> Arc<Vec<Entry>> {
        let Some(state) = std::fs::metadata(self.root.join(file))
            .ok()
            .map(|m| (m.len(), m.modified().ok()))
        else {
            return Arc::default();
        };
        let mut known = self.gf.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, entries)) = known.get(file)
            && *at == state
        {
            return entries.clone();
        }
        let mut entries: Vec<Entry> = Vec::new();
        if self.is_garc(file) {
            let mut see = |m: &members::Seen| {
                // a pack tells by all of its names
                if !m.whole && pack::head_len(m.head).is_some_and(|n| n > m.head.len()) {
                    return members::Step::More;
                }
                // what lies in a model's own pack is that model's
                if pack::is_model_pack(m.head, m.len) {
                    return members::Step::Skip;
                }
                let is_part = gfmodel::is_shader(m.head) || gftex::is_texture(m.head) == Some(true);
                if !is_part {
                    return members::Step::Enter;
                }
                if m.short && !m.whole && m.head.len() < TELLS {
                    return members::Step::More;
                }
                let mut place = m.address.splitn(3, address::JOIN);
                let (Some(file), Some(entry)) = (place.next(), place.next()) else {
                    return members::Step::Skip;
                };
                let at = format!("{file}{}{entry}", address::JOIN);
                if entries.last().is_none_or(|e| e.at != at) {
                    let has = Wants::default();
                    entries.push(Entry { at, has });
                }
                let has = &mut entries.last_mut().expect("just added").has;
                match part(m.head) {
                    Some(Part::Shader(n)) => has.shaders.insert(n),
                    Some(Part::Texture(n)) => has.textures.insert(n),
                    None => false,
                };
                members::Step::Skip
            };
            // an archive that does not read has no entries to offer
            let _ = members::walk(&self.root, file, &mut see);
        }
        let entries = Arc::new(entries);
        known.insert(file.to_string(), (state, entries.clone()));
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{gf_anim, gf_anim_bones, gf_anims, gf_model, gf_shader, project};
    use citrustool_archive::testing::garc_bytes;

    fn texture(name: &str, shade: u8) -> Vec<u8> {
        let format = pica::Format::Rgba8;
        let mut b = citrustool_texture::testing::gftex_bytes(name, 8, 8, format, 1);
        b[0x80..0x80 + 8 * 8 * 4].fill(shade);
        b
    }

    fn opened(files: &[(&str, Vec<Vec<u8>>)]) -> (tempfile::TempDir, ModelProject) {
        let files = files.iter().map(|(at, entries)| (*at, garc(entries)));
        let dir = project(&files.collect());
        let project = ModelProject::open(dir.path()).unwrap();
        (dir, project)
    }

    fn garc(entries: &[Vec<u8>]) -> Vec<u8> {
        let entries: Vec<_> = entries.iter().map(|b| vec![(0, b.clone(), 0)]).collect();
        garc_bytes(0x0400, 4, &entries)
    }

    fn pack_bytes(magic: &[u8; 2], members: &[&[u8]]) -> Vec<u8> {
        citrustool_archive::testing::pack_bytes(magic, 4, members)
    }

    /// The shade of the picture the model at `path` is drawn with.
    fn shade(project: &ModelProject, path: &str) -> Option<u8> {
        let model = project.models(path).unwrap().remove(0);
        let found = project.textures(path, &[&model], None).unwrap();
        found.map.get("skin").map(|t| t.levels[0].pixels[0][0])
    }

    #[test]
    fn the_closest_of_two_with_one_name_is_taken() {
        let model = gf_model("Fs", "skin");
        let near = pack_bytes(
            b"BG",
            &[&model, &gf_shader("Fs", true, 0), &texture("skin", 1)],
        );
        let far = pack_bytes(b"BG", &[&texture("skin", 2)]);
        let entry = pack_bytes(b"BG", &[&far, &near]);
        let (_dir, p) = opened(&[("0000/romfs/a/0/0/1", vec![entry])]);
        let path = "0000/romfs/a/0/0/1::0000::1::0";
        assert_eq!(shade(&p, path), Some(1));
        assert!(p.models(path).unwrap()[0].notes.is_empty());
    }

    #[test]
    fn a_pokemons_textures_lie_in_the_entry_after_it() {
        let model = gf_model("Fs", "skin");
        let own = pack_bytes(b"PC", &[&model, &gf_shader("Fs", true, 0)]);
        let one = pack_bytes(b"PT", &[&texture("skin", 3)]);
        let other = pack_bytes(b"PT", &[&texture("skin", 4)]);
        let entries = vec![own.clone(), one, other.clone(), own, other];
        let (_dir, p) = opened(&[("0000/romfs/a/0/0/1", entries)]);
        assert_eq!(shade(&p, "0000/romfs/a/0/0/1::0000::0"), Some(3));
        assert_eq!(shade(&p, "0000/romfs/a/0/0/1::0003::0"), Some(4));
    }

    #[test]
    fn a_map_takes_the_first_entry_of_another_archive_that_has_all() {
        let model = gf_model("Fs", "skin");
        let without = pack_bytes(b"BG", &[&texture("skin", 5)]);
        let with = pack_bytes(b"BG", &[&texture("skin", 6), &gf_shader("Fs", true, 0)]);
        let (_dir, p) = opened(&[
            ("0000/romfs/a/0/0/1", vec![without, with.clone(), with]),
            ("0000/romfs/a/0/0/5", vec![pack_bytes(b"BG", &[&model])]),
        ]);
        let path = "0000/romfs/a/0/0/5::0000::0";
        assert_eq!(shade(&p, path), Some(6));
        let notes = &p.models(path).unwrap()[0].notes;
        assert!(
            notes[0].contains("a/0/0/1::0001, the first of 2"),
            "{notes:?}"
        );
    }

    /// A character's pack: its model, texture and shader.
    fn character(shade: u8) -> Vec<u8> {
        citrustool_archive::testing::gf_model_bytes([
            &[("tr0001_00", &gf_model("Fs", "skin"))],
            &[("skin.tga", &texture("skin", shade))],
            &[],
            &[],
            &[("Fs", &gf_shader("Fs", true, 0))],
        ])
    }

    #[test]
    fn a_characters_pack_offers_nothing_to_a_map_however_it_is_read() {
        let model = gf_model("Fs", "skin");
        let packed = citrustool_archive::lz11::compress(&character(7));
        let with = pack_bytes(b"BG", &[&texture("skin", 6), &gf_shader("Fs", true, 0)]);
        let (dir, p) = opened(&[
            ("0000/romfs/a/0/0/1", vec![packed, with]),
            ("0000/romfs/a/0/0/5", vec![pack_bytes(b"BG", &[&model])]),
        ]);
        let path = "0000/romfs/a/0/0/5::0000::0";
        // unpacked, then from the first bytes the walk cache keeps
        for p in [p, ModelProject::open(dir.path()).unwrap()] {
            assert_eq!(shade(&p, path), Some(6));
            assert!(p.models(path).unwrap()[0].notes.is_empty());
        }
    }

    #[test]
    fn a_loose_pack_holds_what_its_model_needs() {
        let model = gf_model("Fs", "skin");
        let parts = [
            texture("skin", 8),
            gf_shader("Fs", true, 0),
            moves(3),
            model,
        ];
        let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        let files = [
            ("0000/romfs/m/thing.bin", character(7)),
            ("0000/romfs/m/before.bin", pack_bytes(b"BG", &parts)),
        ];
        let dir = project(&files.into());
        let p = ModelProject::open(dir.path()).unwrap();
        for (path, shown) in [
            ("0000/romfs/m/thing.bin::models/tr0001_00", 7),
            ("0000/romfs/m/before.bin::3", 8),
        ] {
            assert_eq!(p.models(path).unwrap()[0].notes, Vec::<String>::new());
            assert_eq!(shade(&p, path), Some(shown));
        }
        assert_eq!(near(&p, "0000/romfs/m/before.bin::3").len(), 1);
    }

    #[test]
    fn a_model_that_wants_nothing_takes_nothing() {
        let mut m = gf_model("Fs", "skin");
        // its head alone, without the names of its material and mesh
        let len = u32::from_le_bytes(m[0x18..0x1C].try_into().unwrap()) as usize;
        let mut head = m[0x20..0x20 + len].to_vec();
        let names = 4 + 68 + 4 + 2 * 68;
        head.splice(names..names + 2 * (4 + 68), [0u8; 8]);
        m.truncate(0x20);
        m[4] = 1;
        m[0x18..0x1C].copy_from_slice(&(head.len() as u32).to_le_bytes());
        m.extend(&head);
        let with = pack_bytes(b"BG", &[&texture("other", 6), &gf_shader("Fs", true, 0)]);
        let (_dir, p) = opened(&[
            ("0000/romfs/a/0/0/1", vec![with]),
            ("0000/romfs/a/0/0/5", vec![pack_bytes(b"BG", &[&m])]),
        ]);
        let path = "0000/romfs/a/0/0/5::0000::0";
        assert_eq!(gfmodel::wants(&m).unwrap(), Wants::default());
        assert_eq!(p.gf_beside(path, &m, &[]).unwrap().note, None);
    }

    fn moves(frames: u32) -> Vec<u8> {
        use crate::testing::GfCurve::{One, Rest};
        let mut arm = [const { Rest }; 9];
        arm[6] = One;
        let bones = gf_anim_bones(frames, &[("Arm", false, arm)]);
        gf_anim(frames, false, &[bones])
    }

    fn near(project: &ModelProject, path: &str) -> Vec<(String, String, f32)> {
        let near = project.animations_near(path).sure.into_iter();
        near.map(|a| (a.file, a.name, a.frames)).collect()
    }

    #[test]
    fn the_motions_closest_to_a_model_are_its_own() {
        let model = gf_model("Fs", "skin");
        let far = pack_bytes(b"BG", &[&moves(1), &model]);
        let own = pack_bytes(
            b"BG",
            &[&model, &gf_anims(&[None, Some(moves(2))]), &moves(3)],
        );
        let entry = pack_bytes(b"BG", &[&far, &own]);
        let (_dir, p) = opened(&[("0000/romfs/a/0/0/1", vec![entry])]);
        let at = |s: &str| format!("0000/romfs/a/0/0/1::0000::{s}");
        let found = near(&p, &at("1::0"));
        let want = [(at("1::1"), "Motion 1", 2.0), (at("1::2"), "Motion 2", 3.0)];
        assert_eq!(found, want.map(|(f, n, l)| (f, n.to_string(), l)));
        let [played] = &p.animations(&at("1::2"), "Motion 2").unwrap()[..] else {
            panic!("one motion")
        };
        assert_eq!(played.elements[0].name, "Arm");
        assert_eq!(p.support(&at("1::1")).unwrap().animations, ["Motion 1"]);
    }

    #[test]
    fn a_pokemons_motions_lie_in_the_entries_after_it() {
        let own = pack_bytes(b"PC", &[&gf_model("Fs", "skin")]);
        let first = pack_bytes(b"PB", &[&moves(4), b"", &moves(5)]);
        let second = pack_bytes(b"PB", &[&moves(6)]);
        let entries = vec![
            own.clone(),
            first,
            second,
            own,
            pack_bytes(b"PB", &[&moves(7)]),
        ];
        let (_dir, p) = opened(&[("0000/romfs/a/0/0/1", entries)]);
        let lengths = |entry| -> Vec<f32> {
            let path = format!("0000/romfs/a/0/0/1::{entry}::0");
            near(&p, &path).into_iter().map(|a| a.2).collect()
        };
        assert_eq!(lengths("0000"), [4.0, 5.0, 6.0]);
        assert_eq!(lengths("0003"), [7.0]);
    }

    #[test]
    fn a_model_of_a_pack_goes_by_the_packs_name_and_is_not_written() {
        let model = gf_model("Fs", "skin");
        let (_dir, p) = opened(&[("0000/romfs/a/0/0/1", vec![character(7)])]);
        let path = "0000/romfs/a/0/0/1::0000::models/tr0001_00";
        assert_eq!(p.model_names(path).unwrap(), ["tr0001_00"]);
        assert_eq!(p.models(path).unwrap()[0].name, "tr0001_00");
        assert_eq!(shade(&p, path), Some(7));
        let mut changed = model.clone();
        *changed.last_mut().unwrap() ^= 1;
        let why = p.save(path, &changed).unwrap_err().to_string();
        assert_eq!(why, gfmodel::ONLY_READ);
    }
}
