//! The view of a video: its picture, its sound under it, the choice of the eye and the screen,
//! and saving it for other programs.

use citrustool::front::video::{clock, eye_word, screen_word};
use citrustool_audio::project::AudioItem;
use citrustool_video::film::Eye;
use eframe::egui::{self, RichText, Sense, Ui, vec2};

use super::audio::{Marks, only_read, status_line, toggle, waveform};
use crate::audio::AudioPane;
use crate::icons::Icon;
use crate::look::RADIUS;
use crate::player::Player;
use crate::scheme::Roles;
use crate::video::Saves;
use crate::widgets;

/// The least and the most height of the picture, and what is kept under it before that was
/// measured.
const PICTURE: std::ops::RangeInclusive<f32> = 180.0..=960.0;
const BELOW: f32 = 230.0;
/// The height of the sound's waveform, which is the position bar.
const WAVE: f32 = 48.0;
/// The edge length of the play button.
const PLAY: f32 = 48.0;

/// The open video, in `room` points of height: the picture as large as it can be, and under it all
/// there is to do and to know.
pub(super) fn simple(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut AudioPane,
    player: &mut Player,
    room: f32,
    threads: bool,
) {
    let quiet = |text: String| RichText::new(text).color(roles.on_surface_variant);
    let item = pane.item().cloned();
    if pane.open.is_none() {
        return;
    }
    // a sound that does not play leaves the pictures their own clock
    let sound = item.as_ref().filter(|i| i.plays() && !pane.undecoded());
    let now = ui.input(|i| i.time);
    let at = position(pane, player, sound, now);
    let below = egui::Id::unique("video-below");
    if pane.open.as_ref().is_some_and(|o| o.screening.is_some()) {
        let kept = ui.data(|d| d.get_temp::<f32>(below)).unwrap_or(BELOW);
        let height = (room - kept).clamp(*PICTURE.start(), *PICTURE.end());
        picture(ui, pane, at, height, threads);
    }
    let foot = ui.cursor().top();
    ui.add_space(8.0);
    transport(ui, roles, pane, player, sound, at);
    ui.add_space(12.0);
    actions(ui, pane, sound, at, threads);
    if let Some(err) = &player.error {
        ui.label(RichText::new(format!("Cannot play: {err}")).color(roles.warning));
    }
    status_line(ui, roles, &pane.status);
    ui.add_space(4.0);
    let mut line = |text: String| ui.add(egui::Label::new(quiet(text)).wrap());
    if let Some(open) = &pane.open {
        for facts in &open.pictures {
            line(format!("Pictures: {facts}"));
        }
        if let Some(why) = &open.no_pictures {
            line(format!("The pictures cannot be shown: {why}"));
        }
    }
    line(match &item {
        Some(item) if !item.plays() => {
            let codec = item.codec.unwrap_or_default();
            format!("Its sound is stored as {codec}, which is not decoded yet.")
        }
        Some(_) if sound.is_none() => "Its sound is damaged: the pictures play without it.".into(),
        Some(item) => format!("Sound: {}", item.facts_list()),
        None => "It has no sound.".into(),
    });
    if let Some(why) = only_read(pane).filter(|_| item.is_some()) {
        line(why);
    }
    ui.data_mut(|d| d.insert_temp(below, ui.cursor().top() - foot));
}

/// How many samples the video plays: its sound, or as many as its pictures last.
fn lasts(pane: &mut AudioPane, item: &AudioItem) -> usize {
    let own = (pane.pcm()).map_or(item.samples as usize, |c| c.first().map_or(0, Vec::len));
    pane.with_pictures(own, item.rate)
}

