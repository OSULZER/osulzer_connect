//! Pure helpers for the RDP tab (no network, no egui state).

use crate::ftp::remote::HostKeyVerdict;

/// The server's certificate against the one accepted before: same → go on, none → ask,
/// another → refuse (possible attack), never offer to accept.
pub fn cert_verdict(trusted: Option<&str>, fingerprint: &str) -> HostKeyVerdict {
    match trusted {
        Some(t) if t == fingerprint => HostKeyVerdict::Accept,
        Some(_) => HostKeyVerdict::Refuse,
        None => HostKeyVerdict::Ask,
    }
}

/// "DOM\anna" is user anna in domain DOM; "anna@dom.local" (UPN) and "anna" stay as they are.
pub fn split_user(user: &str) -> (String, Option<String>) {
    match user.trim().split_once('\\') {
        Some((d, u)) if !d.is_empty() && !u.is_empty() => (u.to_string(), Some(d.to_string())),
        _ => (user.trim().to_string(), None),
    }
}

/// The session's resolution: "1280x720" is fixed; "Fit to terminal" or anything else fits the tab.
pub fn fixed_resolution(s: &str) -> Option<(u16, u16)> {
    let (w, h) = s.trim().split_once('x')?;
    let (w, h) = (w.trim().parse::<u16>().ok()?, h.trim().parse::<u16>().ok()?);
    (w >= 200 && h >= 200).then_some((w, h))
}

/// The size to ask the server for when the picture fits the tab: whole pixels, an even width,
/// both within 200..=8192 (what the display control channel accepts).
pub fn fit_size(px: egui::Vec2) -> (u16, u16) {
    let w = (px.x.max(0.0).floor() as u32).clamp(200, 8192) & !1;
    let h = (px.y.max(0.0).floor() as u32).clamp(200, 8192);
    (w as u16, h as u16)
}

/// Where the server's picture goes in `area`: in fit mode at the top left in its own size (it is the
/// tab's size); a fixed resolution is scaled down to fit (never up), aspect kept, centered.
pub fn picture_rect(area: egui::Rect, server: (u16, u16), scale_to_fit: bool) -> egui::Rect {
    let size = egui::vec2(server.0 as f32, server.1 as f32);
    if !scale_to_fit {
        return egui::Rect::from_min_size(area.min, size);
    }
    let k = (area.width() / size.x).min(area.height() / size.y).min(1.0);
    egui::Rect::from_center_size(area.center(), size * k)
}

/// A pointer position in the tab as a server pixel; None outside the picture.
pub fn to_server(pos: egui::Pos2, picture: egui::Rect, server: (u16, u16)) -> Option<(u16, u16)> {
    if !picture.contains(pos) || picture.width() <= 0.0 || picture.height() <= 0.0 || server.0 == 0 || server.1 == 0 {
        return None;
    }
    let x = ((pos.x - picture.left()) / picture.width() * server.0 as f32) as i64;
    let y = ((pos.y - picture.top()) / picture.height() * server.1 as f32) as i64;
    Some((x.clamp(0, server.0 as i64 - 1) as u16, y.clamp(0, server.1 as i64 - 1) as u16))
}

/// Where an accepted certificate is kept in the trust store.
pub fn trust_key(host: &str, port: u16) -> String {
    format!("rdp:{}:{port}", host.trim())
}

/// What the person is told when the connection fails or ends (never contains credentials).
pub fn error_text(e: &crate::rdp::driver::RdpError) -> String {
    use crate::i18n::{t, tf};
    use crate::rdp::driver::RdpError as E;
    match e {
        E::Unreachable(d) => tf("rdp.err.unreachable", &[("detail", d)]),
        E::WrongLogin => t("rdp.err.login").to_string(),
        E::NlaRefused => t("rdp.err.nla").to_string(),
        E::CertRefused(_) => t("rdp.err.cert_changed").to_string(),
        E::Closed(d) => tf("rdp.err.closed", &[("detail", d)]),
        E::Other(d) => tf("rdp.err.other", &[("detail", d)]),
    }
}

/// Waits until the tab's size has stayed the same for `delay` before a resize goes to the server.
pub struct Debounce {
    delay: std::time::Duration,
    pending: Option<((u16, u16), std::time::Instant)>,
    sent: Option<(u16, u16)>,
}

