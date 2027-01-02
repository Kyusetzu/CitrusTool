//! The map of a course layout (KMP): the course from above with all that lies on it. Entries are
//! chosen and dragged with the mouse; beside the map stand the values of the chosen one.

use citrustool::front::course::{ink, ways, word};
use citrustool_model::ground::Window;
use citrustool_text::course::edit::{Edit, Layer, Place};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Ui, vec2};

use crate::course::{CourseMap, Spot};
use crate::icons::Icon;
use crate::look::RADIUS;
use crate::scheme::Roles;
use crate::state::Status;
use crate::text::TextPane;
use crate::theme::MEDIUM;
use crate::widgets;

/// The width of the column beside the map, and from which width of the view on it is there.
const SIDE: f32 = 268.0;
const WIDE: f32 = 640.0;
/// How near the pointer has to be to a place, and how large places are drawn, in points.
const REACH: f32 = 9.0;
const DOT: f32 = 3.5;

/// The map of the course layout at `path`; false when it does not read at all. With `threads` its
/// pictures come from off the UI thread; under an open `menu` it takes no keys.
pub(super) fn pane(
    ui: &mut Ui,
    roles: &Roles,
    pane: &mut TextPane,
    path: &str,
    (threads, menu): (bool, bool),
) -> bool {
    if pane.choose_plain(path).is_err() {
        return super::flow::plain(ui, roles, pane, path);
    }
    // in a narrow window the values lie under the map: it scrolls rather than squeezes both
    let wide = ui.available_width() >= WIDE;
    let min = vec2(300.0, if wide { 380.0 } else { 640.0 });
    super::at_least(ui, "course-map", min, |ui| {
        map_pane(ui, roles, pane, threads, menu)
    });
    true
}

fn map_pane(ui: &mut Ui, roles: &Roles, pane: &mut TextPane, threads: bool, menu: bool) {
    let wake = threads.then(|| ui.ctx().clone());
    let Some(map) = pane.course_map(wake) else {
        return;
    };
    if let Err(why) = &map.edit {
        let text = format!("The tables in the expert view have to be right first: {why}");
        ui.add(egui::Label::new(RichText::new(text).color(roles.warning)).wrap());
        keys(ui, pane, menu);
        foot(ui, roles, pane);
        return;
    }
    layers(ui, map);
    ui.add_space(4.0);
    keys(ui, pane, menu);
    let foot_height = 84.0;
    let height = (ui.available_height() - foot_height).max(140.0);
    let wide = ui.available_width() >= WIDE;
    if wide {
        ui.horizontal_top(|ui| {
            let width = ui.available_width() - SIDE - 8.0;
            map_view(ui, roles, pane, vec2(width, height), threads);
            ui.vertical(|ui| {
                ui.set_width(SIDE);
                ui.set_max_height(height);
                side(ui, roles, pane, height);
            });
        });
    } else {
        let width = ui.available_width();
        map_view(ui, roles, pane, vec2(width, height * 0.55), threads);
        side(ui, roles, pane, height * 0.45);
    }
    foot(ui, roles, pane);
}

fn paint(layer: Layer) -> Color32 {
    let [r, g, b] = ink(layer);
    Color32::from_rgb(r, g, b)
}

/// Which layers show: a chip each, with its colour and how many entries it has.
fn layers(ui: &mut Ui, map: &mut CourseMap) {
    let t = crate::look::of(ui);
    let Ok(edit) = &map.edit else { return };
    let mut turned = None;
    // the colours lie in the gaps, so that a chip never wraps away from its own
    let gap = egui::Margin {
        left: 16,
        ..egui::Margin::ZERO
    };
    egui::Frame::new().inner_margin(gap).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 22.0;
            for layer in Layer::ALL {
                let count = edit.count(layer);
                if count == 0 {
                    continue;
                }
                let on = map.layers.contains(&layer);
                let label = format!("{} {count}", word(layer));
                let chip = ui.add(widgets::filter_chip(&t, &label, on));
                let dot = chip.rect.left_center() - vec2(9.0, 0.0);
                ui.painter().circle_filled(dot, 4.5, paint(layer));
                if chip.clicked() {
                    turned = Some(layer);
                }
            }
        });
    });
    if let Some(layer) = turned
        && !map.layers.remove(&layer)
    {
        map.layers.insert(layer);
    }
}

/// Ctrl Z and Ctrl Shift Z take steps back and forth, Delete takes the chosen entry away, unless
/// something is typed in, a point is being dragged, or a sheet, question or menu lies over the
/// map.
fn keys(ui: &mut Ui, pane: &mut TextPane, menu: bool) {
    let covered = menu
        || ui.ctx().memory(|m| m.top_modal_layer().is_some())
        || egui::Popup::is_any_open(ui.ctx());
    let drags = pane.map.as_ref().is_some_and(CourseMap::drags);
    if covered || drags || ui.ctx().egui_wants_keyboard_input() {
        return;
    }
    use egui::{Key, Modifiers};
    let (back, on, delete) = ui.input_mut(|i| {
        (
            i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                || i.consume_key(Modifiers::COMMAND, Key::Y),
            i.consume_key(Modifiers::COMMAND, Key::Z),
            i.consume_key(Modifiers::NONE, Key::Delete),
        )
    });
    if back {
        pane.step_course(true);
    } else if on {
        pane.step_course(false);
    }
    if delete {
        remove(pane);
    }
}

/// Takes the chosen entry away.
fn remove(pane: &mut TextPane) {
    let Some(spot) = pane.map.as_ref().and_then(|m| m.chosen) else {
        return;
    };
    let gone = pane.change_course(|e| e.remove(spot.layer, spot.n));
    if let (Some(()), Some(map)) = (gone, &mut pane.map) {
        map.chosen = None;
    }
}

/// Where places of the course lie on the screen.
struct Screen {
    rect: Rect,
    window: Window,
    /// Pixels to a point.
    scale: f32,
}