/// Where the video stands, in seconds: its sound leads, or its own clock.
fn position(pane: &mut AudioPane, player: &Player, item: Option<&AudioItem>, now: f64) -> f64 {
    let long = item.map_or(0, |i| lasts(pane, i));
    let Some(open) = pane.open.as_mut() else {
        return 0.0;
    };
    let Some(item) = item else {
        return open.screening.as_mut().map_or(0.0, |s| s.silent_at(now));
    };
    let key = item.key();
    let playing = player.playing().filter(|(k, _)| *k == key);
    let rate = f64::from(item.rate.max(1));
    if let Some(s) = open.screening.as_mut() {
        if s.silent_runs() {
            // nothing can be heard; the sound's place follows
            let at = s.silent_at(now);
            let cursor = at * rate;
            // at its end no sample is left to play
            let end = !s.silent_runs();
            open.cursor = Some(if end { cursor.ceil() } else { cursor.round() } as usize);
            return at;
        }
        if s.sound_ended(playing.is_some()) {
            // it stays at its end
            open.cursor = Some(long);
        }
    }
    let sample = playing.and_then(|(_, at)| at).or(open.cursor).unwrap_or(0);
    sample as f64 / rate
}

/// Plays the video, or pauses it where it is. At its end it starts again.
fn play_or_pause(
    pane: &mut AudioPane,
    player: &mut Player,
    item: Option<&AudioItem>,
    (at, now): (f64, f64),
) {
    let clock = |pane: &mut AudioPane, player: &mut Player| {
        if let Some(s) = pane.open.as_mut().and_then(|o| o.screening.as_mut()) {
            player.stop();
            s.silent_toggle(now);
        }
    };
    let Some(item) = item else {
        return clock(pane, player);
    };
    let rate = f64::from(item.rate.max(1));
    let ends = lasts(pane, item) as f64 / rate;
    // less than a sample from its end it is there
    let over = |at: f64, end: f64| at + 0.5 / rate >= end;
    let mut from = at;
    if let Some(open) = pane.open.as_mut()
        && let Some(s) = open.screening.as_mut()
    {
        if s.silent_runs() {
            return clock(pane, player);
        }
        // a pause is no end
        s.sound_ended(false);
        if player.playing().is_none() && over(at, ends) {
            open.cursor = Some(0);
            from = 0.0;
        }
    }
    toggle(pane, player);
    // nothing to hear it with: the pictures go by their own clock
    if player.error.is_some() {
        if let Some(s) = pane.open.as_mut().and_then(|o| o.screening.as_mut()) {
            // its own clock ends with the pictures
            let from = if over(from, s.film.length()) {
                0.0
            } else {
                from
            };
            s.silent_seek(from, now);
        }
        clock(pane, player);
    }
}

/// Goes to `seconds`.
fn seek(
    pane: &mut AudioPane,
    player: &mut Player,
    item: Option<&AudioItem>,
    seconds: f64,
    now: f64,
) {
    if let Some(item) = item {
        let at = (seconds.max(0.0) * f64::from(item.rate)).round() as usize;
        let playing = player.playing().map(|(k, _)| k);
        if let Some(at) = pane.click_at(at, playing.as_deref()) {
            player.seek(at);
        }
    }
    if let Some(s) = pane.open.as_mut().and_then(|o| o.screening.as_mut()) {
        s.silent_seek(seconds, now);
    }
}

/// The picture at `at`, as large as `height` lets it, on the ground of pictures.
fn picture(ui: &mut Ui, pane: &mut AudioPane, at: f64, height: f32, threads: bool) {
    let Some(screening) = pane.open.as_mut().and_then(|o| o.screening.as_mut()) else {
        return;
    };
    screening.ask(at, threads.then(|| ui.ctx().clone()));
    let size = vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let dark = crate::look::picture_tokens(ui);
    let corner = egui::CornerRadius::same(RADIUS.card);
    ui.painter()
        .rect_filled(rect, corner, dark.roles.surface_container_lowest);
    let (width, tall) = screening.film.size(screening.look);
    let label = format!("Picture at {}", clock(at));
    let info = || egui::WidgetInfo::labeled(egui::Role::Image, true, &label);
    response.widget_info(info);
    let (texture, wrong) = (
        screening.picture(ui.ctx()).cloned(),
        screening.wrong.clone(),
    );
    let ratio = vec2(width as f32, tall as f32);
    let scale = (rect.width() / ratio.x).min(rect.height() / ratio.y);
    let shown = egui::Rect::from_center_size(rect.center(), ratio * scale);
    if let Some(texture) = texture {
        egui::Image::from_texture(&texture).paint_at(ui, shown);
    }
    if let Some(why) = wrong {
        let text = format!("This picture is damaged: {why}");
        let font = dark.type_scale.body_medium.font();
        let color = dark.roles.on_surface;
        let galley = (ui.painter()).layout(text, font, color, rect.width() - 32.0);
        let place = egui::Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size());
        ui.painter().galley(place.min, galley, color);
    }
}

