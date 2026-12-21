//! The update banner at the top of the window and its flow: the daily check in the background,
//! "Update now" (download, verify, swap the program file), then "Restart". macOS only gets the
//! release page. The logic lives in `crate::update`.

use crate::app::App;
use crate::i18n::{t, tf};
use crate::theme;
use crate::update::{self, Release, apply};
use eframe::egui::{self, RichText};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

/// What a check found.
pub enum Found {
    /// A newer version.
    Newer(Release),
    /// GitHub answered; this is the newest version.
    Latest,
    /// No answer (no network, rate limit, no release yet).
    Failed,
}

#[derive(Default)]
pub struct Updater {
    /// A check running in the background, and whether the person asked for it (then it reports back).
    check_rx: Option<(Receiver<Found>, bool)>,
    pub found: Option<Release>,
    pub hidden: bool,
    /// A running download and swap; Ok = the new program file to start.
    apply_rx: Option<Receiver<Result<PathBuf, String>>>,
    /// The new version is in place: the program file to start.
    pub ready: Option<PathBuf>,
    /// Start this program file when the window closes ("Restart").
    restart_with: Option<PathBuf>,
    /// Can this copy replace itself (checked once).
    self_ok: Option<bool>,
}

impl Updater {
    /// Download and swap are running: the window must not close now (a half-done swap would
    /// leave no program file).
    pub fn applying(&self) -> bool {
        self.apply_rx.is_some()
    }
}

/// Time for the daily check (never in a screenshot run).
pub fn check_due(s: &crate::store::Settings, now: i64, screenshot: bool) -> bool {
    !screenshot && update::due(s.update_check, s.last_update_check, now)
}

/// A system with a release file for it, a real key in the program, and a program folder we may write to.
fn can_self_update() -> bool {
    update::own_asset().is_some()
        && update::sign::signing_ready()
        && std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_path_buf())).is_some_and(|d| {
            let probe = d.join(".osulzer-connect-write-test");
            let ok = std::fs::write(&probe, b"").is_ok();
            let _ = std::fs::remove_file(&probe);
            ok
        })
}