impl Screen {
    fn at(&self, p: Place) -> Pos2 {
        let of =
            |v: f32, axis: usize| (v - self.window.from[axis]) / self.window.pixel / self.scale;
        // egui wants numbers that are not beyond all bounds
        let near = |v: f32| v.clamp(-1e5, 1e5);
        self.rect.min + vec2(near(of(p.x, 0)), near(of(p.z, 1)))
    }

    /// The place of an entry under the pointer.
    fn near(&self, map: &CourseMap, at: Pos2) -> Option<Spot> {
        let [x, z] = self.on_course(at);
        map.nearest(x, z, REACH * self.scale * self.window.pixel)
    }

    fn on_course(&self, p: Pos2) -> [f32; 2] {
        let v = (p - self.rect.min) * self.scale * self.window.pixel;
        [self.window.from[0] + v.x, self.window.from[1] + v.y]
    }

    /// Where another window lies on this screen.
    fn of(&self, w: Window) -> Rect {
        let [x, z] = w.from;
        let to = [x + w.pixel * w.width as f32, z + w.pixel * w.height as f32];
        let y = None;
        let low = self.at(Place { x, y, z });
        let high = self.at(Place {
            x: to[0],
            y,
            z: to[1],
        });
        Rect::from_min_max(low, high)
    }
}