/// Which screen and which eye to show, where there is a choice.
fn choices(ui: &mut Ui, pane: &mut AudioPane) {
    let Some(screening) = pane.open.as_mut().and_then(|o| o.screening.as_mut()) else {
        return;
    };
    let t = crate::look::of(ui);
    let screens = screening.film.screens().len();
    if screens > 1 {
        let words: Vec<String> = (0..screens).map(|i| screen_word(i, screens)).collect();
        let all = if screens == 2 {
            "Both screens"
        } else {
            "All screens"
        };
        let mut list = vec![(None, all)];
        list.extend(words.iter().enumerate().map(|(i, w)| (Some(i), w.as_str())));
        widgets::segmented(ui, &t, &list, &mut screening.look.screen);
    }
    if screening.film.two_eyes() {
        let list = [Eye::Left, Eye::Right, Eye::Both].map(|e| (e, eye_word(e)));
        widgets::segmented(ui, &t, &list, &mut screening.look.eye);
    }
}

/// The position bar, and under it the play button, where it is, how long it is, and the choice of
/// the screen and the eye.
fn transport(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut AudioPane,
    player: &mut Player,
    item: Option<&AudioItem>,
    at: f64,
) {
    let t = crate::look::of(ui);
    let now = ui.input(|i| i.time);
    let film = pane.open.as_ref().and_then(|o| o.screening.as_ref());
    let film = film.map(|s| s.film.clone());
    let runs = (pane.open.as_ref())
        .and_then(|o| o.screening.as_ref())
        .is_some_and(|s| s.silent_runs());
    let (playing, length, mut to) = match item {
        Some(item) => {
            let key = item.key();
            let playing = runs || player.playing().is_some_and(|(k, _)| k == key);
            let peaks = pane.peaks().unwrap_or_default();
            let len = lasts(pane, item);
            let marks = Marks {
                playhead: Some((at * f64::from(item.rate)).round() as usize),
                played: true,
                ..Marks::default()
            };
            let (_, clicked) =
                waveform(ui, roles, &peaks, len, None, WAVE, marks, None, "Waveform");
            let rate = f64::from(item.rate.max(1));
            (playing, len as f64 / rate, clicked.map(|c| c as f64 / rate))
        }
        None => {
            let Some(film) = &film else {
                return;
            };
            let mut value = at as f32;
            let slider = widgets::Slider::new(&t, 0.0..=film.length() as f32, "Position")
                .width(ui.available_width())
                .show(ui, &mut value);
            let to = slider.changed().then_some(f64::from(value));
            (runs, film.length(), to)
        }
    };
    ui.add_space(8.0);
    let mut toggled = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().interact_size.y = PLAY;
        ui.spacing_mut().item_spacing.x = 16.0;
        toggled = widgets::play_button(ui, &t, playing, PLAY)
            .on_hover_text(if playing {
                "Pause (Space); Play goes on from here"
            } else {
                "Play (Space); Left and Right go a picture back or on"
            })
            .clicked();
        // as wide as the longest time, so what follows stays still
        let font = t.type_scale.title_medium.font();
        let longest = format!("{n} / {n}", n = clock(length));
        let width = widgets::one_line(ui.painter(), &longest, font.clone(), f32::INFINITY)
            .size()
            .x;
        let text = format!("{} / {}", clock(at), clock(length));
        ui.allocate_ui(vec2(width, PLAY), |ui| {
            ui.set_min_width(width);
            ui.label(RichText::new(text).font(font));
        });
        choices(ui, pane);
    });
    // the keys are the video's while no control has the focus
    if ui.memory(|m| m.focused()).is_none() {
        let pressed = |key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        toggled |= pressed(egui::Key::Space);
        let step = f64::from(pressed(egui::Key::ArrowRight) as i8)
            - f64::from(pressed(egui::Key::ArrowLeft) as i8);
        if let Some(film) = film.filter(|_| step != 0.0) {
            let moment = film.moment_at(at) as f64 + step;
            let last = film.moments().saturating_sub(1) as f64;
            // the middle of its time: no rounding to samples leads to its neighbour
            let middle = moment.clamp(0.0, last) + 0.5;
            to = Some(middle * film.step() / 1e6);
        }
    }
    if toggled {
        play_or_pause(pane, player, item, (at, now));
    }
    if let Some(to) = to {
        seek(pane, player, item, to, now);
    }
    let open = pane.open.as_ref();
    let silent = open
        .and_then(|o| o.screening.as_ref())
        .is_some_and(|s| s.silent_runs());
    if silent || player.playing().is_some() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }
}