impl App {
    /// At start: remove what the last update left, and check once a day.
    pub fn update_start(&mut self, ctx: &egui::Context) {
        if self.screenshot.is_none() {
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent() {
                    let names = apply::targets(&exe);
                    apply::cleanup_old(dir, &names.iter().map(String::as_str).collect::<Vec<_>>());
                }
            }
        }
        let now = chrono::Utc::now().timestamp();
        if check_due(&self.store.settings, now, self.screenshot.is_some()) {
            self.store.settings.last_update_check = now;
            self.dirty = true;
            self.update_check(ctx, false);
        }
    }

    /// Asks GitHub for the latest release in the background; `asked` = from the menu (reports "newest").
    pub fn update_check(&mut self, ctx: &egui::Context, asked: bool) {
        if self.update.check_rx.is_some() {
            return;
        }
        if asked {
            self.update.hidden = false;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let found = match update::fetch_latest() {
                Some(r) if update::newer(&r) => Found::Newer(r),
                Some(_) => Found::Latest,
                None => Found::Failed,
            };
            let _ = tx.send(found);
            ctx.request_repaint();
        });
        self.update.check_rx = Some((rx, asked));
    }

    /// Demo state for `--show update` / `--show update-ready` (screenshots): a made-up next version.
    pub fn update_demo(&mut self, ready: bool) {
        let (a, b, _) = update::current();
        self.update.found = Some(Release { version: (a, b + 1, 0), page: update::RELEASES_PAGE.into(), notes: String::new(), assets: vec![] });
        if ready {
            self.update.ready = std::env::current_exe().ok();
        }
    }

    /// Every frame: results of the check and of the download.
    pub fn update_poll(&mut self) {
        if let Some((rx, asked)) = &self.update.check_rx {
            if let Ok(found) = rx.try_recv() {
                let asked = *asked;
                self.update.check_rx = None;
                match found {
                    Found::Newer(r) => {
                        self.update.found = Some(r);
                        self.update.hidden = false;
                    }
                    Found::Latest if asked => self.win.error = Some(tf("update.latest", &[("version", &update::version_text(update::current()))])),
                    Found::Failed if asked => self.win.error = Some(t("update.check_failed").into()),
                    _ => {}
                }
            }
        }
        if let Some(rx) = &self.update.apply_rx {
            if let Ok(res) = rx.try_recv() {
                self.update.apply_rx = None;
                match res {
                    Ok(path) => self.update.ready = Some(path),
                    Err(e) => self.win.error = Some(tf("update.failed_text", &[("err", &e)])),
                }
            }
        }
    }

    /// Downloads the release file and its signature, checks it, and swaps the program file.
    fn update_apply(&mut self, r: &Release, ctx: &egui::Context) {
        if self.update.apply_rx.is_some() {
            return;
        }
        let Some(asset) = update::own_asset() else { return };
        let Ok(exe) = std::env::current_exe() else { return };
        let Some(dir) = exe.parent().map(|d| d.to_path_buf()) else { return };
        let r = r.clone();
        let ctx = ctx.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            // the release name is fixed; on disk the running program keeps its own name
            let res = (|| {
                let name = apply::targets(&exe).remove(0);
                let data = apply::download_verified(&r, asset)?;
                apply::swap(&dir, &[(name.as_str(), data)])?;
                Ok(dir.join(name))
            })();
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        self.update.apply_rx = Some(rx);
    }

    /// "Restart": close this window the normal way; the new program starts once everything is saved.
    fn update_restart(&mut self, ctx: &egui::Context) {
        self.update.restart_with = self.update.ready.clone();
        self.exit_reopen = Some(crate::app::update_restart_reopens(&self.store.settings.reopen_sessions));
        self.exit_ok = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Called when the program exits after saving: starts the new version with the same arguments.
    pub fn update_spawn_restart(&mut self) {
        if let Some(p) = self.update.restart_with.take() {
            let _ = std::process::Command::new(p).args(std::env::args().skip(1)).spawn();
        }
    }

    /// The banner below the toolbar while a check runs from the menu or a new version is there.
    pub fn update_banner(&mut self, ui: &mut egui::Ui) {
        let checking = self.update.check_rx.as_ref().is_some_and(|(_, asked)| *asked);
        if !checking && (self.update.found.is_none() || self.update.hidden) {
            return;
        }
        let ctx = ui.ctx().clone();
        let p = theme::pal();
        let c = p.accent;
        egui::Panel::top("update_banner")
            .frame(egui::Frame::new().fill(theme::tint(ui.visuals().panel_fill, c, if theme::is_dark() { 0.25 } else { 0.12 })).inner_margin(egui::Margin::symmetric(12, 6)).stroke(egui::Stroke::new(1.0, c.gamma_multiply(0.5))))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let Some(r) = self.update.found.clone() else {
                        ui.spinner();
                        ui.label(RichText::new(t("update.checking")).color(p.text));
                        return;
                    };
                    ui.label(RichText::new(format!("⬆ {}", tf("update.available", &[("version", &update::version_text(r.version))]))).strong().color(p.text));
                    let changes = ui.button(t("update.changes"));
                    let changes = if r.notes.trim().is_empty() { changes } else { changes.on_hover_text(r.notes.clone()) };
                    if changes.clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab(r.page.clone()));
                    }
                    if self.update.ready.is_some() {
                        ui.label(RichText::new(t("update.ready")).color(p.text));
                        let busy = self.files_busy() > 0;
                        let restart = ui.add_enabled(!busy, egui::Button::new(RichText::new(t("update.restart")).color(egui::Color32::WHITE).strong()).fill(p.primary));
                        let restart = if busy { restart.on_disabled_hover_text(t("update.busy_text")) } else { restart };
                        if restart.clicked() {
                            self.update_restart(&ctx);
                        }
                    } else if self.update.apply_rx.is_some() {
                        ui.spinner();
                        ui.label(RichText::new(t("update.loading")).color(p.weak));
                    } else if *self.update.self_ok.get_or_insert_with(can_self_update) {
                        if theme::primary(ui, t("update.now")).clicked() {
                            self.update_apply(&r, &ctx);
                        }
                    } else if theme::primary(ui, t("update.download")).clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab(r.page.clone()));
                    }
                    if ui.button(t("update.later")).clicked() {
                        self.update.hidden = true;
                    }
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_check_is_due_from_settings() {
        let day = 24 * 3600;
        let mut s = crate::store::Settings::default();
        assert!(s.update_check, "on by default");
        assert_eq!(s.last_update_check, 0);
        assert!(check_due(&s, 10 * day, false), "never checked");
        assert!(!check_due(&s, 10 * day, true), "never in a screenshot run");
        s.last_update_check = 10 * day;
        assert!(!check_due(&s, 10 * day + 3600, false), "checked an hour ago");
        assert!(check_due(&s, 11 * day, false), "a day later");
        s.update_check = false;
        assert!(!check_due(&s, 20 * day, false), "switched off");
        let old: crate::store::Settings = serde_json::from_str(r#"{"dark":true}"#).unwrap();
        assert!(old.update_check && old.last_update_check == 0, "older settings get the defaults");
    }
}