impl Debounce {
    pub fn new(delay: std::time::Duration) -> Self {
        Self { delay, pending: None, sent: None }
    }
    /// The size now; a change starts the wait again.
    pub fn feed(&mut self, size: (u16, u16), now: std::time::Instant) {
        if self.sent == Some(size) {
            // the size the server already has: nothing to wait for
            self.pending = None;
            return;
        }
        match self.pending {
            Some((s, _)) if s == size => {}
            _ => self.pending = Some((size, now)),
        }
    }
    /// A changed size waits to settle: only then is there a reason to look again soon.
    pub fn waiting(&self) -> bool {
        self.pending.is_some()
    }
    /// The size to send, once it settled and when it differs from the last one sent.
    pub fn due(&mut self, now: std::time::Instant) -> Option<(u16, u16)> {
        let (size, since) = self.pending?;
        if now.duration_since(since) < self.delay {
            return None;
        }
        self.pending = None;
        if self.sent == Some(size) {
            return None;
        }
        self.sent = Some(size);
        Some(size)
    }
    /// The size the server has now (the first picture), so it is not asked for again.
    pub fn set_sent(&mut self, size: (u16, u16)) {
        self.sent = Some(size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rdp::driver::RdpError;
    use egui::{pos2, vec2, Rect};
    use std::time::{Duration, Instant};

    #[test]
    fn a_user_with_a_domain_is_split() {
        assert_eq!(split_user(r"DOM\anna"), ("anna".into(), Some("DOM".into())));
        assert_eq!(split_user("anna@dom.local"), ("anna@dom.local".into(), None));
        assert_eq!(split_user("anna"), ("anna".into(), None));
    }

    #[test]
    fn a_fixed_resolution_is_read() {
        assert_eq!(fixed_resolution("1280x720"), Some((1280, 720)));
        assert_eq!(fixed_resolution("Fit to terminal"), None);
        assert_eq!(fixed_resolution(""), None);
        assert_eq!(fixed_resolution("abc"), None);
    }

    #[test]
    fn the_fit_size_is_even_and_in_range() {
        assert_eq!(fit_size(vec2(1001.7, 50.0)), (1000, 200));
        assert_eq!(fit_size(vec2(9000.0, 9000.0)), (8192, 8192));
    }

    #[test]
    fn a_fixed_picture_is_scaled_down_and_centered() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let r = picture_rect(area, (1600, 900), true);
        assert_eq!((r.width(), r.height(), r.top()), (800.0, 450.0, 75.0));
        // never scaled up
        let r = picture_rect(area, (400, 300), true);
        assert_eq!((r.width(), r.height()), (400.0, 300.0));
        assert_eq!(r.center(), area.center());
    }

    #[test]
    fn points_outside_the_picture_send_nothing() {
        let pic = Rect::from_min_size(pos2(0.0, 75.0), vec2(800.0, 450.0));
        assert_eq!(to_server(pos2(10.0, 10.0), pic, (1600, 900)), None);
        assert_eq!(to_server(pos2(10.0, 600.0), pic, (1600, 900)), None);
    }

    #[test]
    fn points_map_to_server_pixels() {
        let pic = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 450.0));
        assert_eq!(to_server(pos2(400.0, 225.0), pic, (1600, 900)), Some((800, 450)));
        assert_eq!(to_server(pos2(800.0, 450.0), pic, (1600, 900)), Some((1599, 899)));
        assert_eq!(to_server(pos2(0.0, 0.0), pic, (1600, 900)), Some((0, 0)));
    }

    #[test]
    fn a_changed_certificate_is_refused() {
        assert_eq!(cert_verdict(Some("AA"), "BB"), HostKeyVerdict::Refuse);
        assert_eq!(cert_verdict(None, "BB"), HostKeyVerdict::Ask);
        assert_eq!(cert_verdict(Some("BB"), "BB"), HostKeyVerdict::Accept);
        assert_eq!(trust_key("srv", 3389), "rdp:srv:3389");
    }

    #[test]
    fn a_resize_waits_until_the_size_settles() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut d = Debounce::new(Duration::from_millis(300));
        d.feed((800, 600), t0);
        d.feed((1000, 700), ms(100));
        assert_eq!(d.due(ms(300)), None);
        assert_eq!(d.due(ms(400)), Some((1000, 700)));
        assert_eq!(d.due(ms(900)), None);
        // the same size again is no new request
        d.feed((1000, 700), ms(1000));
        assert_eq!(d.due(ms(2000)), None);
    }

    #[test]
    fn a_size_that_stays_the_same_wakes_nothing() {
        // an idle tab feeds its unchanged size every frame: nothing may wait for that, or the
        // whole window is drawn ten times a second for as long as the tab is open
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut d = Debounce::new(Duration::from_millis(300));
        d.set_sent((1000, 700));
        d.feed((1000, 700), t0);
        assert!(!d.waiting());
        d.feed((1200, 700), ms(10));
        assert!(d.waiting());
        assert_eq!(d.due(ms(400)), Some((1200, 700)));
        d.feed((1200, 700), ms(500));
        assert!(!d.waiting());
        // dragged away and back before it was sent: nothing left to send either
        d.feed((1300, 700), ms(600));
        d.feed((1200, 700), ms(650));
        assert!(!d.waiting());
        assert_eq!(d.due(ms(2000)), None);
    }

    #[test]
    fn error_texts_are_filled_in() {
        let _g = crate::i18n::TEST_LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for l in crate::i18n::Lang::ALL {
            crate::i18n::set_lang(l);
            for e in [RdpError::Unreachable("x".into()), RdpError::WrongLogin, RdpError::NlaRefused, RdpError::CertRefused("x".into()), RdpError::Closed("x".into()), RdpError::Other("x".into())] {
                let s = error_text(&e);
                assert!(!s.is_empty() && !s.contains('{') && !s.starts_with("rdp."), "{l:?} {e:?}: {s}");
            }
        }
        crate::i18n::set_lang(crate::i18n::Lang::En);
    }
}