/// Save as video, this picture, the sound, all pictures; how far a save is, and Stop.
fn actions(ui: &mut Ui, pane: &mut AudioPane, item: Option<&AudioItem>, at: f64, threads: bool) {
    let t = crate::look::of(ui);
    let open = pane.open.as_ref();
    let film = open.is_some_and(|o| o.screening.is_some());
    let path = open.map(|o| o.path.clone()).unwrap_or_default();
    if let Some(run) = pane.film_saves() {
        let share = run.share();
        let name = run.path.rsplit('/').next().unwrap_or(&run.path);
        let text = format!("Saving {name}, {:.0} %", share * 100.0);
        let mut stop = false;
        ui.horizontal(|ui| {
            ui.label(text);
            stop = ui.add(widgets::text(&t, "Cancel")).clicked();
        });
        widgets::progress_bar(ui, &t, share);
        if stop {
            run.cancel.cancel();
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
        return;
    }
    let [mut avi, mut png, mut wav, mut all] = [false; 4];
    ui.horizontal_wrapped(|ui| {
        if film {
            avi = ui
                .add(widgets::filled(&t, "Save as video").icon(Icon::Download))
                .on_hover_text(
                    "Write it with its sound as an AVI file, which players and editors open; the \
                     screen and the eye shown here",
                )
                .clicked();
            png = ui
                .add(widgets::tonal(&t, "Save this picture"))
                .on_hover_text("Write the picture shown as a PNG file")
                .clicked();
        }
        if item.is_some() {
            wav = ui
                .add(widgets::tonal(&t, "Save as WAV"))
                .on_hover_text("Write its sound as a WAV file of your choice")
                .clicked();
        }
        if film {
            all = ui
                .add(widgets::text(&t, "Save all pictures"))
                .on_hover_text(
                    "Write every picture as a PNG file, and the sound, into a folder of its own",
                )
                .clicked();
        }
    });
    let name = path.rsplit('/').next().unwrap_or(&path);
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s).to_string();
    let ask = |what: &str, ending: &str| {
        rfd::FileDialog::new()
            .add_filter(what, &[ending])
            .set_file_name(format!("{stem}.{ending}"))
            .save_file()
    };
    if avi && let Some(out) = ask("AVI", "avi") {
        pane.save_film(Saves::Avi, out, threads);
    }
    if png && let Some(out) = ask("PNG", "png") {
        pane.save_picture(at, &out);
    }
    if wav && let Some(out) = ask("WAV", "wav") {
        pane.save_wav(&out);
    }
    if all && let Some(dir) = rfd::FileDialog::new().pick_folder() {
        pane.save_film(
            Saves::Pictures,
            dir.join(format!("{stem}_pictures")),
            threads,
        );
    }
}

