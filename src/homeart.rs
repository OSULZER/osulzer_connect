//! The moving ASCII picture behind the start page: a flight through stars.

use eframe::egui::{self, Color32};

/// How many stars there are; only some are in view at a time.
pub const STARS: usize = 420;
/// How far a star comes per second (1 = the whole way from far to here).
const SPEED: f32 = 0.12;

/// A number from 0 to 1 that is always the same for the same star and purpose.
fn fixed(star: usize, purpose: u32) -> f32 {
    let mut h = (star as u32).wrapping_mul(0x9E37_79B1) ^ purpose.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// Where a star is at a time: across and down (each from -1 to 1, the middle is 0) and how near
/// it is (0 = far, 1 = here). `None` while it is out of view.
pub fn star(star: usize, time: f32) -> Option<(f32, f32, f32)> {
    let far = 1.0 - (fixed(star, 3) + time * SPEED).rem_euclid(1.0);
    let far = far.max(0.02);
    let (x, y) = ((fixed(star, 1) * 2.0 - 1.0) / far, (fixed(star, 2) * 2.0 - 1.0) / far);
    (x.abs() < 1.0 && y.abs() < 1.0).then_some((x, y, 1.0 - far))
}

/// The sign for a star: the nearer, the bigger.
pub fn sign(near: f32) -> &'static str {
    if near > 0.8 {
        "*"
    } else if near > 0.55 {
        "+"
    } else {
        "."
    }
}

/// Paints the stars into `rect`: far ones in `far` colour, the nearest in `near`, fading in from `bg`.
pub fn paint(painter: &egui::Painter, rect: egui::Rect, time: f32, bg: Color32, far: Color32, near: Color32) {
    let font = egui::FontId::monospace(14.0);
    let cell = painter.layout_no_wrap("M".to_string(), font.clone(), bg).size();
    if cell.x < 1.0 || cell.y < 1.0 {
        return;
    }
    let painter = painter.with_clip_rect(rect);
    for i in 0..STARS {
        let Some((x, y, n)) = star(i, time) else { continue };
        // On the sign grid, so it looks like text and not like dots.
        let col = ((x + 1.0) / 2.0 * rect.width() / cell.x).floor();
        let row = ((y + 1.0) / 2.0 * rect.height() / cell.y).floor();
        // A few steps of brightness only, so the laid-out signs are reused.
        let step = ((0.4 + n * 0.6) * 6.0).round() / 6.0;
        let color = crate::theme::tint(bg, if n > 0.8 { near } else { far }, step);
        painter.text(rect.left_top() + egui::vec2(col * cell.x, row * cell.y), egui::Align2::LEFT_TOP, sign(n), font.clone(), color);
    }
}

/// The moving stars behind a page with the background `bg`. `still` gives the same picture
/// every time (for screenshots).
pub fn show(ui: &egui::Ui, rect: egui::Rect, bg: Color32, still: bool) {
    let time = if still { 4.0 } else { ui.input(|i| i.time) as f32 };
    let p = crate::theme::pal();
    paint(ui.painter(), rect, time, bg, crate::theme::tint(bg, p.accent, 0.75), crate::theme::tint(bg, p.primary, 0.75));
    // Moving whenever the page can be seen, with or without focus; no repaints while minimized.
    let minimized = ui.input(|i| i.viewport().minimized).unwrap_or(false);
    if keeps_moving(still, minimized) {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
    }
}

/// Whether the stars ask for the next picture: not in screenshots, not while the window is minimized.
fn keeps_moving(still: bool, minimized: bool) -> bool {
    !still && !minimized
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stars_move_without_focus_but_not_when_minimized() {
        assert!(keeps_moving(false, false));
        assert!(!keeps_moving(false, true));
        assert!(!keeps_moving(true, false));
    }

    #[test]
    fn a_star_comes_nearer_and_moves_away_from_the_middle() {
        let i = (0..STARS).find(|&i| star(i, 0.0).is_some_and(|(_, _, n)| n < 0.3) && star(i, 1.0).is_some()).unwrap();
        let (x0, y0, n0) = star(i, 0.0).unwrap();
        let (x1, y1, n1) = star(i, 1.0).unwrap();
        assert!(n1 > n0);
        assert!(x1.hypot(y1) > x0.hypot(y0));
    }

    #[test]
    fn stars_are_only_shown_inside_the_page_and_many_are_in_view() {
        for time in [0.0, 2.5, 100.0, 5000.0] {
            let seen: Vec<_> = (0..STARS).filter_map(|i| star(i, time)).collect();
            assert!(seen.len() > 60, "{} stars at {time}", seen.len());
            assert!(seen.iter().all(|(x, y, n)| x.abs() < 1.0 && y.abs() < 1.0 && (0.0..=1.0).contains(n)));
        }
    }

    #[test]
    fn a_star_is_at_the_same_place_at_the_same_time() {
        assert_eq!(star(17, 3.25), star(17, 3.25));
    }

    #[test]
    fn near_stars_have_the_bigger_sign() {
        assert_eq!(sign(0.1), ".");
        assert_eq!(sign(0.6), "+");
        assert_eq!(sign(0.9), "*");
    }
}
