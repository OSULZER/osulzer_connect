//! The pieces of the settings window: the areas in its side list, and groups of rows with a name
//! and a short explanation on the left and the control on the right.

use eframe::egui::{self, Color32, RichText, Vec2};

use crate::theme;

/// The areas of the settings window, in the order of the side list: number, sign, the keys of
/// name and explanation, and whether a new part of the list starts here (the key of its heading).
pub const AREAS: [(u8, &str, &str, &str, Option<&str>); 6] = [
    (0, "⚙", "set.area.general", "set.area.general_sub", Some("set.nav.program")),
    (1, "🎨", "set.area.look", "set.area.look_sub", None),
    (2, "⌨", "set.area.terminal", "set.area.terminal_sub", None),
    (3, "🔌", "set.area.connections", "set.area.connections_sub", Some("set.nav.connect")),
    (4, "🔑", "set.area.security", "set.area.security_sub", None),
    (5, "💬", "set.area.ai", "set.area.ai_sub", None),
];

/// Whether what is typed into the search field finds a setting: every typed word occurs in one
/// of its texts, in any case. Nothing typed finds everything.
pub fn matches(query: &str, texts: &[&str]) -> bool {
    let all = texts.join(" ").to_lowercase();
    query.split_whitespace().all(|w| all.contains(&w.to_lowercase()))
}

/// A switch: on or off.
pub fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let p = theme::pal();
    let (rect, mut r) = ui.allocate_exact_size(Vec2::new(36.0, 20.0), egui::Sense::click());
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    let how = ui.ctx().animate_bool(r.id, *on);
    let off = theme::tint(p.card, p.text, 0.22);
    ui.painter().rect_filled(rect, 10.0, theme::tint(off, p.accent, how));
    let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, how);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 7.0, Color32::WHITE);
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The rows of one group. With something in the search field only the rows it finds are drawn.
pub struct Rows<'a> {
    ui: &'a mut egui::Ui,
    query: &'a str,
    title: &'a str,
    /// Only count what would be shown.
    dry: bool,
    pub shown: usize,
}

impl Rows<'_> {
    fn takes(&mut self, texts: &[&str]) -> bool {
        let mut all = texts.to_vec();
        all.push(self.title);
        if !matches(self.query, &all) {
            return false;
        }
        self.shown += 1;
        if self.dry {
            return false;
        }
        if self.shown > 1 {
            let (line, _) = self.ui.allocate_exact_size(Vec2::new(self.ui.available_width(), 1.0), egui::Sense::hover());
            self.ui.painter().hline(line.x_range(), line.center().y, egui::Stroke::new(1.0, theme::pal().border.gamma_multiply(0.5)));
        }
        true
    }

    /// A setting: its name and explanation on the left, `control` on the right.
    pub fn row(&mut self, label: &str, hint: &str, control: impl FnOnce(&mut egui::Ui)) {
        if !self.takes(&[label, hint]) {
            return;
        }
        let p = theme::pal();
        self.ui.horizontal(|ui| {
            ui.set_min_height(34.0);
            let left = (ui.available_width() * 0.52).max(180.0);
            ui.vertical(|ui| {
                ui.set_width(left);
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(egui::Label::new(RichText::new(label).color(p.text)).wrap());
                if !hint.is_empty() {
                    ui.add(egui::Label::new(RichText::new(hint).small().color(p.weak)).wrap());
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
        });
    }

    /// A setting that is on or off.
    pub fn toggle(&mut self, label: &str, hint: &str, on: &mut bool) {
        self.row(label, hint, |ui| {
            toggle(ui, on);
        });
    }

    /// Something larger than a row (a list, a form): found by the group's name or by `words`.
    pub fn block(&mut self, words: &str, content: impl FnOnce(&mut egui::Ui)) {
        if self.takes(&[words]) {
            content(self.ui);
        }
    }
}

/// A group of settings under a heading. `rows` is run twice while something is searched: once
/// to see whether anything is found, so that a group without a hit shows nothing at all.
pub fn group(ui: &mut egui::Ui, query: &str, title: &str, mut rows: impl FnMut(&mut Rows)) -> bool {
    if !query.trim().is_empty() {
        let mut dry = Rows { ui, query, title, dry: true, shown: 0 };
        rows(&mut dry);
        if dry.shown == 0 {
            return false;
        }
    }
    let p = theme::pal();
    ui.add_space(10.0);
    ui.label(RichText::new(title.to_uppercase()).size(11.0).color(p.weak));
    ui.add_space(3.0);
    egui::Frame::new().fill(p.card).stroke(egui::Stroke::new(1.0, p.border.gamma_multiply(0.6))).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 5.0;
        rows(&mut Rows { ui, query, title, dry: false, shown: 0 });
    });
    true
}

/// One entry of the side list. Returns whether it was clicked.
pub fn nav_item(ui: &mut egui::Ui, icon: &str, label: &str, selected: bool) -> bool {
    let p = theme::pal();
    let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), egui::Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 6.0, theme::tint(p.panel, p.accent, 0.35));
        ui.painter().rect_filled(egui::Rect::from_min_size(rect.left_top() + Vec2::new(0.0, 6.0), Vec2::new(3.0, 18.0)), 1.5, p.accent);
    } else if r.hovered() {
        ui.painter().rect_filled(rect, 6.0, theme::tint(p.panel, p.text, 0.07));
    }
    ui.painter().text(egui::pos2(rect.left() + 20.0, rect.center().y), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(14.0), if selected { p.text } else { p.weak });
    ui.painter().text(egui::pos2(rect.left() + 38.0, rect.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(13.5), p.text);
    r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_finds_a_setting_by_any_of_its_words_in_any_case() {
        assert!(matches("", &["Language"]));
        assert!(matches("  ", &["Language"]));
        assert!(matches("lang", &["Language", ""]));
        assert!(matches("update github", &["Check for updates", "Asks GitHub once a day"]));
        assert!(!matches("update proxy", &["Check for updates", "Asks GitHub once a day"]));
        assert!(!matches("font", &["Language"]));
    }

    #[test]
    fn every_area_has_its_own_number_and_the_list_has_two_parts() {
        let mut numbers: Vec<u8> = AREAS.iter().map(|a| a.0).collect();
        numbers.dedup();
        assert_eq!(numbers, [0, 1, 2, 3, 4, 5]);
        assert_eq!(AREAS.iter().filter(|a| a.4.is_some()).count(), 2);
    }
}