/// The map: a drag moves the place under the pointer, or the map where there is none; the wheel
/// zooms, a double-click shows all of the course.
fn map_view(ui: &mut Ui, roles: &Roles, pane: &mut TextPane, size: egui::Vec2, threads: bool) {
    let size = size.max(vec2(64.0, 64.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let scale = ui.ctx().pixels_per_point();
    let pixels = [rect.width() * scale, rect.height() * scale].map(|v| v.round() as usize);
    let Some(map) = pane.map.as_mut() else {
        return;
    };
    response.widget_info(|| {
        let label = match map.chosen {
            Some(s) => format!("Map of the course, {} {} chosen", word(s.layer), s.n),
            None => "Map of the course".into(),
        };
        egui::WidgetInfo::labeled(egui::Role::Image, true, label)
    });
    let mut screen = Screen {
        rect,
        window: map.window(pixels),
        scale,
    };
    if response.clicked() || response.is_pointer_button_down_on() {
        // work on the map gives it the keys
        ui.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
    }
    let pointer = response.interact_pointer_pos();
    let primary = egui::PointerButton::Primary;
    if response.drag_started_by(primary)
        && let Some(from) = ui.input(|i| i.pointer.press_origin())
        && let Some(spot) = screen.near(map, from)
    {
        // showing all of the course would move the map under what is dragged
        map.look(screen.window);
        map.grab(spot, screen.on_course(from));
    }
    if response.clicked()
        && let Some(at) = pointer
    {
        map.chosen = screen.near(map, at);
    }
    let mut dropped = false;
    if map.drags() {
        if let Some(at) = pointer {
            map.drag_to(screen.on_course(at));
        }
        dropped = response.drag_stopped() || !response.dragged();
    } else if response.dragged() {
        let by = response.drag_delta() * scale * screen.window.pixel;
        screen.window.from[0] -= by.x;
        screen.window.from[1] -= by.y;
        map.look(screen.window);
    }
    if response.double_clicked() && map.chosen.is_none() {
        map.view = None;
    }
    if let Some(at) = response.hover_pos() {
        let (wheel, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        let zoom = (-wheel * 0.004).exp() / pinch;
        if zoom != 1.0 && zoom.is_finite() {
            ui.input_mut(|i| i.smooth_scroll_delta.y = 0.0);
            // what lies under the pointer stays there
            let [x, z] = screen.on_course(at);
            let mut w = screen.window;
            w.pixel = (w.pixel * zoom).clamp(0.02, 2000.0);
            let part = w.pixel / screen.window.pixel;
            w.from = [x - (x - w.from[0]) * part, z - (z - w.from[1]) * part];
            map.look(w);
        }
    }
    if response.hovered() && !map.drags() {
        let over = ui
            .input(|i| i.pointer.hover_pos())
            .and_then(|at| screen.near(map, at));
        if let Some(s) = over {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            let mut text = format!("{} {}", word(s.layer), s.n);
            if let Some(name) = map.name(s.layer, s.n) {
                text = format!("{text}: {name}");
            }
            response.clone().on_hover_text_at_pointer(text);
        }
    }
    screen.window = map.window(pixels);
    let painter = ui.painter_at(rect);
    let corner = egui::CornerRadius::same(RADIUS.card);
    painter.rect_filled(rect, corner, roles.surface_container_lowest);
    let dark = ui.visuals().dark_mode;
    if let Some((window, texture)) = map.picture(ui.ctx(), screen.window, dark, threads) {
        let at = screen.of(window);
        let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        inside.set_clip_rect(rect.intersect(ui.clip_rect()));
        egui::Image::from_texture(&texture).paint_at(&inside, at);
    }
    if let Ok(edit) = &map.edit {
        for &layer in &map.layers {
            draw(&painter, &screen, edit, layer);
        }
        if let Some(s) = map.chosen {
            // one of a layer that does not show does, while it is chosen
            draw_chosen(&painter, &screen, edit, s, roles);
        }
    }
    let note = match (map.waits(), map.ground()) {
        (true, _) => Some("The ground is being read…"),
        (false, None) => Some("No collision file beside it: the map has no ground"),
        _ => None,
    };
    if let Some(note) = note {
        let at = rect.left_bottom() + vec2(10.0, -8.0);
        let font = egui::TextStyle::Small.resolve(ui.style());
        painter.text(
            at,
            egui::Align2::LEFT_BOTTOM,
            note,
            font,
            roles.on_surface_variant,
        );
    }
    if dropped {
        pane.drop_course();
    }
}

/// The ways and entries of a layer.
fn draw(painter: &egui::Painter, screen: &Screen, edit: &Edit, layer: Layer) {
    let color = paint(layer);
    let at = |n: usize, place: usize| edit.place(layer, n, place).map(|p| screen.at(p));
    let seen = painter.clip_rect().expand(20.0);
    for (a, b, joins) in ways(edit, layer) {
        let (Some(a), Some(b)) = (at(a, 0), at(b, 0)) else {
            continue;
        };
        if !seen.intersects(Rect::from_two_pos(a, b)) {
            continue;
        }
        let stroke = Stroke::new(1.5, color);
        if joins {
            painter.extend(egui::Shape::dashed_line(&[a, b], stroke, 5.0, 4.0));
        } else {
            painter.line_segment([a, b], stroke);
        }
    }
    for n in 0..edit.count(layer) {
        let Some(from) = at(n, 0) else { continue };
        if layer == Layer::Checkpoints {
            let Some(to) = at(n, 1) else { continue };
            if !seen.intersects(Rect::from_two_pos(from, to)) {
                continue;
            }
            let key = edit.number(layer, n, "key").is_some_and(|k| k >= 0);
            painter.line_segment([from, to], Stroke::new(if key { 3.0 } else { 1.2 }, color));
            for p in [from, to] {
                painter.circle_filled(p, DOT - 1.0, color);
            }
            continue;
        }
        if !seen.contains(from) {
            continue;
        }
        if let Some(heading) = edit.heading(layer, n) {
            let to = from + egui::Vec2::from(heading) * 11.0;
            painter.line_segment([from, to], Stroke::new(1.5, color));
        }
        painter.circle_filled(from, DOT, color);
    }
}

/// The chosen entry with all its places, over everything else.
fn draw_chosen(painter: &egui::Painter, screen: &Screen, edit: &Edit, s: Spot, roles: &Roles) {
    let color = paint(s.layer);
    let at = |place: usize| edit.place(s.layer, s.n, place).map(|p| screen.at(p));
    let places: Vec<Pos2> = (0..s.layer.places()).filter_map(at).collect();
    let halo = Stroke::new(5.0, roles.on_surface);
    let line = Stroke::new(2.0, color);
    for other in places.iter().skip(1) {
        painter.line_segment([places[0], *other], halo);
        painter.line_segment([places[0], *other], line);
    }
    for (i, p) in places.iter().enumerate() {
        let more = if i == s.place { 3.0 } else { 1.0 };
        painter.circle_filled(*p, DOT + more + 2.0, roles.on_surface);
        painter.circle_filled(*p, DOT + more, color);
    }
}

/// The chosen entry: what it is, going to the next, adding, deleting, and its values.
fn side(ui: &mut Ui, roles: &Roles, pane: &mut TextPane, height: f32) {
    // what was typed for one that is no longer chosen counts too
    if (pane.map.as_ref()).is_some_and(|m| m.typed.as_ref().is_some_and(|t| Some(t.0) != m.chosen))
    {
        pane.settle_course();
    }
    let t = crate::look::of(ui);
    let quiet = |text: String| RichText::new(text).color(roles.on_surface_variant);
    let Some(map) = pane.map.as_mut() else { return };
    let Ok(edit) = &map.edit else { return };
    let Some(spot) = map.chosen else {
        let text = "Click a point to choose it, drag it to move it. Drag the map to move the view, \
                    the wheel zooms, a double-click shows all.";
        ui.add(egui::Label::new(quiet(text.into())).wrap());
        ui.add_space(6.0);
        ui.label("Choose the first of");
        for layer in Layer::ALL.into_iter().filter(|&l| edit.count(l) > 0) {
            if map.layers.contains(&layer) && ui.add(widgets::text(&t, word(layer))).clicked() {
                map.chosen = Some(Spot {
                    layer,
                    n: 0,
                    place: 0,
                });
            }
        }
        return;
    };
    let (layer, n) = (spot.layer, spot.n);
    let count = edit.count(layer);
    ui.label(RichText::new(word(layer)).family(egui::FontFamily::Name(MEDIUM.into())));
    let mut facts = format!("Number {n} of {count}, counted from 0");
    if let Some(name) = map.name(layer, n) {
        facts = format!("{facts}\n{name}");
    }
    if let Some(g) = edit.group_of(layer, n) {
        let what = if layer == Layer::Routes {
            "Route"
        } else {
            "Group"
        };
        facts = format!("{facts}\n{what} {g}");
    }
    ui.add(egui::Label::new(quiet(facts)).wrap());
    let cells = edit.cells(layer, n);
    let route = (layer == Layer::Routes)
        .then(|| edit.group_of(layer, n))
        .flatten();
    let (mut add, mut delete, mut to) = (false, false, None);
    let (mut new_route, mut no_route) = (false, false);
    ui.horizontal_wrapped(|ui| {
        let step = |ui: &mut Ui, icon, label: &str, there: bool| {
            ui.add_enabled(there, widgets::icon_button(&t, icon, label))
                .on_hover_text(label)
                .clicked()
        };
        if step(ui, Icon::ChevronLeft, "The one before", n > 0) {
            to = Some(n - 1);
        }
        if step(ui, Icon::ChevronRight, "The next one", n + 1 < count) {
            to = Some(n + 1);
        }
        add = ui
            .add(widgets::tonal(&t, "Add after").icon(Icon::Add))
            .on_hover_text("One more like it, on the way to the next one")
            .clicked();
        delete = ui
            .add(widgets::text(&t, "Delete").icon(Icon::Remove))
            .on_hover_text("Take it away (Delete)")
            .clicked();
        if route.is_some() {
            new_route = ui
                .add(widgets::text(&t, "Copy route"))
                .on_hover_text("One more route like this, as the last one")
                .clicked();
            no_route = ui
                .add(widgets::text(&t, "Delete route"))
                .on_hover_text("Take the whole route away, unless something follows it")
                .clicked();
        }
    });
    let mut done = None;
    let typed = &mut map.typed;
    let left = (height - (ui.cursor().top() - ui.min_rect().top())).max(80.0);
    egui::ScrollArea::vertical()
        .id_salt("course-values")
        .max_height(left)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            // the fields of another entry are others: what was typed there cannot be undone here
            let grid = egui::Grid::new("course-values-grid").num_columns(2);
            ui.push_id((layer, n), |ui| {
                grid.show(ui, |ui| {
                    for (name, value) in cells {
                        let label = ui.label(quiet(name.into()));
                        let mut mine = matches!(typed, Some((s, c, _)) if *s == spot && *c == name);
                        let mut text = match typed {
                            Some((_, _, text)) if mine => text.clone(),
                            _ => value,
                        };
                        let input = ui
                            .add(super::text_input(
                                egui::TextEdit::singleline(&mut text).desired_width(110.0),
                            ))
                            .labelled_by(label.id);
                        if input.changed() {
                            *typed = Some((spot, name, text.clone()));
                            mine = true;
                        }
                        // a press anywhere else leaves the field at once: the click may lead away
                        // from the map, and working on the map gives it the keys
                        let beside = input.has_focus()
                            && ui.input(|i| i.pointer.any_pressed())
                            && !input.contains_pointer();
                        if beside {
                            input.surrender_focus();
                        }
                        // also after the map did not show for a while
                        if mine && (beside || !input.has_focus()) {
                            *typed = None;
                            done = Some((name, text));
                        }
                        ui.end_row();
                    }
                });
            });
        });
    if let Some((name, text)) = done {
        pane.set_course_value(spot, name, &text);
    }
    let go = |pane: &mut TextPane, layer: Layer, n: usize| {
        if let Some(map) = &mut pane.map {
            map.typed = None;
            map.chosen = Some(Spot { layer, n, place: 0 });
        }
    };
    if let Some(n) = to {
        go(pane, layer, n);
    }
    if add && let Some(new) = pane.change_course(|e| e.add_after(layer, n)) {
        go(pane, layer, new);
    }
    if delete {
        remove(pane);
    }
    if let Some(route) = route {
        if new_route
            && let Some(new) = pane.change_course(|e| {
                let r = e.add_route(route)?;
                Ok(e.groups(Layer::Routes)[r].start)
            })
        {
            go(pane, layer, new);
        }
        if no_route
            && pane.change_course(|e| e.remove_route(route)).is_some()
            && let Some(map) = &mut pane.map
        {
            map.chosen = None;
        }
    }
}

/// Saving, taking steps back, and what became of it.
fn foot(ui: &mut Ui, roles: &Roles, pane: &mut TextPane) {
    let t = crate::look::of(ui);
    // what is being typed counts: the press on the button takes it over
    let typed = pane.map.as_ref().is_some_and(|m| m.typed.is_some());
    let unsaved = typed || pane.plain.as_ref().is_some_and(|p| p.text != p.saved);
    let (mut save, mut restore, mut back, mut again) = (false, false, false, false);
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        save = ui
            .add_enabled(
                unsaved,
                widgets::filled(&t, "Save to project").icon(Icon::Save),
            )
            .on_hover_text("Write the layout into the project; its original is kept")
            .clicked();
        if let Some(map) = &mut pane.map {
            back = ui
                .add_enabled(map.can_undo(), widgets::tonal(&t, "Undo").icon(Icon::Undo))
                .on_hover_text(shortcut!("Take the last change back (", " Z)"))
                .clicked();
            again = ui
                .add_enabled(map.can_redo(), widgets::text(&t, "Redo"))
                .on_hover_text(shortcut!("Make it again (", " Shift Z)"))
                .clicked();
            if ui
                .add(widgets::text(&t, "Fit").icon(Icon::CenterFocusStrong))
                .on_hover_text("Show all of the course")
                .clicked()
            {
                map.view = None;
            }
            widgets::switch(ui, &t, &mut map.follow, "Follow the ground")
                .on_hover_text("What is dragged keeps its height above the ground");
        }
        restore = ui
            .add(widgets::text(&t, "Restore original").icon(Icon::History))
            .on_hover_text("Put this file back as unpacked")
            .clicked();
    });
    let of_map = pane.map.as_ref().and_then(|m| m.status.as_ref());
    match of_map.or(pane.plain.as_ref().and_then(|p| p.status.as_ref())) {
        Some(Status::Info(line)) => {
            ui.label(RichText::new(line).color(roles.on_surface_variant));
        }
        Some(Status::Error(line)) => {
            ui.label(RichText::new(line).color(roles.warning));
        }
        None => {}
    }
    if save {
        pane.save_plain();
    }
    if restore {
        pane.restore_plain();
    }
    if back {
        pane.step_course(false);
    }
    if again {
        pane.step_course(true);
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::tests::{fixture, gpu_sized, harness, looks, state_at};
    use super::*;
    use crate::state::GuiState;
    use citrustool_archive::testing::sarc_bytes;
    use citrustool_model::testing::kcl_bytes;
    use citrustool_text::testing::course_bytes;

    const COURSE: &str = "0000/romfs/Course/Test.szs::Test.kmp";

    /// The shared fixture with a course in its archive, opened.
    fn open() -> (super::super::tests::Fixture, Harness<'static, GuiState>) {
        let f = fixture();
        let courses = f.dir.path().join("project/0000/romfs/Course");
        std::fs::create_dir_all(&courses).unwrap();
        let mut edit = Edit::read(&course_bytes(3100)).unwrap();
        // apart from each other, over the ground and beside it
        for (layer, n, place, x, z) in [
            (Layer::Drivers, 0, 0, 10.0, 5.0),
            (Layer::Drivers, 1, 0, 60.0, 90.0),
            (Layer::Checkpoints, 0, 0, -40.0, 60.0),
            (Layer::Checkpoints, 0, 1, -40.0, 90.0),
            (Layer::Respawns, 0, 0, 90.0, 20.0),
        ] {
            let y = Some(12.0);
            edit.move_to(layer, n, place, Place { x, y, z });
        }
        let szs = sarc_bytes(
            false,
            4,
            &[
                ("Test.kcl", &kcl_bytes(true)),
                ("Test.kmp", &edit.bytes().unwrap()),
            ],
        );
        std::fs::write(courses.join("Test.szs"), szs).unwrap();
        let mut h = harness(state_at(&f, "project/"));
        h.state_mut().open_files(Some(COURSE.into()));
        h.run_steps(6);
        (f, h)
    }

    fn map<'h>(h: &'h mut Harness<'static, GuiState>) -> &'h mut CourseMap {
        h.state_mut().texts[0].map.as_mut().unwrap()
    }

    /// Where a place lies on the screen.
    fn on_screen(h: &mut Harness<'static, GuiState>, layer: Layer, n: usize, place: usize) -> Pos2 {
        let rect = h.get_by_label_contains("Map of the course").rect();
        let scale = h.ctx.pixels_per_point();
        let pixels = [rect.width() * scale, rect.height() * scale].map(|v| v.round() as usize);
        let map = map(h);
        let window = map.window(pixels);
        let screen = Screen {
            rect,
            window,
            scale,
        };
        screen.at(map.edit.as_ref().unwrap().place(layer, n, place).unwrap())
    }

    fn drag(h: &mut Harness<'static, GuiState>, from: Pos2, to: Pos2) {
        h.hover_at(from);
        h.run_steps(1);
        h.drag_at(from);
        h.run_steps(1);
        h.hover_at(from + (to - from) / 2.0);
        h.run_steps(1);
        h.hover_at(to);
        h.run_steps(1);
        h.drop_at(to);
        h.run_steps(2);
    }

    fn place(h: &mut Harness<'static, GuiState>, layer: Layer, n: usize) -> Place {
        let map = map(h);
        map.edit.as_ref().unwrap().place(layer, n, 0).unwrap()
    }

    fn text(h: &Harness<'static, GuiState>) -> String {
        h.state().texts[0].plain.as_ref().unwrap().text.clone()
    }

    #[test]
    fn a_point_is_dragged_and_saved() {
        let (f, mut h) = open();
        h.get_by_label("Map, simple");
        assert!(map(&mut h).ground().is_some());
        let before = text(&h);
        let from = on_screen(&mut h, Layer::Drivers, 0, 0);
        let old = place(&mut h, Layer::Drivers, 0);
        let to = on_screen(&mut h, Layer::Respawns, 0, 0) + vec2(40.0, 40.0);
        drag(&mut h, from, to);
        let new = place(&mut h, Layer::Drivers, 0);
        assert!(new.x > old.x + 50.0 && new.z > old.z, "{old:?} {new:?}");
        // out there is no ground: it stays as high as it was
        assert_eq!(new.y, Some(12.0));
        let landed = on_screen(&mut h, Layer::Drivers, 0, 0);
        assert!((landed - to).length() < 1.5, "{landed:?} {to:?}");
        assert_ne!(text(&h), before);
        h.get_by_label_contains("Driver route 0 chosen");
        // one step back, and on again
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.run_steps(2);
        assert_eq!(text(&h), before);
        assert!(!map(&mut h).can_undo());
        h.get_by_label("Redo").click();
        h.run_steps(2);
        assert_eq!(place(&mut h, Layer::Drivers, 0), new);
        h.get_by_label("Save to project").click();
        h.run_steps(3);
        h.get_by_label_contains("Saved to the project");
        let project = f.dir.path().join("project");
        let b = citrustool_archive::members::read(&project, COURSE).unwrap();
        let there = Edit::read(&b).unwrap().place(Layer::Drivers, 0, 0);
        assert_eq!(there, Some(new));
        h.get_by_label("Restore original").click();
        h.run_steps(3);
        assert_eq!(text(&h), before);
        assert_eq!(place(&mut h, Layer::Drivers, 0), old);
    }

    #[test]
    fn a_drag_beside_every_point_moves_the_map() {
        let (_f, mut h) = open();
        let before = text(&h);
        let rect = h.get_by_label_contains("Map of the course").rect();
        let was = on_screen(&mut h, Layer::Drivers, 0, 0);
        let from = rect.right_bottom() - vec2(30.0, 30.0);
        drag(&mut h, from, from - vec2(25.0, 10.0));
        let now = on_screen(&mut h, Layer::Drivers, 0, 0);
        assert!(
            (now - was - vec2(-25.0, -10.0)).length() < 1.0,
            "{was:?} {now:?}"
        );
        assert_eq!(text(&h), before);
        // the wheel zooms, and what lies under the pointer stays there
        h.hover_at(now);
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, 60.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        let pixel = map(&mut h).view.unwrap().1;
        h.run_steps(8);
        assert!(map(&mut h).view.unwrap().1 < pixel);
        let after = on_screen(&mut h, Layer::Drivers, 0, 0);
        assert!((after - now).length() < 1.0, "{now:?} {after:?}");
        h.get_by_label("Fit").click();
        h.run_steps(2);
        assert!(map(&mut h).view.is_none());
    }

    #[test]
    fn what_is_dragged_follows_the_ground() {
        let (_f, mut h) = open();
        let map = map(&mut h);
        let spot = Spot {
            layer: Layer::Drivers,
            n: 0,
            place: 0,
        };
        // 12 over the ground, which is flat at 0
        map.edit.as_mut().unwrap().move_to(
            Layer::Drivers,
            0,
            0,
            Place {
                x: 10.0,
                y: Some(12.0),
                z: 5.0,
            },
        );
        map.grab(spot, [100.0, 100.0]);
        map.drag_to([95.0, 102.0]);
        let at = |map: &CourseMap| map.edit.as_ref().unwrap().place(Layer::Drivers, 0, 0);
        let near = |p: Option<Place>, y: f32| (p.unwrap().y.unwrap() - y).abs() < 1e-3;
        assert!(near(at(map), 12.0));
        // off the ground it stays as high
        map.drag_to([600.0, 100.0]);
        assert!(near(at(map), 12.0));
        // a checkpoint has no height to follow with
        let end = Spot {
            layer: Layer::Checkpoints,
            n: 0,
            place: 1,
        };
        map.grab(end, [0.0, 0.0]);
        map.drag_to([1.0, 1.0]);
        let end = map.edit.as_ref().unwrap().place(Layer::Checkpoints, 0, 1);
        assert_eq!(end.map(|p| (p.x, p.y, p.z)), Some((-39.0, None, 91.0)));
        assert!(h.state().texts[0].plain.is_some());
    }

    #[test]
    fn entries_are_added_deleted_and_changed_beside_the_map() {
        let (_f, mut h) = open();
        let before = text(&h);
        let at = on_screen(&mut h, Layer::Respawns, 0, 0);
        h.hover_at(at);
        h.run_steps(1);
        h.drag_at(at);
        h.run_steps(1);
        h.drop_at(at);
        h.run_steps(2);
        h.get_by_label_contains("Number 0 of 1, counted from 0");
        // the checkpoints lead to it
        h.get_by_label("Delete").click();
        h.run_steps(2);
        h.get_by_label_contains("[checkpoints] 0 leads to it");
        assert_eq!(text(&h), before);
        h.get_by_label("Add after").click();
        h.run_steps(2);
        h.get_by_label_contains("Number 1 of 2");
        h.key_press(egui::Key::Delete);
        h.run_steps(2);
        assert_eq!(text(&h), before);
        // a value typed in counts once it is left
        map(&mut h).chosen = Some(Spot {
            layer: Layer::Objects,
            n: 0,
            place: 0,
        });
        h.run_steps(2);
        let field = |h: &Harness<'static, GuiState>| {
            h.get_by_role_and_label(egui::accesskit::Role::TextInput, "object")
                .click();
        };
        field(&h);
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(1);
        h.event(egui::Event::Text("103".into()));
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        let object = |h: &mut Harness<'static, GuiState>| {
            let edit = map(h).edit.as_ref().unwrap();
            edit.number(Layer::Objects, 0, "object")
        };
        assert_eq!(object(&mut h), Some(103));
        assert_ne!(text(&h), before);
        // and once another point is chosen
        field(&h);
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(1);
        h.event(egui::Event::Text("104".into()));
        h.run_steps(1);
        h.drag_at(at);
        h.run_steps(1);
        h.drop_at(at);
        h.run_steps(2);
        h.get_by_label_contains("Respawn points 0 chosen");
        assert_eq!(object(&mut h), Some(104));
    }

    fn choose(h: &mut Harness<'static, GuiState>, layer: Layer, n: usize) {
        map(h).chosen = Some(Spot { layer, n, place: 0 });
        h.run_steps(2);
    }

    /// Types `text` over the value `name` of the chosen entry, and stays in the field.
    fn type_in(h: &mut Harness<'static, GuiState>, name: &str, text: &str) {
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, name)
            .click();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(1);
        h.event(egui::Event::Text(text.into()));
        h.run_steps(1);
    }

    fn object(h: &mut Harness<'static, GuiState>) -> Option<i64> {
        let edit = map(h).edit.as_ref().unwrap();
        edit.number(Layer::Objects, 0, "object")
    }

    #[test]
    fn a_typed_value_counts_whichever_way_the_field_is_left() {
        let (f, mut h) = open();
        choose(&mut h, Layer::Objects, 0);
        type_in(&mut h, "object", "103");
        assert_eq!(object(&mut h), Some(101));
        h.get_by_label("Expert").click();
        h.run_steps(3);
        assert!(text(&h).contains("\n0,103,"));
        h.get_by_label("Simple").click();
        h.run_steps(3);
        // to another file, first without the mouse
        type_in(&mut h, "object", "106");
        assert_eq!(h.state().texts[0].unsaved_flow(), Some(COURSE));
        h.state_mut()
            .open_files(Some("0000/romfs/Course/Test.szs::Test.kcl".into()));
        h.run_steps(3);
        h.state_mut().open_files(Some(COURSE.into()));
        h.run_steps(6);
        assert_eq!(object(&mut h), Some(106));
        choose(&mut h, Layer::Objects, 0);
        type_in(&mut h, "object", "104");
        h.get_by_label("a.txt").click();
        h.run_steps(3);
        assert!(h.query_by_label_contains("Map of the course").is_none());
        h.state_mut().open_files(Some(COURSE.into()));
        h.run_steps(6);
        assert_eq!(object(&mut h), Some(104));
        // with one click it is saved, also where nothing else is to be
        h.get_by_label("Save to project").click();
        h.run_steps(3);
        assert_eq!(saved_object(&f), Some(104));
        assert!(!can_save(&h));
        choose(&mut h, Layer::Objects, 0);
        type_in(&mut h, "object", "105");
        assert!(can_save(&h));
        h.get_by_label("Save to project").click();
        h.run_steps(3);
        h.get_by_label_contains("Saved to the project");
        assert_eq!(saved_object(&f), Some(105));
    }

    fn saved_object(f: &super::super::tests::Fixture) -> Option<i64> {
        let project = f.dir.path().join("project");
        let b = citrustool_archive::members::read(&project, COURSE).unwrap();
        (Edit::read(&b).unwrap()).number(Layer::Objects, 0, "object")
    }

    fn can_save(h: &Harness<'static, GuiState>) -> bool {
        let button = h.get_by_label("Save to project");
        !button.accesskit_node().is_disabled()
    }

    #[test]
    fn a_value_typed_beside_the_map_replaces_nothing_in_the_tables() {
        let (f, mut h) = open();
        choose(&mut h, Layer::Objects, 0);
        type_in(&mut h, "object", "103");
        // the press and the release within one frame
        let at = h.get_by_label("Expert").rect().center();
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.run_steps(3);
        assert!(h.query_by_label_contains("Map of the course").is_none());
        assert!(text(&h).contains("\n0,103,"));
        let plain = h.state_mut().texts[0].plain.as_mut().unwrap();
        plain.text = plain.text.replace("\n0,103,", "\n0,107,");
        h.run_steps(2);
        h.get_by_label("Save to project").click();
        h.run_steps(3);
        assert_eq!(saved_object(&f), Some(107));
        h.get_by_label("Simple").click();
        h.run_steps(3);
        assert_eq!(object(&mut h), Some(107));
        // nor does one that is older than the text
        let pane = &mut h.state_mut().texts[0];
        let spot = Spot {
            layer: Layer::Objects,
            n: 0,
            place: 0,
        };
        pane.map.as_mut().unwrap().typed = Some((spot, "object", "108".into()));
        let plain = pane.plain.as_mut().unwrap();
        plain.text = plain.text.replace("\n0,107,", "\n0,109,");
        pane.save_plain();
        assert_eq!(saved_object(&f), Some(109));
        // what was typed goes with everything else that is put back
        h.run_steps(2);
        let pane = &mut h.state_mut().texts[0];
        pane.map.as_mut().unwrap().typed = Some((spot, "object", "110".into()));
        pane.restore_plain();
        h.run_steps(3);
        assert_eq!(object(&mut h), Some(101));
        assert!(text(&h).contains("\n0,101,"));
    }

    #[test]
    fn a_value_that_is_refused_is_said_with_what_is_saved() {
        let (f, mut h) = open();
        let from = on_screen(&mut h, Layer::Drivers, 0, 0);
        drag(&mut h, from, from + vec2(30.0, 20.0));
        choose(&mut h, Layer::Objects, 0);
        type_in(&mut h, "object", "99999999");
        h.get_by_label("Save to project").click();
        h.run_steps(3);
        h.get_by_label_contains("Saved to the project");
        h.get_by_label_contains("Not taken over: course layout: object: a whole number");
        assert_eq!(saved_object(&f), Some(101));
        // said once, and not of a value that was right in the end
        type_in(&mut h, "object", "99999999");
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        h.get_by_label_contains("a whole number from 0 to 65535");
        // another file that is put back does not take it away
        h.state_mut().open_files(Some("0000/romfs/a.txt".into()));
        h.run_steps(3);
        h.get_by_label("Restore original").click();
        h.run_steps(3);
        h.state_mut().open_files(Some(COURSE.into()));
        h.run_steps(6);
        h.get_by_label_contains("a whole number from 0 to 65535");
        // and the tables show it until something is changed in them
        h.get_by_label("Expert").click();
        h.run_steps(3);
        h.get_by_label_contains("Not taken over: course layout: object: a whole number");
        let plain = h.state_mut().texts[0].plain.as_mut().unwrap();
        plain.text = plain.text.replace("\n0,101,", "\n0,107,");
        h.run_steps(2);
        assert!(h.query_by_label_contains("Not taken over").is_none());
        h.run_steps(2);
        h.get_by_label("Save to project").click();
        h.run_steps(3);
        assert_eq!(saved_object(&f), Some(107));
        h.get_by_label_contains("Saved to the project");
        assert!(h.query_by_label_contains("Not taken over").is_none());
        h.get_by_label("Simple").click();
        h.run_steps(3);
        assert!(h.query_by_label_contains("a whole number from").is_none());
        // nor of an entry that could not be taken away
        let from = on_screen(&mut h, Layer::Drivers, 1, 0);
        drag(&mut h, from, from + vec2(-30.0, -20.0));
        choose(&mut h, Layer::Respawns, 0);
        h.key_press(egui::Key::Delete);
        h.run_steps(2);
        h.get_by_label_contains("leads to it");
        h.get_by_label("Save to project").click();
        h.run_steps(3);
        h.get_by_label_contains("Saved to the project");
        assert!(h.query_by_label_contains("Not taken over").is_none());
        // a value that is taken over puts it away
        choose(&mut h, Layer::Objects, 0);
        type_in(&mut h, "object", "102");
        h.get_by_label("Save to project").click();
        h.run_steps(3);
        h.get_by_label_contains("Saved to the project");
        assert!(h.query_by_label_contains("Not taken over").is_none());
        assert_eq!(saved_object(&f), Some(102));
    }

    #[test]
    fn work_on_the_map_gives_it_the_keys() {
        let (_f, mut h) = open();
        choose(&mut h, Layer::Respawns, 0);
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "x")
            .click();
        h.run_steps(2);
        let before = text(&h);
        let from = on_screen(&mut h, Layer::Drivers, 0, 0);
        drag(&mut h, from, from + vec2(30.0, 20.0));
        assert_ne!(text(&h), before);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.run_steps(2);
        assert_eq!(text(&h), before);
        assert_eq!(map(&mut h).edit.as_ref().unwrap().count(Layer::Drivers), 2);
        h.key_press(egui::Key::Delete);
        h.run_steps(2);
        let left = map(&mut h).edit.as_ref().unwrap().count(Layer::Drivers);
        assert_eq!(left, 1);
        // from the search as well, and from what Tab went to
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        h.run_steps(2);
        assert!(h.ctx.memory(|m| m.focused()).is_some());
        let before = text(&h);
        let from = on_screen(&mut h, Layer::Drivers, 0, 0);
        drag(&mut h, from, from + vec2(30.0, 20.0));
        assert_ne!(text(&h), before);
        assert_eq!(h.ctx.memory(|m| m.focused()), None);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.run_steps(2);
        assert_eq!(text(&h), before);
    }

    #[test]
    fn no_key_changes_a_course_that_is_dragged_or_covered() {
        let (_f, mut h) = open();
        let other = place(&mut h, Layer::Drivers, 1);
        let from = on_screen(&mut h, Layer::Drivers, 0, 0);
        let before = text(&h);
        h.hover_at(from);
        h.run_steps(1);
        h.drag_at(from);
        h.run_steps(1);
        h.hover_at(from + vec2(20.0, 0.0));
        h.run_steps(1);
        h.key_press(egui::Key::Delete);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.run_steps(1);
        // the wheel turns under it: it stays under the pointer
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, 60.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(8);
        let to = from + vec2(40.0, 10.0);
        h.hover_at(to);
        h.run_steps(1);
        h.drop_at(to);
        h.run_steps(2);
        let landed = on_screen(&mut h, Layer::Drivers, 0, 0);
        assert!((landed - to).length() < 1.5, "{landed:?} {to:?}");
        assert_eq!(map(&mut h).edit.as_ref().unwrap().count(Layer::Drivers), 2);
        assert_eq!(place(&mut h, Layer::Drivers, 1), other);
        // under a sheet the course is safe
        let dragged = text(&h);
        assert_ne!(dragged, before);
        h.state_mut().sheet = Some(crate::state::Sheet::Shortcuts);
        h.run_steps(3);
        h.get_by_label("Take the chosen point of the course map away");
        h.key_press(egui::Key::Delete);
        h.run_steps(2);
        assert_eq!(text(&h), dragged);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.run_steps(2);
        assert_eq!(text(&h), dragged);
        h.state_mut().sheet = None;
        h.run_steps(3);
        // and under the menu
        h.get_by_label("CitrusTool menu").click();
        h.run_steps(3);
        assert!(h.state().menu_open);
        assert!(map(&mut h).chosen.is_some());
        h.key_press(egui::Key::Delete);
        h.run_steps(2);
        assert_eq!(text(&h), dragged);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.run_steps(2);
        assert_eq!(text(&h), dragged);
    }

    #[test]
    fn after_a_step_back_no_point_is_chosen_that_was_not() {
        let (_f, mut h) = open();
        choose(&mut h, Layer::Drivers, 0);
        let before = text(&h);
        h.get_by_label("Add after").click();
        h.run_steps(2);
        assert_eq!(map(&mut h).chosen.map(|s| s.n), Some(1));
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.run_steps(2);
        assert_eq!(text(&h), before);
        assert_eq!(map(&mut h).chosen, None);
        h.key_press(egui::Key::Delete);
        h.run_steps(2);
        assert_eq!(text(&h), before);
        // a step that only moved something keeps it
        let from = on_screen(&mut h, Layer::Drivers, 0, 0);
        drag(&mut h, from, from + vec2(30.0, 20.0));
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.run_steps(2);
        assert_eq!(map(&mut h).chosen.map(|s| s.n), Some(0));
    }

    #[test]
    fn the_tables_and_the_map_are_the_same_layout() {
        let (_f, mut h) = open();
        h.get_by_label("Expert").click();
        h.run_steps(2);
        h.get_by_label("The text");
        let open = h.state_mut().texts[0].plain.as_mut().unwrap();
        let good = open.text.clone();
        open.text = good.replace("[route points]\nno,x,y,z,setting,value E\n0,1,2,3", "$");
        assert_ne!(open.text, good);
        open.text = open
            .text
            .replace('$', "[route points]\nno,x,y,z,setting,value E\n0,7,2,3");
        h.get_by_label("Simple").click();
        h.run_steps(3);
        assert_eq!(place(&mut h, Layer::Routes, 0).x, 7.0);
        h.get_by_label("Undo").click();
        h.run_steps(2);
        assert_eq!(text(&h), good);
        // what is no layout says so, and is not lost
        h.state_mut().texts[0].plain.as_mut().unwrap().text = "[areas]".into();
        h.run_steps(3);
        h.get_by_label_contains("The tables in the expert view have to be right first");
        h.get_by_label("Undo").click();
        h.run_steps(2);
        assert_eq!(text(&h), good);
        // by the key as well, and there is nothing there to delete
        h.state_mut().texts[0].plain.as_mut().unwrap().text = "[areas]".into();
        h.run_steps(3);
        h.key_press(egui::Key::Delete);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.run_steps(2);
        assert_eq!(text(&h), good);
        h.get_by_label_contains("Map of the course");
    }

    /// The map in every look, to `$CITRUSTOOL_PNG_DIR`: a drawn course, or the one at
    /// `$CITRUSTOOL_COURSE` in the project `$CITRUSTOOL_PROJECT` (needs a GPU; run by hand with
    /// `-- --ignored`).
    #[test]
    #[ignore = "renders PNGs on the GPU; needs CITRUSTOOL_PNG_DIR"]
    fn renders_the_course_map() {
        let dir = std::path::PathBuf::from(std::env::var("CITRUSTOOL_PNG_DIR").unwrap());
        let (f, _) = open();
        let mut path = COURSE.to_string();
        if let (Some(project), Ok(course)) = (
            std::env::var_os("CITRUSTOOL_PROJECT"),
            std::env::var("CITRUSTOOL_COURSE"),
        ) {
            let romfs = std::path::Path::new(&project).join("0000/romfs");
            let to = f.dir.path().join("project/0000/romfs");
            for file in ["RaceCommon.szs", &format!("Course/{course}.szs")] {
                std::fs::copy(romfs.join(file), to.join(file)).unwrap();
            }
            path = std::env::var("CITRUSTOOL_MEMBER").unwrap();
        }
        for (look, theme, seed, size) in looks() {
            let mut h = gpu_sized(state_at(&f, "project/"), theme, seed, size);
            h.state_mut().open_files(Some(path.clone()));
            h.run_steps(8);
            for (name, chosen) in [
                ("course", None),
                ("course-chosen", Some(Layer::Checkpoints)),
            ] {
                let map = h.state_mut().texts[0].map.as_mut().unwrap();
                map.chosen = chosen.map(|layer| Spot {
                    layer,
                    n: 0,
                    place: 0,
                });
                h.run_steps(4);
                let to = dir.join(format!("{look}{name}.png"));
                h.render().unwrap().save(to).unwrap();
            }
        }
    }
}