#[cfg(test)]
mod tests {
    use citrustool_audio::testing::{
        SILENT_VIDEO, VIDEO, add_videos, moflex_frames, moflex_of, moflex_with,
    };
    use citrustool_video::film::{Eye, Look};
    use citrustool_video::testing::{film_bytes, key_picture};
    use eframe::egui::{self, accesskit::Role};
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::audio::tests::with_audio;
    use super::super::tests::{Fixture, fixture, harness, state_at};
    use crate::state::GuiState;
    use crate::state::Status;
    use crate::video::Saves;

    type H = egui_kittest::Harness<'static, GuiState>;

    /// A project with `files` as its videos.
    fn with(files: &[(&str, Vec<u8>)]) -> (Fixture, H) {
        let f = fixture();
        with_audio(&f);
        let root = f.dir.path().join("project");
        add_videos(&root);
        for (path, bytes) in files {
            std::fs::write(root.join(path), bytes).unwrap();
        }
        let mut h = harness(state_at(&f, "project/"));
        h.get_by_label("Files (F)").click();
        h.run_steps(4);
        (f, h)
    }

    fn open(h: &mut H, path: &str) {
        h.state_mut().open_files(Some(path.into()));
        h.run_steps(4);
    }

    fn screening(h: &mut H) -> &mut crate::video::Screening {
        let pane = &mut h.state_mut().audio_panes[0];
        pane.open.as_mut().unwrap().screening.as_mut().unwrap()
    }

    #[test]
    fn a_video_shows_its_pictures_with_its_sound() {
        let (_f, mut h) = with(&[(VIDEO, film_bytes(true, true))]);
        open(&mut h, VIDEO);
        let facts = h.get_by_label_contains("Pictures: 64 x 48");
        assert!(
            facts
                .accesskit_node()
                .value()
                .unwrap_or_default()
                .contains("3D")
        );
        h.get_by_label_contains("Sound: ");
        h.get_by_label("Picture at 0:00.000");
        assert!(screening(&mut h).wrong.is_none());
        let expert = h.get_by_role_and_label(Role::Button, "Expert");
        assert!(expert.accesskit_node().is_disabled(), "it has no such view");
        assert!(h.query_by_label_contains("Replace with my sound").is_none());
        h.get_by_label("Save as WAV");
        // a picture on and back, and never before the first
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(3);
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(3);
        let film = screening(&mut h).film.clone();
        let at = |h: &H| h.state().audio_panes[0].open.as_ref().unwrap().cursor;
        let moment = |h: &H| film.moment_at(at(h).unwrap() as f64 / 32_728.0);
        assert_eq!(moment(&h), 2);
        for _ in 0..4 {
            h.key_press(egui::Key::ArrowLeft);
            h.run_steps(3);
        }
        assert_eq!(moment(&h), 0);
        // the other eye, and both
        h.get_by_label("Both eyes").click();
        h.run_steps(3);
        assert_eq!(screening(&mut h).look.eye, Eye::Both);
        h.key_press(egui::Key::Space);
        h.run_steps(3);
        assert!(h.state().player.playing().is_some());
        h.key_press(egui::Key::Space);
        h.run_steps(3);
        assert!(h.state().player.playing().is_none());
    }

    #[test]
    fn a_video_without_sound_plays_by_its_own_clock() {
        let (_f, mut h) = with(&[(SILENT_VIDEO, film_bytes(false, false))]);
        open(&mut h, SILENT_VIDEO);
        h.get_by_label("It has no sound.");
        assert!(h.query_by_label("Save as WAV").is_none());
        assert!(h.query_by_label("Both eyes").is_none());
        // it is shorter than a few of the steps here
        h.key_press(egui::Key::Space);
        h.run_steps(1);
        assert!(screening(&mut h).silent_runs());
        h.key_press(egui::Key::Space);
        h.run_steps(3);
        assert!(!screening(&mut h).silent_runs());
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(3);
        let at = screening(&mut h).silent_at(0.0);
        assert!(at > 0.0, "{at}");
    }

    /// Runs steps, with the clock of the window going on by a little, until `done`.
    fn until(h: &mut H, what: &str, done: impl Fn(&mut H) -> bool) {
        for _ in 0..400 {
            if done(h) {
                return;
            }
            h.run_steps(1);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("{what}");
    }

    #[test]
    fn the_pictures_go_on_after_a_shorter_sound() {
        // 0.313 s of sound under 0.334 s of pictures
        let (_f, mut h) = with(&[(VIDEO, film_bytes(true, true))]);
        open(&mut h, VIDEO);
        h.get_by_label("0:00.000 / 0:00.334");
        let film = screening(&mut h).film.clone();
        let pane = &mut h.state_mut().audio_panes[0];
        let pcm = pane.pcm().unwrap();
        assert_eq!(pcm[0].len(), 10_240);
        let long = (film.length() * 32_728.0).ceil() as usize;
        let played = pane.mixed(&pcm);
        assert!(played.iter().all(|c| c.len() == long));
        assert!(played[0][10_240..].iter().all(|v| *v == 0));
        // what is over stays at its end, and starts again from there
        h.key_press(egui::Key::Space);
        h.run_steps(3);
        assert!(h.state().player.playing().is_some());
        h.state_mut().player.end();
        h.run_steps(3);
        h.get_by_label("0:00.334 / 0:00.334");
        h.get_by_label("Picture at 0:00.334");
        h.key_press(egui::Key::Space);
        h.run_steps(1);
        assert!(h.state().player.playing().is_some());
        let place = h.state().player.place().unwrap();
        assert!(place < 5_000, "{place}");
    }

    #[test]
    fn a_sound_longer_than_the_pictures_is_heard_to_its_end() {
        // 0.313 s of sound over four pictures, 0.134 s
        let pictures = vec![key_picture(4, &[[90, 128, 128]; 12]); 4];
        let film = moflex_of((64, 48), false, &pictures, Some(1));
        let (_f, mut h) = with(&[(VIDEO, film)]);
        open(&mut h, VIDEO);
        h.get_by_label("0:00.000 / 0:00.313");
        h.key_press(egui::Key::Space);
        h.run_steps(3);
        h.state_mut().player.end();
        h.run_steps(3);
        h.get_by_label("0:00.313 / 0:00.313");
        // from after the last picture on it plays what is left
        let mut plays_from = |at: usize| {
            let pane = &mut h.state_mut().audio_panes[0];
            pane.open.as_mut().unwrap().cursor = Some(at);
            h.run_steps(1);
            h.key_press(egui::Key::Space);
            h.run_steps(1);
            let place = h.state().player.place().unwrap();
            h.key_press(egui::Key::Space);
            h.run_steps(2);
            place
        };
        let place = plays_from(8_000);
        assert!((8_000..10_240).contains(&place), "{place}");
        // and from its end it starts again
        let place = plays_from(10_240);
        assert!(place < 5_000, "{place}");
    }

    #[test]
    fn a_video_whose_sound_cannot_be_heard_plays_by_its_own_clock() {
        // its one frame of sound is damaged
        let list = [
            1, 12, 0, 0, 0, 30, 0, 1, 0, 64, 0, 48, 1, 1, 2, 6, 1, 1, 0, 0x7F, 0xD7, 1, 0, 0,
        ];
        let picture = |i: i64| (0, true, 33_400 * i, key_picture(4, &[[90, 128, 128]; 12]));
        let mut frames: Vec<_> = (0..90).map(picture).collect();
        frames.insert(1, (1, true, 0, vec![0xFF; 8 + 2 * 128]));
        let damaged = moflex_frames(&list, &frames, true);
        let (_f, mut h) = with(&[(VIDEO, damaged), (SILENT_VIDEO, film_bytes(true, true))]);
        open(&mut h, VIDEO);
        h.get_by_label("Its sound is damaged: the pictures play without it.");
        h.key_press(egui::Key::Space);
        h.run_steps(1);
        assert!(screening(&mut h).silent_runs());
        assert!(h.state().player.playing().is_none());
        // it waits while another file shows
        open(&mut h, SILENT_VIDEO);
        open(&mut h, VIDEO);
        assert!(!screening(&mut h).silent_runs());
        h.key_press(egui::Key::Space);
        h.run_steps(1);
        assert!(screening(&mut h).silent_runs());
        open(&mut h, "citrus.toml");
        assert!(!screening(&mut h).silent_runs());

        // a sound that is fine, on a computer that has nothing to play it with
        open(&mut h, SILENT_VIDEO);
        h.state_mut().player.no_output = true;
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(3);
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(3);
        h.key_press(egui::Key::Space);
        h.run_steps(1);
        h.get_by_label("Cannot play: no audio output device found");
        assert!(screening(&mut h).silent_runs());
        h.get_by_label("Pause");
        until(&mut h, "it stands still", |h| !screening(h).silent_runs());
        // it went on from where it was to its end
        h.get_by_label("0:00.334 / 0:00.334");
        h.get_by_label("Play");
        // and starts again from there
        h.key_press(egui::Key::Space);
        h.run_steps(1);
        assert!(screening(&mut h).silent_runs());
        until(&mut h, "it stands still", |h| !screening(h).silent_runs());
        // with an output again it is heard
        h.state_mut().player.no_output = false;
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        assert!(h.state().player.playing().is_some() && !screening(&mut h).silent_runs());
    }

    #[test]
    fn the_window_waits_for_a_save_and_keeps_its_project() {
        let (f, mut h) = with(&[(VIDEO, film_bytes(true, true))]);
        open(&mut h, VIDEO);
        let run = crate::video::SaveRun::waiting(VIDEO);
        let (cancel, slot) = (run.cancel.clone(), run.slot());
        let state = h.state_mut();
        state.audio_panes[0].saving = Some(run);
        assert!(state.is_busy());
        // the project keeps its place while other ones are looked at
        let mine = state.audio_panes[0].project.clone();
        let other = |name: &str| {
            let to = f.dir.path().join(name);
            std::fs::create_dir_all(&to).unwrap();
            std::fs::copy(mine.join("citrus.toml"), to.join("citrus.toml")).unwrap();
            crate::audio::AudioPane::open(&to).unwrap()
        };
        let pane = state.audio_panes.remove(0);
        state.audio_panes = vec![other("a"), other("b")];
        state.audio_panes[0].saving = Some(crate::video::SaveRun::waiting("a"));
        state.audio_pane().unwrap();
        let shown = |state: &GuiState| -> Vec<String> {
            let name = |p: &crate::audio::AudioPane| {
                p.project
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            };
            state.audio_panes.iter().map(name).collect()
        };
        assert_eq!(shown(state), ["a", "project"]);
        state.audio_panes[1] = pane;
        state.audio_panes.push(other("b"));
        state.audio_panes[2].saving = Some(crate::video::SaveRun::waiting("b"));
        state.audio_pane().unwrap();
        assert_eq!(shown(state).len(), 3);
        state.audio_panes.truncate(2);
        state.audio_panes.remove(0);
        // a close stops the save, and waits until it has cleaned up
        assert_eq!(crate::close_step(state, true), crate::CloseStep::Hold);
        assert!(cancel.is_cancelled());
        assert_eq!(crate::close_step(state, false), crate::CloseStep::Hold);
        *slot.lock().unwrap() = Some(Status::Info("Stopped".into()));
        assert_eq!(crate::close_step(state, false), crate::CloseStep::Close);
    }

    #[test]
    fn what_cannot_be_shown_or_heard_says_so() {
        let odd = moflex_of((40, 48), false, &[vec![0; 40]], Some(1));
        let mut broken = vec![key_picture(4, &[[90, 128, 128]; 12])];
        broken.push(vec![0; 4]);
        let broken = moflex_of((64, 48), false, &broken, None);
        let (f, mut h) = with(&[(VIDEO, odd), (SILENT_VIDEO, broken)]);
        open(&mut h, VIDEO);
        h.get_by_label("The pictures cannot be shown: pictures of 40 x 48 are not supported");
        h.get_by_label("Save as WAV");
        assert!(h.query_by_label("Save as video").is_none());
        open(&mut h, SILENT_VIDEO);
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(4);
        let why = screening(&mut h).wrong.clone().unwrap();
        assert!(why.starts_with("picture 2: "), "{why}");
        h.key_press(egui::Key::ArrowLeft);
        h.run_steps(4);
        assert!(screening(&mut h).wrong.is_none());
        let unknown = f.dir.path().join("project").join(VIDEO);
        std::fs::write(unknown, moflex_with(Some(7))).unwrap();
        open(&mut h, VIDEO);
        h.get_by_label("Its sound is stored as an unknown codec, which is not decoded yet.");
        assert!(h.query_by_label("Save as WAV").is_none());
    }

    #[test]
    fn a_video_is_saved_for_other_programs() {
        let (f, mut h) = with(&[(VIDEO, film_bytes(true, true))]);
        open(&mut h, VIDEO);
        let out = f.dir.path().join("out.avi");
        let inside = f.dir.path().join("project/out.avi");
        let pane = &mut h.state_mut().audio_panes[0];
        pane.save_film(Saves::Avi, out.clone(), false);
        let said = |s: &Option<Status>| match s {
            Some(Status::Info(t) | Status::Error(t)) => t.clone(),
            None => String::new(),
        };
        assert_eq!(
            said(&pane.status),
            "Saved out.avi: 64 x 48, 0:00.334, left eye"
        );
        assert!(out.is_file());
        pane.save_film(Saves::Avi, inside.clone(), false);
        assert!(said(&pane.status).contains("outside the project"));
        assert!(!inside.exists());
        let screening = pane.open.as_mut().unwrap().screening.as_mut().unwrap();
        screening.look = Look {
            screen: None,
            eye: Eye::Both,
        };
        pane.save_picture(0.1, &f.dir.path().join("a.png"));
        assert_eq!(said(&pane.status), "Saved the picture as a.png");
        let folder = f.dir.path().join("all");
        pane.save_film(Saves::Pictures, folder.clone(), false);
        assert!(said(&pane.status).starts_with("Saved 10 pictures in all"));
        // a folder with something in it stays as it is
        pane.save_film(Saves::Pictures, folder, false);
        assert!(said(&pane.status).ends_with("already exists: move or delete it first"));
        // while one is saved, that shows instead of the buttons
        let run = crate::video::SaveRun::waiting(VIDEO);
        let cancel = run.cancel.clone();
        pane.saving = Some(run);
        h.run_steps(3);
        h.get_by_label_contains("Saving fs1.dat, 0 %");
        assert!(h.query_by_label("Save as video").is_none());
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        assert!(cancel.is_cancelled());
    }

    /// A video's view, to `$CITRUSTOOL_PNG_DIR` in every look: `$CITRUSTOOL_VIDEO`, or a drawn one
    /// (needs a GPU; run by hand with `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_video_view() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let f = fixture();
        with_audio(&f);
        let root = f.dir.path().join("project");
        add_videos(&root);
        let bytes = match std::env::var("CITRUSTOOL_VIDEO") {
            Ok(file) => std::fs::read(file).unwrap(),
            Err(_) => film_bytes(true, true),
        };
        std::fs::write(root.join(VIDEO), bytes).unwrap();
        for (look, theme, seed, size) in super::super::tests::looks() {
            let mut h = super::super::audio::tests::gpu_file(&f, VIDEO, (theme, seed, size));
            let s = screening(&mut h);
            let middle = s.film.length() / 2.0;
            s.silent_seek(middle, 0.0);
            let open = h.state_mut().audio_panes[0].open.as_mut().unwrap();
            open.cursor =
                Some((middle * f64::from(open.items.first().map_or(1, |i| i.rate))) as usize);
            h.run_steps(5);
            let to = dir.join(format!("{look}video.png"));
            h.render().unwrap().save(to).unwrap();
        }
    }
}
