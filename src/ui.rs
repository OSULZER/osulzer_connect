//! The visible parts of the main window: bars, sidebar, tabs, home page, dialogs.

use egui::{Color32, RichText, Vec2};

use crate::app::{Action, App, Side, Split, TabKind, TabView, big_button};
use crate::i18n::{t, tf};
use crate::session::{Chip, Kind, ListFilter, Session};
use crate::store::{Tunnel, TunnelKind};
use crate::theme;

/// The lines under the name on the start page.
const HOME_QUIPS: [&str; 13] = ["ui.home.quip.01", "ui.home.quip.02", "ui.home.quip.03", "ui.home.quip.04", "ui.home.quip.05", "ui.home.quip.06", "ui.home.quip.07", "ui.home.quip.08", "ui.home.quip.09", "ui.home.quip.10", "ui.home.quip.11", "ui.home.quip.12", "ui.home.quip.13"];

/// Another line than the one showing: `chance` picks among the others.
fn next_quip(current: usize, chance: usize, len: usize) -> usize {
    if len < 2 {
        return 0;
    }
    (current + 1 + chance % (len - 1)) % len
}

impl App {
    pub fn top_bars(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let p = theme::pal();
        if self.store.settings.show_menu {
            egui::Panel::top("menubar")
                .frame(egui::Frame::new().fill(p.toolbar).inner_margin(egui::Margin::symmetric(10, 5)))
                .show_separator_line(false)
                .show(ui, |ui| {
                    egui::MenuBar::new().ui(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        self.menu_bar(ui, &ctx)
                    });
                });
        }
        if self.store.settings.show_buttons && !self.compact {
            let captions = self.store.settings.button_captions;
            egui::Panel::top("toolbar")
                .exact_size(if captions { 60.0 } else { 40.0 })
                .frame(egui::Frame::new().fill(p.toolbar).inner_margin(egui::Margin::symmetric(8, 4)))
                .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let group = |ui: &mut egui::Ui| {
                        ui.add_space(4.0);
                        let (r, _) = ui.allocate_exact_size(Vec2::new(1.0, if captions { 36.0 } else { 24.0 }), egui::Sense::hover());
                        ui.painter().rect_filled(r, 0.0, theme::pal().border);
                        ui.add_space(4.0);
                    };
                    // the widest button, where most of the time is spent: its caption starts under the
                    // first word of the menu bar (10 margin + 12 in the menu, 8 margin here)
                    if crate::app::big_button_wide(ui, "⭐", t("ui.sessions"), captions, self.side == Side::Sessions, 14.0).clicked() {
                        self.side = Side::Sessions;
                        self.store.settings.show_sidebar = true;
                    }
                    group(ui);
                    let r = big_button(ui, "👁", t("ui.view"), captions, false);
                    egui::Popup::menu(&r).gap(6.0).frame(theme::menu_frame()).show(|ui| {
                        theme::menu_items(ui);
                        self.view_menu(ui, &ctx)
                    });
                    let r = big_button(ui, "⊞", "Split", captions, self.split != Split::Single);
                    egui::Popup::menu(&r).gap(6.0).frame(theme::menu_frame()).show(|ui| {
                        theme::menu_items(ui);
                        self.split_menu(ui)
                    });
                    if crate::app::MULTIEXEC && big_button(ui, "⚡", "MultiExec", captions, self.multiexec).clicked() {
                        self.multiexec = !self.multiexec;
                    }
                    if crate::app::TUNNELS && big_button(ui, "🔀", t("ui.toolbar.tunneling"), captions, self.win.tunnels).clicked() {
                        self.win.tunnels = !self.win.tunnels;
                    }
                    group(ui);
                    if big_button(ui, "💬", t("ui.ai"), captions, self.ai_open).on_hover_text(t("ui.toolbar.ai_tip")).clicked() {
                        self.ai_open = !self.ai_open;
                    }
                    if big_button(ui, "🔑", t("ui.passwords"), captions, self.win.passwords).on_hover_text(t("ui.toolbar.passwords_tip")).clicked() {
                        self.win.passwords = !self.win.passwords;
                        if self.win.passwords && self.vault.is_none() && crate::vault::exists() && self.vault_dialog.is_none() {
                            self.vault_dialog = Some(crate::app::VaultDialog::unlock(None));
                        }
                    }
                    if big_button(ui, "⚙", t("ui.toolbar.settings"), captions, self.win.settings).clicked() {
                        self.win.settings = !self.win.settings;
                    }
                    let dark = self.store.settings.dark;
                    if big_button(ui, if dark { "☀" } else { "🌙" }, if dark { t("ui.toolbar.light") } else { t("ui.toolbar.dark") }, captions, false).on_hover_text(t("ui.view.toggle_theme")).clicked() {
                        self.store.settings.dark = !dark;
                        self.dirty = true;
                    }
                    let r = big_button(ui, "❓", t("ui.help"), captions, false);
                    egui::Popup::menu(&r).gap(6.0).frame(theme::menu_frame()).show(|ui| {
                        theme::menu_items(ui);
                        self.help_menu(ui)
                    });
                });
            });
        }
        let banner = |c: Color32| egui::Frame::new().fill(c.gamma_multiply(if theme::is_dark() { 0.25 } else { 0.12 })).inner_margin(egui::Margin::symmetric(12, 6)).stroke(egui::Stroke::new(1.0, c.gamma_multiply(0.5)));
        // MultiExec is shown in the status bar, not in a banner of its own: a banner changes the
        // height of every terminal, and a shell redraws its prompt on that and leaves copies behind.
        if self.recording.is_some() {
            egui::Panel::top("recording").frame(banner(p.danger)).show_separator_line(false).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t("ui.banner.recording")).strong().color(p.danger));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(t("ui.stop")).clicked() {
                            self.actions.push(Action::ToggleRecord);
                        }
                    });
                });
            });
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        bar_menu(ui, t("ui.terminal"), |ui| {
            if ui.button(t("ui.menu.open_tab")).clicked() {
                self.actions.push(Action::NewLocal);
                ui.close();
            }
            if ui.button(t("ui.tools.builtin_editor")).on_hover_text(t("ui.tools.builtin_editor_tip")).clicked() {
                self.actions.push(Action::OpenLocalEditor);
                ui.close();
            }
            let id = self.tabs[self.active].id;
            if ui.add_enabled(self.active > 0, egui::Button::new(t("ui.menu.close_tab"))).clicked() {
                self.actions.push(Action::Close(id));
                ui.close();
            }
            ui.separator();
            if ui.button(t("ui.menu.prev_tab")).clicked() {
                self.cycle_tab(false);
            }
            if ui.button(t("ui.menu.next_tab")).clicked() {
                self.cycle_tab(true);
            }
            ui.separator();
            if ui.add_enabled(self.active > 0, egui::Button::new(t("ui.menu.set_tab_title"))).clicked() {
                self.win.rename_tab = Some((id, self.tabs[self.active].label()));
                ui.close();
            }
            if ui.add_enabled(self.active > 0, egui::Button::new(t("ui.tab.detach"))).clicked() {
                self.actions.push(Action::Detach(id, true));
                ui.close();
            }
            if ui.add_enabled(self.active > 0, egui::Button::new(t("ui.menu.save_text"))).clicked() {
                self.actions.push(Action::SaveOutput(id));
                ui.close();
            }
            if ui.button(t("ui.find")).clicked() {
                self.win.find = true;
                ui.close();
            }
            ui.separator();
            if ui.add_enabled(self.active > 0, egui::Button::new(t("ui.menu.duplicate_tab"))).clicked() {
                self.actions.push(Action::Duplicate(id));
                ui.close();
            }
            if crate::app::MULTIEXEC && ui.checkbox(&mut self.multiexec, t("ui.menu.multiexec")).clicked() {
                ui.close();
            }
            ui.separator();
            if ui.button(t("ui.quit")).clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
        bar_menu(ui, t("ui.sessions"), |ui| {
            if ui.button(t("ui.new_session")).clicked() {
                self.actions.push(Action::EditSession(None, None));
                ui.close();
            }
            if ui.button(t("ui.menu.manage_sessions")).clicked() {
                self.side = Side::Sessions;
                self.store.settings.show_sidebar = true;
                ui.close();
            }
            ui.separator();
            if ui.button(t("ui.import_ssh_config")).clicked() {
                self.actions.push(Action::ImportSshConfig);
                ui.close();
            }
            if ui.button(t("import.menu.filezilla")).clicked() {
                self.actions.push(Action::ImportFileZilla);
                ui.close();
            }
            if !self.store.recent.is_empty() {
                ui.separator();
                for s in self.store.recent.clone().into_iter().take(8) {
                    if ui.button(format!("{} {}", s.kind.icon(), s.display_name())).clicked() {
                        self.actions.push(Action::Open(s));
                        ui.close();
                    }
                }
            }
        });
        bar_menu(ui, t("ui.view"), |ui| self.view_menu(ui, ctx));
        bar_menu(ui, t("ui.menu.settings"), |ui| {
            if ui.button(t("ui.settings.title")).clicked() {
                self.win.settings = true;
                ui.close();
            }
            if ui.button(t("ui.shortcuts")).clicked() {
                self.win.shortcuts = true;
                ui.close();
            }
            if ui.button(t("ui.menu.password_manager")).clicked() {
                self.win.passwords = true;
                ui.close();
            }
            if let Some(v) = &self.vault {
                // without a master password there is nothing to lock
                if !v.without_master() && ui.button(t("ui.menu.lock_vault")).clicked() {
                    self.vault = None;
                    self.passwords.clear();
                    ui.close();
                }
            } else if crate::vault::exists() && ui.button(t("ui.menu.unlock_vault")).clicked() {
                self.vault_dialog = Some(crate::app::VaultDialog::unlock(None));
                ui.close();
            }
        });
        if crate::app::MACROS {
        bar_menu(ui, t("ui.macros"), |ui| {
            let label = if self.recording.is_some() { t("ui.menu.stop_recording") } else { t("ui.menu.record_macro") };
            if ui.button(label).clicked() {
                self.actions.push(Action::ToggleRecord);
                ui.close();
            }
            if ui.button(t("ui.menu.manage_macros")).clicked() {
                self.side = Side::Macros;
                self.store.settings.show_sidebar = true;
                ui.close();
            }
            if !self.store.macros.is_empty() {
                ui.separator();
                for (i, m) in self.store.macros.iter().enumerate() {
                    if ui.button(&m.name).clicked() {
                        self.actions.push(Action::PlayMacro(i));
                        ui.close();
                    }
                }
            }
        });
        }
        bar_menu(ui, t("ui.help"), |ui| self.help_menu(ui));
    }

    fn help_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button(t("ui.shortcuts")).clicked() {
            self.win.shortcuts = true;
            ui.close();
        }
        if ui.button(t("ui.menu.view_log")).clicked() {
            self.side = Side::Log;
            self.store.settings.show_sidebar = true;
            ui.close();
        }
        if ui.button(t("ui.menu.settings_folder")).clicked() {
            let _ = crate::session::open_with_desktop(&crate::store::config_dir().display().to_string());
            ui.close();
        }
        if ui.button(t("update.menu_check")).clicked() {
            if let Some(ctx) = self.ctx.clone() {
                self.update_check(&ctx, true);
            }
            ui.close();
        }
        ui.separator();
        if ui.button(t("ui.about")).clicked() {
            self.win.about = true;
            ui.close();
        }
    }

    fn split_menu(&mut self, ui: &mut egui::Ui) {
        for (s, label) in [(Split::Single, t("ui.split.single")), (Split::Vertical, t("ui.split.vertical")), (Split::Horizontal, t("ui.split.horizontal")), (Split::Four, t("ui.split.four"))] {
            if ui.radio(self.split == s, label).clicked() {
                self.split = s;
                ui.close();
            }
        }
    }

    fn view_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.split_menu(ui);
        ui.separator();
        if ui.checkbox(&mut self.compact, t("ui.view.compact")).changed() {
            ui.close();
        }
        if ui.checkbox(&mut self.fullscreen, t("ui.view.fullscreen")).changed() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
            ui.close();
        }
        ui.separator();
        let st = &mut self.store.settings;
        let mut changed = false;
        changed |= ui.checkbox(&mut st.show_menu, t("ui.view.show_menu")).changed();
        changed |= ui.checkbox(&mut st.show_buttons, t("ui.view.show_buttons")).changed();
        changed |= ui.checkbox(&mut st.button_captions, t("ui.view.captions")).changed();
        ui.separator();
        changed |= ui.checkbox(&mut st.show_sidebar, t("ui.view.show_sidebar")).changed();
        changed |= ui.checkbox(&mut st.sidebar_right, t("ui.view.sidebar_right")).changed();
        ui.separator();
        changed |= ui.checkbox(&mut st.show_tab_numbers, t("ui.view.tab_numbers")).changed();
        changed |= ui.checkbox(&mut st.show_close_button, t("ui.view.close_button")).changed();
        changed |= ui.checkbox(&mut st.remote_monitoring, t("ui.view.monitoring")).changed();
        changed |= ui.checkbox(&mut st.dark, t("ui.view.dark_mode")).changed();
        ui.separator();
        if ui.button(t("ui.view.toggle_theme")).clicked() {
            st.dark = !st.dark;
            changed = true;
        }
        if ui.button(t("ui.view.zoom_in")).clicked() {
            self.zoom(1.0);
        }
        if ui.button(t("ui.view.zoom_out")).clicked() {
            self.zoom(-1.0);
        }
        if changed {
            self.dirty = true;
        }
    }

    pub fn status_bar(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal();
        egui::Panel::bottom("status")
            .exact_size(24.0)
            .frame(egui::Frame::new().fill(if self.multiexec { theme::tint(p.toolbar, p.warn, if theme::is_dark() { 0.25 } else { 0.18 }) } else { p.toolbar }).inner_margin(egui::Margin::symmetric(10, 0)))
            .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                if self.multiexec {
                    ui.label(RichText::new(t("ui.banner.multiexec")).small().strong().color(p.warn));
                    if ui.add(egui::Label::new(RichText::new(t("ui.banner.multiexec_exit")).small().underline().color(p.text)).sense(egui::Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.multiexec = false;
                    }
                    ui.separator();
                }
                ui.visuals_mut().override_text_color = Some(p.weak);
                let tab = &self.tabs[self.active];
                let info = match (&tab.kind, &tab.session) {
                    (TabKind::Home, _) => t("ui.status.home").to_string(),
                    (TabKind::Rdp(r), _) => r.status(),
                    (TabKind::Term(term), Some(s)) if s.kind.needs_host() && term.remote_dir.is_some() => {
                        // the folder the shell is in, left of who is logged in where
                        format!("{} {}  •  📁 {}  •  {}:{}", s.kind.icon(), s.kind.label(), term.remote_dir.as_deref().unwrap_or_default(), s.target(), s.port)
                    }
                    (_, Some(s)) if s.kind.needs_host() => format!("{} {}  •  {}:{}", s.kind.icon(), s.kind.label(), s.target(), s.port),
                    _ => tab.label(),
                };
                ui.small(info);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let running = self.tunnel_procs.len();
                    if running > 0 {
                        ui.small(tf("ui.status.tunnels", &[("n", &running)]));
                    }
                    let n = self.tabs.len() - 1;
                    ui.small(tf("common.tabs_count", &[("n", &n)]));
                });
            });
        });
    }

    pub fn sidebar(&mut self, ui: &mut egui::Ui) {
        let right = self.store.settings.sidebar_right;
        let p = theme::pal();
        let strip = if right { egui::Panel::right("sidestrip") } else { egui::Panel::left("sidestrip") };
        strip.exact_size(40.0).frame(egui::Frame::new().fill(p.strip).inner_margin(egui::Margin::symmetric(4, 8))).show_separator_line(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for (s, icon, tip) in [(Side::Sessions, "⭐", t("ui.sessions")), (Side::Macros, "▶", t("ui.macros")), (Side::Tabs, "☰", t("ui.side.tabs")), (Side::Log, "📜", t("ui.side.log")), (Side::Sftp, "📂", t("ui.side.sftp_tip"))].into_iter().filter(|(s, ..)| crate::app::MACROS || *s != Side::Macros) {
                let sel = self.side == s;
                let (rect, r) = ui.allocate_exact_size(Vec2::new(32.0, 32.0), egui::Sense::click());
                // Same look as the toolbar: neutral icons, blue fill on hover, blue bar at the selected one.
                let hovered = r.hovered();
                if hovered {
                    let fill = if r.is_pointer_button_down_on() { theme::tint(p.accent, Color32::BLACK, 0.15) } else { p.accent };
                    ui.painter().rect_filled(rect, 7.0, fill);
                } else if sel {
                    ui.painter().rect_filled(rect, 7.0, theme::tint(p.strip, p.text, 0.08));
                }
                if sel {
                    let bar = egui::Rect::from_min_size(egui::pos2(if right { rect.right() + 1.0 } else { rect.left() - 4.0 }, rect.top() + 7.0), Vec2::new(3.0, 18.0));
                    ui.painter().rect_filled(bar, 2.0, p.accent);
                }
                let fg = if hovered { Color32::WHITE } else if sel { p.text } else { theme::icon_rest() };
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(16.0), fg);
                if r.on_hover_text(tip).clicked() {
                    self.side = s;
                }
            }
        });
        let panel = if right { egui::Panel::right("sidebar") } else { egui::Panel::left("sidebar") };
        panel
            .default_size(self.store.settings.sidebar_width)
            .size_range(160.0..=600.0)
            .resizable(true)
            .frame(egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(12, 10)))
            .show(ui, |ui| {
            let title = match self.side {
                Side::Sessions => t("ui.sessions"),
                Side::Macros => t("ui.macros"),
                Side::Tabs => t("ui.side.open_tabs"),
                Side::Log => t("ui.side.log"),
                Side::Sftp => t("ui.side.sftp"),
            };
            ui.label(RichText::new(title).size(16.0).strong().color(p.text));
            ui.add_space(6.0);
            match self.side {
                Side::Sessions => self.sessions_panel(ui),
                Side::Macros => self.macros_panel(ui),
                Side::Tabs => {
                    if ui.button(t("ui.side.new_terminal")).clicked() {
                        self.actions.push(Action::NewLocal);
                    }
                    ui.add_space(6.0);
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for i in 0..self.tabs.len() {
                        let label = format!("{}  {}", if i == 0 { "🏠" } else { "▸" }, self.tabs[i].label());
                        if list_item(ui, &label, i == self.active).clicked() {
                            self.active = i;
                        }
                    }
                }
                Side::Log => self.log_panel(ui),
                Side::Sftp => self.sftp_panel(ui),
            }
        });
    }

    /// The SFTP sidebar tab: the server files of the active tab's file view.
    fn sftp_panel(&mut self, ui: &mut egui::Ui) {
        let i = self.active;
        let Some(tab) = self.tabs.get_mut(i) else { return };
        let id = tab.id;
        // the tab's own file view on screen: its menus and questions show there
        let alone = !matches!(tab.kind, TabKind::Files(_)) && tab.view == TabView::Terminal;
        let Some(f) = tab.file_tab_mut() else {
            ui.label(RichText::new(t("ui.side.sftp_none")).weak());
            return;
        };
        ui.label(RichText::new(f.site.display()).small().weak());
        ui.add_space(2.0);
        // a press in this section gives it the keyboard, a press anywhere else gives it back
        let area = ui.max_rect();
        if let Some(p) = ui.input(|i| if i.pointer.any_pressed() { i.pointer.interact_pos() } else { None }) {
            self.sftp_side_active = area.contains(p);
        }
        let events = f.side_ui(ui, alone, self.sftp_side_active);
        self.file_events(id, events);
    }

    /// The Log sidebar tab: the debug log live (when on), else the app's own short log.
    fn log_panel(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal();
        let mut on = crate::debuglog::enabled();
        if ui.checkbox(&mut on, t("ui.log.debug")).on_hover_text(t("ui.log.debug_tip")).changed() {
            crate::debuglog::set_enabled(on);
            self.store.settings.debug_log = on;
            self.dirty = true;
        }
        let path = crate::debuglog::path();
        ui.add(egui::Label::new(RichText::new(path.display().to_string()).small().color(p.weak)).wrap());
        ui.horizontal_wrapped(|ui| {
            if ui.small_button(t("ui.log.open_file")).clicked() {
                let _ = crate::session::open_with_desktop(&path.display().to_string());
            }
            if ui.small_button(t("ui.log.copy")).on_hover_text(t("ui.log.copy_tip")).clicked() {
                let text = if on { crate::debuglog::entries().join("\n") } else { self.log.join("\n") };
                ui.ctx().copy_text(text);
            }
            if ui.small_button(t("ui.log.clear")).clicked() {
                crate::debuglog::clear_view();
                self.log.clear();
            }
        });
        let fid = egui::Id::new("log_filter");
        let mut filter: String = ui.ctx().data(|d| d.get_temp(fid)).unwrap_or_default();
        ui.add(egui::TextEdit::singleline(&mut filter).hint_text(t("ui.log.filter")).margin(egui::Margin::symmetric(8, 4)).desired_width(f32::INFINITY));
        ui.ctx().data_mut(|d| d.insert_temp(fid, filter.clone()));
        ui.add_space(4.0);
        // only the lines drawn are copied, not the whole log kept in memory
        let f = filter.to_lowercase();
        let shown: Vec<String> = if on { crate::debuglog::shown(&f, 1500) } else { crate::debuglog::tail_matching(self.log.iter(), &f, 1500) };
        if !on {
            ui.label(RichText::new(t("ui.log.off_hint")).small().color(p.weak));
        }
        egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for l in &shown {
                // English (ssh output, debug lines) and German log texts.
                let col = if ["error", "failed", "refused", "Fehler", "fehlgeschlagen", "abgelehnt", "konnte nicht", "konnten nicht"].iter().any(|w| l.contains(w)) { p.danger } else if l.contains("[auth]") || l.contains("[monitor]") { p.accent } else { ui.visuals().text_color() };
                let mut job = egui::text::LayoutJob::single_section(l.to_string(), egui::TextFormat { font_id: egui::FontId::monospace(11.0), color: col, ..Default::default() });
                job.wrap = egui::text::TextWrapping { max_width: ui.available_width(), break_anywhere: true, ..Default::default() };
                ui.add(egui::Label::new(job).wrap());
            }
        });
        if on {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    fn sessions_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(t("ui.sessions.filter")).margin(egui::Margin::symmetric(8, 5)).desired_width(f32::INFINITY));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !self.filter.trim().is_empty() {
                let f = self.filter.trim().to_string();
                let found = self.store.sessions.iter().filter(|s| s.matches(&f)).cloned().collect::<Vec<_>>();
                if found.len() == 1 {
                    self.actions.push(Action::Open(found[0].clone()));
                } else if found.is_empty() {
                    // "user@host[:port]" starts an SSH session right away.
                    let (user, host, port) = crate::session::quick_target(&f);
                    self.actions.push(Action::Open(Session { host, user, port, ..Default::default() }));
                }
                self.filter.clear();
            }
        });
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let p = theme::pal();
            let new = egui::Button::new(egui::RichText::new(t("ui.sessions.new")).color(Color32::WHITE).strong()).fill(p.primary);
            if ui.add(new).on_hover_text(t("ui.new_session")).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.actions.push(Action::EditSession(None, None));
            }
            if ui.button(t("ui.sessions.folder")).on_hover_text(t("ui.new_folder")).clicked() {
                self.win.new_folder = Some(Default::default());
            }
        });
        ui.add_space(4.0);
        ui.separator();
        self.filter_chips(ui);
        ui.spacing_mut().item_spacing.y = 1.0;
        let all = self.store.folder_tree();
        let filter = ListFilter { text: self.filter.clone(), chip: Chip::from_setting(&self.store.settings.session_filter) };
        self.list_counts = self.store.folder_counts(|s| filter.shows(s));
        self.marks.check_len(self.store.sessions.len());
        self.marks_seen.clear();
        self.drop_folder = None;
        // a press outside the list (terminal, toolbar, filter field): the list lets go of the keyboard
        let press = ui.input(|i| if i.pointer.any_pressed() { i.pointer.interact_pos() } else { None });
        let list = egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let tops: Vec<String> = all.iter().filter(|f| !f.contains('/')).cloned().collect();
            for f in tops {
                // While filtering, folders without a match are hidden instead of shown empty.
                if filter.active() && !self.list_counts.contains_key(&f) {
                    continue;
                }
                self.folder_card(ui, &f, &all, &filter);
            }
            let loose: Vec<usize> = self.store.sessions.iter().enumerate().filter(|(_, s)| s.folder.is_empty() && filter.shows(s)).map(|(i, _)| i).collect();
            if !loose.is_empty() {
                let p = theme::pal();
                let r = ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for i in &loose {
                        let (r, name_x) = session_row(ui, &self.store.sessions[*i], 0, self.marks.is_marked(*i), self.renames(*i));
                        self.session_events(&r, *i);
                        self.rename_field(ui, r.rect, name_x, *i);
                    }
                });
                let path = theme::rounded_path(r.response.rect, 8.0);
                ui.painter().extend(egui::Shape::dashed_line(&path, egui::Stroke::new(1.0, p.border), 4.0, 3.0));
            }
            // Right-click on the free space below the cards.
            let rest = ui.available_rect_before_wrap();
            let rest = ui.allocate_rect(egui::Rect::from_min_size(rest.min, Vec2::new(rest.width(), rest.height().max(40.0))), egui::Sense::click());
            if rest.clicked() {
                self.marks.clear();
            }
            // dropped below the folders: out of every folder
            self.drop_target(ui.ctx(), rest.rect, "");
            rest.context_menu(|ui| {
                if ui.button(t("ui.new_session")).clicked() {
                    self.actions.push(Action::EditSession(None, None));
                    ui.close();
                }
                if ui.button(t("ui.new_folder")).clicked() {
                    self.win.new_folder = Some(Default::default());
                    ui.close();
                }
                if ui.button(t("ui.import_ssh_config")).clicked() {
                    self.actions.push(Action::ImportSshConfig);
                    ui.close();
                }
                if ui.button(t("import.menu.filezilla")).clicked() {
                    self.actions.push(Action::ImportFileZilla);
                    ui.close();
                }
            });
        });
        self.marks_order = std::mem::take(&mut self.marks_seen);
        self.drag_step(ui.ctx(), list.inner_rect);
        if press.is_some_and(|p| !list.inner_rect.contains(p)) {
            self.marks_active = false;
        }
        // Delete while the list was clicked last and no text field has the keyboard: ask, then delete
        if self.marks_active && !self.marks.set.is_empty() && self.win.delete_sessions.is_none() && !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::Delete)) {
            self.win.delete_sessions = Some(self.marks.set.iter().copied().collect());
        }
    }

    /// Alle · SSH · Dateien · FTP/FTPS · nur SFTP, each with its count (search text included).
    fn filter_chips(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal();
        let current = Chip::from_setting(&self.store.settings.session_filter);
        let mut picked = None;
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
            // the search text is matched once per session, not once per chip
            let found: Vec<&Session> = self.store.sessions.iter().filter(|s| s.matches(&self.filter)).collect();
            for chip in Chip::ALL {
                let label = match chip {
                    Chip::All => t("ui.chip.all"),
                    Chip::Ssh => "SSH", // i18n-ok
                    Chip::Files => t("ui.chip.files"),
                    Chip::Ftp => "FTP/FTPS", // i18n-ok
                    Chip::Sftp => t("ui.chip.sftp"),
                };
                let n = found.iter().filter(|s| chip.shows(s)).count();
                let on = chip == current;
                let text = egui::RichText::new(format!("{label}  {n}")).size(11.5).color(if on { Color32::WHITE } else { p.text });
                let b = egui::Button::new(text).corner_radius(egui::CornerRadius::same(10)).min_size(Vec2::new(0.0, 20.0));
                let b = if on { b.fill(crate::theme::pal().accent).stroke(egui::Stroke::new(1.0, crate::theme::pal().accent)) } else { b.fill(Color32::TRANSPARENT).stroke(egui::Stroke::new(1.0, p.border)) };
                if ui.add(b).clicked() {
                    picked = Some(chip);
                }
            }
        });
        ui.add_space(4.0);
        if let Some(c) = picked {
            // a second click on the chosen chip goes back to "all"
            let c = if c == current { Chip::All } else { c };
            self.store.settings.session_filter = c.setting().into();
            self.dirty = true;
        }
    }

    /// While sessions are dragged: `rect` under the pointer makes `folder` the place they drop in.
    fn drop_target(&mut self, ctx: &egui::Context, rect: egui::Rect, folder: &str) -> bool {
        let over = !self.drag_sessions.is_empty() && ctx.pointer_interact_pos().is_some_and(|p| rect.contains(p));
        if over {
            self.drop_folder = Some(folder.to_string());
        }
        over
    }

    /// The dragged sessions follow the pointer as a small label; letting go over a folder of the
    /// list moves them there.
    fn drag_step(&mut self, ctx: &egui::Context, list: egui::Rect) {
        if self.drag_sessions.is_empty() {
            return;
        }
        let pos = ctx.pointer_interact_pos();
        let target = self.drop_folder.take().filter(|_| pos.is_some_and(|p| list.contains(p)));
        if ctx.input(|i| i.pointer.primary_down()) {
            ctx.set_cursor_icon(if target.is_some() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::NoDrop });
            if let Some(pos) = pos {
                let p = theme::pal();
                let text = match self.drag_sessions.as_slice() {
                    [i] => self.store.sessions.get(*i).map(|s| s.display_name()).unwrap_or_default(),
                    many => tf("ui.sessions.drag_n", &[("n", &many.len())]),
                };
                let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("drag_sessions")));
                let g = painter.layout_no_wrap(text, egui::FontId::proportional(13.0), p.text);
                let rect = egui::Rect::from_min_size(pos + Vec2::new(14.0, 10.0), g.size() + Vec2::new(16.0, 8.0));
                painter.rect_filled(rect, 6.0, p.card);
                painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
                painter.galley(rect.min + Vec2::new(8.0, 4.0), g, p.text);
            }
            return;
        }
        let dragged = std::mem::take(&mut self.drag_sessions);
        let Some(folder) = target else { return };
        let before: Vec<Session> = dragged.iter().filter_map(|&i| self.store.sessions.get(i).cloned()).collect();
        let moved = self.store.move_to_folder(&dragged, &folder);
        if moved.is_empty() {
            return;
        }
        self.dirty = true;
        // the access keys of agents name the session as it is stored
        for old in before.iter().filter(|s| s.folder != folder) {
            let new = Session { folder: folder.clone(), ..old.clone() };
            self.agents_follow(old, Some(&new));
        }
    }

    fn folder_rgb(&self, folder: &str) -> Option<Color32> {
        self.store.folder_colors.get(folder).map(|c| Color32::from_rgb(c[0], c[1], c[2]))
    }

    /// A top-level folder drawn as a card: header with count, then its sub-folders and sessions.
    fn folder_card(&mut self, ui: &mut egui::Ui, folder: &str, all: &[String], filter: &ListFilter) {
        let p = theme::pal();
        let color = self.folder_rgb(folder);
        let bg = ui.painter().add(egui::Shape::Noop);
        let fill = ui.painter().add(egui::Shape::Noop);
        let r = ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let left = if color.is_some() { 3.0 } else { 0.0 };
            if self.folder_header(ui, folder, 0, left, filter) {
                self.folder_body(ui, folder, 1, all, filter);
            }
        });
        let rect = r.response.rect;
        let round = egui::CornerRadius::same(8);
        match color {
            Some(c) => {
                // A colored card under a card-colored one moved 3 px right: a left bar that follows the corners.
                ui.painter().set(bg, egui::Shape::rect_filled(rect, round, c));
                let inner = egui::Rect::from_min_max(rect.min + Vec2::new(3.0, 0.0), rect.max);
                ui.painter().set(fill, egui::Shape::rect_filled(inner, egui::CornerRadius { nw: 0, sw: 0, ne: 8, se: 8 }, p.card));
            }
            None => ui.painter().set(fill, egui::Shape::rect_filled(rect, round, p.card)),
        }
        ui.painter().rect_stroke(rect, round, egui::Stroke::new(1.0, p.border.gamma_multiply(0.7)), egui::StrokeKind::Inside);
    }

    /// Sub-folders (as indented headers) and sessions of `folder`.
    fn folder_body(&mut self, ui: &mut egui::Ui, folder: &str, depth: usize, all: &[String], filter: &ListFilter) {
        let subs: Vec<String> = all.iter().filter(|f| f.rsplit_once('/').is_some_and(|(p, _)| p == folder)).cloned().collect();
        for sub in subs {
            if filter.active() && !self.list_counts.contains_key(&sub) {
                continue;
            }
            if self.folder_header(ui, &sub, depth, 0.0, filter) {
                self.folder_body(ui, &sub, depth + 1, all, filter);
            }
        }
        // positions only: a session is copied when something is done with it, not for drawing
        let items: Vec<usize> = self.store.sessions.iter().enumerate().filter(|(_, s)| s.folder == folder && filter.shows(s)).map(|(i, _)| i).collect();
        for i in items {
            let (r, name_x) = session_row(ui, &self.store.sessions[i], depth, self.marks.is_marked(i), self.renames(i));
            self.session_events(&r, i);
            self.rename_field(ui, r.rect, name_x, i);
        }
    }

    /// Draws a folder header row and returns whether the folder is open.
    /// `depth` 0 is the card header; `left` leaves room for the card's color bar.
    fn folder_header(&mut self, ui: &mut egui::Ui, folder: &str, depth: usize, left: f32, filter: &ListFilter) -> bool {
        let p = theme::pal();
        let id = ui.make_persistent_id(("folder", folder));
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
        // A filter opens every folder with a match, without changing what is stored.
        let open = state.is_open() || filter.active();
        let color = self.folder_rgb(folder);
        let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), egui::Sense::click());
        let painter = ui.painter();
        if depth == 0 {
            let head = egui::Rect::from_min_max(rect.min + Vec2::new(left, 0.0), rect.max);
            let base = theme::tint(p.card, p.text, 0.035);
            let fill = color.map_or(base, |c| theme::tint(base, c, 0.20));
            let bar = left > 0.0;
            let cr = egui::CornerRadius { nw: if bar { 0 } else { 8 }, ne: 8, sw: if open || bar { 0 } else { 8 }, se: if open { 0 } else { 8 } };
            painter.rect_filled(head, cr, fill);
        } else {
            painter.hline(rect.x_range().shrink(1.0), rect.top(), egui::Stroke::new(1.0, p.border.gamma_multiply(0.4)));
        }
        if r.hovered() {
            painter.rect_filled(rect.shrink(1.0), 4.0, ui.visuals().widgets.hovered.weak_bg_fill.gamma_multiply(0.6));
        }
        let mut x = rect.left() + left + 10.0 + depth as f32 * 12.0;
        let cy = rect.center().y;
        painter.text(egui::pos2(x + 4.0, cy), egui::Align2::CENTER_CENTER, if open { "⏷" } else { "⏵" }, egui::FontId::proportional(11.0), p.weak);
        x += 16.0;
        let icon = color.unwrap_or(Color32::from_rgb(240, 181, 74));
        let icon = if theme::is_dark() { icon } else { theme::tint(icon, Color32::BLACK, 0.3) };
        painter.text(egui::pos2(x + 7.0, cy), egui::Align2::CENTER_CENTER, "📁", egui::FontId::proportional(14.0), icon);
        x += 22.0;
        let cg = painter.layout_no_wrap(self.list_counts.get(folder).copied().unwrap_or(0).to_string(), egui::FontId::proportional(11.5), p.weak);
        let cx = rect.right() - 10.0 - cg.size().x;
        painter.galley(egui::pos2(cx, cy - cg.size().y / 2.0), cg, p.weak);
        let name = folder.rsplit('/').next().unwrap_or(folder).to_string();
        let g = painter.layout_job(one_line(name, if depth == 0 { 13.5 } else { 13.0 }, p.text, cx - 6.0 - x));
        painter.galley(egui::pos2(x, cy - g.size().y / 2.0), g, p.text);
        if r.clicked() && !filter.active() {
            state.set_open(!open);
            state.store(ui.ctx());
        }
        if self.drop_target(ui.ctx(), rect, folder) {
            ui.painter().rect_stroke(rect.shrink(1.0), 4.0, egui::Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
        }
        let folder = folder.to_string();
        r.context_menu(|ui| self.folder_menu(ui, &folder));
        open
    }

    fn folder_menu(&mut self, ui: &mut egui::Ui, sub: &str) {
        if self.store.team.owns_folder(sub) {
            ui.label(RichText::new(t("team.folder_readonly")).weak());
            return;
        }
        if ui.button(t("ui.folder.new_session")).clicked() {
            let s = Session { folder: sub.to_string(), ..Default::default() };
            self.editor = Some(crate::app::Editor::open(None, s));
            ui.close();
        }
        if ui.button(t("ui.folder.new_sub")).clicked() {
            self.win.new_folder = Some((sub.to_string(), String::new()));
            ui.close();
        }
        ui.separator();
        ui.label(RichText::new(t("ui.folder.color")).small().weak());
        let current = self.store.folder_colors.get(sub).copied();
        let p = theme::pal();
        let mut choice: Option<Option<[u8; 3]>> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            for c in std::iter::once(None).chain(FOLDER_COLORS.iter().copied().map(Some)) {
                let (rect, r) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::click());
                let r = r.on_hover_text(if c.is_none() { t("ui.no_color") } else { t("ui.folder.use_color") });
                let center = rect.center();
                match c {
                    Some(rgb) => {
                        ui.painter().circle_filled(center, 7.0, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                    }
                    None => {
                        ui.painter().circle_stroke(center, 6.5, egui::Stroke::new(1.0, p.weak));
                        ui.painter().line_segment([center + Vec2::new(-4.0, 4.0), center + Vec2::new(4.0, -4.0)], egui::Stroke::new(1.0, p.weak));
                    }
                }
                if c == current || r.hovered() {
                    ui.painter().circle_stroke(center, 9.0, egui::Stroke::new(1.5, p.text));
                }
                if r.clicked() {
                    choice = Some(c);
                }
            }
        });
        if let Some(c) = choice {
            match c {
                Some(rgb) => {
                    self.store.folder_colors.insert(sub.to_string(), rgb);
                }
                None => {
                    self.store.folder_colors.remove(sub);
                }
            }
            self.dirty = true;
            ui.close();
        }
        if ui.button(t("ui.folder.custom_color")).clicked() {
            let c = current.map_or(p.accent, |c| Color32::from_rgb(c[0], c[1], c[2]));
            self.win.folder_color = Some((sub.to_string(), c));
            ui.close();
        }
        ui.separator();
        if ui.button(t("ui.folder.delete")).clicked() {
            let before = self.store.sessions.clone();
            self.store.remove_folder(sub);
            let after = self.store.sessions.clone();
            for (o, n) in before.iter().zip(after.iter()) {
                if o.folder != n.folder {
                    self.agents_follow(o, Some(n));
                }
            }
            self.dirty = true;
            ui.close();
        }
    }

    fn renames(&self, i: usize) -> bool {
        self.rename_session.as_ref().is_some_and(|(row, ..)| *row == i)
    }

    /// The field in a row while its session is renamed: Enter or a click elsewhere saves,
    /// Escape leaves the name as it was.
    fn rename_field(&mut self, ui: &mut egui::Ui, row: egui::Rect, name_x: f32, i: usize) {
        if !self.renames(i) {
            return;
        }
        let Some((_, mut text, focus)) = self.rename_session.take() else { return };
        let rect = egui::Rect::from_min_max(egui::pos2(name_x - 5.0, row.top() + 3.0), egui::pos2(row.right() - 5.0, row.bottom() - 3.0));
        let r = ui.put(rect, egui::TextEdit::singleline(&mut text).id(egui::Id::new("rename_session")).margin(egui::Margin::symmetric(4, 2)).font(egui::FontId::proportional(13.5)));
        if focus {
            r.request_focus();
            if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count()))));
                st.store(ui.ctx(), r.id);
            }
            self.rename_session = Some((i, text, egui::TextEdit::load_state(ui.ctx(), r.id).is_none()));
            return;
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            return;
        }
        if !r.lost_focus() {
            self.rename_session = Some((i, text, false));
            return;
        }
        let Some(old) = self.store.sessions.get(i).cloned() else { return };
        let shown = if old.name.trim().is_empty() { old.display_name() } else { old.name.clone() };
        if let Some(name) = crate::marks::renamed(&shown, &text) {
            self.store.sessions[i].name = name;
            let new = self.store.sessions[i].clone();
            self.agents_follow(&old, Some(&new));
            self.dirty = true;
        }
    }

    /// Double-click opens a session; right-click shows its menu.
    fn session_events(&mut self, r: &egui::Response, i: usize) {
        let Some(s) = self.store.sessions.get(i) else { return };
        let r = if s.comment.is_empty() { r.clone() } else { r.clone().on_hover_text(&s.comment) };
        self.marks_seen.push(i);
        if r.drag_started_by(egui::PointerButton::Primary) {
            // one of several marked rows takes the others along
            self.drag_sessions = if self.marks.is_marked(i) { self.marks.set.iter().copied().collect() } else { vec![i] };
            // sessions taken over from a team stay where the team put them
            self.drag_sessions.retain(|&d| self.store.sessions.get(d).is_some_and(|s| s.team.is_empty()));
        }
        let folder = s.folder.clone();
        self.drop_target(&r.ctx, r.rect, &folder);
        if r.clicked() {
            let m = r.ctx.input(|i| i.modifiers);
            let now = r.ctx.input(|i| i.time);
            let since = self.row_click.filter(|(row, _)| *row == i).map(|(_, at)| now - at);
            let only = self.marks.is_marked(i) && self.marks.set.len() == 1;
            self.row_click = Some((i, now));
            let order = self.marks_order.clone();
            self.marks.click(i, m.command, m.shift, &order);
            self.marks_active = true;
            if crate::marks::starts_rename(only, since, m.command || m.shift) && self.store.sessions[i].team.is_empty() {
                let s = &self.store.sessions[i];
                let name = if s.name.trim().is_empty() { s.display_name() } else { s.name.clone() };
                self.rename_session = Some((i, name, true));
                // the keys go to the field, not to the list (Delete would delete the session)
                self.marks_active = false;
            }
        }
        if r.secondary_clicked() {
            self.marks.context(i);
            self.marks_active = true;
        }
        if r.double_clicked() {
            self.rename_session = None;
            // the opened tab gets the keyboard
            self.marks_active = false;
            if let Some(s) = self.store.sessions.get(i).cloned() {
                self.actions.push(Action::Open(s));
            }
        }
        // right-click on one of several marked rows: the actions for all of them
        if self.marks.is_marked(i) && self.marks.set.len() > 1 {
            let n = self.marks.set.len();
            r.context_menu(|ui| {
                if ui.button(tf("ui.sessions.delete_n", &[("n", &n)])).clicked() {
                    self.win.delete_sessions = Some(self.marks.set.iter().copied().collect());
                    ui.close();
                }
            });
            return;
        }
        r.context_menu(|ui| {
            if ui.button(t("ui.session.execute")).clicked() {
                if let Some(s) = self.store.sessions.get(i).cloned() {
                    self.actions.push(Action::Open(s));
                }
                ui.close();
            }
            if ui.button(t("ui.session.edit")).clicked() {
                self.actions.push(Action::EditSession(Some(i), None));
                ui.close();
            }
            if ui.button(t("ui.session.duplicate")).clicked() {
                self.actions.push(Action::DuplicateSession(i));
                ui.close();
            }
            if ui.button(t("ui.session.delete")).clicked() {
                self.win.delete_sessions = Some(vec![i]);
                ui.close();
            }
            ui.separator();
            if ui.button(t("ui.session.desktop_shortcut")).clicked() {
                self.actions.push(Action::DesktopShortcut(i));
                ui.close();
            }
        });
    }

    fn macros_panel(&mut self, ui: &mut egui::Ui) {
        let label = if self.recording.is_some() { t("ui.macros.stop") } else { t("ui.macros.record") };
        if ui.add_sized([ui.available_width(), 30.0], egui::Button::new(label)).clicked() {
            self.actions.push(Action::ToggleRecord);
        }
        ui.add_space(4.0);
        ui.label(RichText::new(t("ui.macros.hint")).small().weak());
        ui.add_space(4.0);
        ui.separator();
        ui.spacing_mut().item_spacing.y = 1.0;
        if self.store.macros.is_empty() {
            ui.label(RichText::new(t("ui.macros.none")).weak());
        }
        let mut del = None;
        for (i, m) in self.store.macros.iter().enumerate() {
            let r = list_item(ui, &format!("⏵  {}", m.name), false).on_hover_text(m.text.escape_debug().to_string());
            if r.double_clicked() {
                self.actions.push(Action::PlayMacro(i));
            }
            r.context_menu(|ui| {
                if ui.button(t("ui.macros.play")).clicked() {
                    self.actions.push(Action::PlayMacro(i));
                    ui.close();
                }
                if ui.button(t("common.delete")).clicked() {
                    del = Some(i);
                    ui.close();
                }
            });
        }
        if let Some(i) = del {
            self.store.macros.remove(i);
            self.dirty = true;
        }
    }


    pub fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let numbers = self.store.settings.show_tab_numbers;
        let closebtn = self.store.settings.show_close_button;
        let p = theme::pal();
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 6, right: 6, top: 6, bottom: 0 }).show(ui, |ui| {
            ui.set_height(30.0);
            egui::ScrollArea::horizontal().id_salt("tabs").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for i in 0..self.tabs.len() {
                        let tab = &self.tabs[i];
                        let id = tab.id;
                        let mut label = if i == 0 { t("ui.tab.home").to_string() } else { tab.label() };
                        if label.chars().count() > 28 {
                            label = format!("{}…", label.chars().take(27).collect::<String>());
                        }
                        if numbers && i > 0 {
                            label = format!("{i}. {label}");
                        }
                        if tab.detached {
                            label = format!("⬈ {label}");
                        }
                        let exited = matches!(&tab.kind, TabKind::Term(t) if t.exited.is_some());
                        let active = i == self.active;
                        let fill = if active { p.tab_active } else { p.tab_idle };
                        let color = tab.color;
                        // No border: the active tab has the content color and flows into it.
                        let resp = egui::Frame::new()
                            .fill(fill)
                            .corner_radius(egui::CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 })
                            // Frames sit at the top of the row: idle tabs start 2 px lower so all end on the content.
                            .outer_margin(egui::Margin { top: if active { 0 } else { 2 }, ..Default::default() })
                            .inner_margin(egui::Margin { left: 12, right: 8, top: if active { 7 } else { 5 }, bottom: 5 })
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if !active {
                                    ui.visuals_mut().override_text_color = Some(p.weak);
                                }
                                ui.horizontal(|ui| {
                                    if let Some(c) = color {
                                        let (r, _) = ui.allocate_exact_size(Vec2::new(8.0, 8.0), egui::Sense::hover());
                                        ui.painter().circle_filled(r.center(), 4.0, c);
                                    }
                                    let mut text = RichText::new(label);
                                    if exited {
                                        text = text.color(p.danger);
                                    }
                                    if active {
                                        text = text.strong();
                                    }
                                    let r = ui.add(egui::Label::new(text).sense(egui::Sense::click()).selectable(false));
                                    // only its place: it is drawn below, once it is known whether the pointer is on it
                                    let close = (i > 0 && closebtn).then(|| ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover()).0);
                                    (r, close)
                                })
                                .inner
                            });
                        let (r, close) = resp.inner;
                        if active {
                            accent_glow(ui.painter(), resp.response.rect, p.accent);
                        }
                        let r = r.union(resp.response.interact(egui::Sense::click()));
                        // The whole tab takes clicks and lies over the ✖, which would never get one:
                        // the ✖ is asked again on top of it.
                        let closed = close.is_some_and(|rect| {
                            let c = ui.interact(rect.expand(2.0), egui::Id::new(("tab_close", id)), egui::Sense::click()).on_hover_text(t("common.close"));
                            if c.hovered() {
                                ui.painter().rect_filled(rect, 4.0, if c.is_pointer_button_down_on() { p.danger } else { theme::tint(fill, p.danger, 0.55) });
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let ink = if c.hovered() { Color32::WHITE } else if active { p.text } else { p.weak };
                            // two strokes, not the ✖ of the font: that glyph does not sit in the middle of its box
                            let (c0, d) = (rect.center(), 3.5);
                            let stroke = egui::Stroke::new(1.6, ink);
                            ui.painter().line_segment([c0 + Vec2::new(-d, -d), c0 + Vec2::new(d, d)], stroke);
                            ui.painter().line_segment([c0 + Vec2::new(-d, d), c0 + Vec2::new(d, -d)], stroke);
                            c.clicked()
                        });
                        if r.clicked() {
                            self.active = i;
                        }
                        if r.middle_clicked() && i > 0 {
                            self.actions.push(Action::Close(id));
                        }
                        if closed {
                            self.actions.push(Action::Close(id));
                        }
                        if i > 0 {
                            r.context_menu(|ui| self.tab_menu(ui, i, id));
                        }
                    }
                    self.new_tab_button(ui);
                });
            });
        });
    }

    fn tab_menu(&mut self, ui: &mut egui::Ui, i: usize, id: u64) {
        if ui.button(t("ui.tab.rename")).clicked() {
            self.win.rename_tab = Some((id, self.tabs[i].label()));
            ui.close();
        }
        if ui.button(t("ui.tab.color")).clicked() {
            self.win.tab_color = Some((id, self.tabs[i].color.unwrap_or(crate::theme::pal().accent)));
            ui.close();
        }
        if ui.button(t("ui.tab.duplicate")).clicked() {
            self.actions.push(Action::Duplicate(id));
            ui.close();
        }
        if ui.button(t("ui.tab.close")).clicked() {
            self.actions.push(Action::Close(id));
            ui.close();
        }
        ui.separator();
        if ui.button(t("ui.tab.close_left")).clicked() {
            self.actions.push(Action::CloseLeft(id));
            ui.close();
        }
        if ui.button(t("ui.tab.close_right")).clicked() {
            self.actions.push(Action::CloseRight(id));
            ui.close();
        }
        if ui.button(t("ui.tab.close_others")).clicked() {
            self.actions.push(Action::CloseOthers(id));
            ui.close();
        }
        if ui.button(t("ui.tab.close_all")).clicked() {
            self.actions.push(Action::CloseAll);
            ui.close();
        }
        ui.separator();
        let det = self.tabs[i].detached;
        if ui.button(if det { t("ui.tab.reattach") } else { t("ui.tab.detach") }).clicked() {
            self.actions.push(Action::Detach(id, !det));
            ui.close();
        }
        if matches!(self.tabs[i].kind, TabKind::Term(_)) {
            if ui.button(t("ui.save_output")).clicked() {
                self.actions.push(Action::SaveOutput(id));
                ui.close();
            }
            if ui.button(t("ui.clear_scrollback")).clicked() {
                self.actions.push(Action::ClearScrollback(id));
                ui.close();
            }
        }
    }

    pub fn tab_content(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let a = self.active;
        // Split mode shows several terminal tabs at once.
        let panes = match self.split {
            Split::Single => 1,
            Split::Vertical | Split::Horizontal => 2,
            Split::Four => 4,
        };
        let is_term = matches!(self.tabs[a].kind, TabKind::Term(_)) && !self.tabs[a].detached;
        if panes > 1 && is_term {
            let mut idx: Vec<usize> = vec![a];
            for (i, t) in self.tabs.iter().enumerate() {
                if idx.len() >= panes {
                    break;
                }
                if i != a && matches!(t.kind, TabKind::Term(_)) && !t.detached {
                    idx.push(i);
                }
            }
            idx.sort();
            let rects: Vec<egui::Rect> = match self.split {
                Split::Vertical => {
                    let (l, r) = rect.split_left_right_at_fraction(0.5);
                    vec![l, r]
                }
                Split::Horizontal => {
                    let (t, b) = rect.split_top_bottom_at_fraction(0.5);
                    vec![t, b]
                }
                _ => {
                    let (t, b) = rect.split_top_bottom_at_fraction(0.5);
                    let (tl, tr) = t.split_left_right_at_fraction(0.5);
                    let (bl, br) = b.split_left_right_at_fraction(0.5);
                    vec![tl, tr, bl, br]
                }
            };
            for (n, r) in rects.into_iter().enumerate() {
                let r = r.shrink(1.0);
                match idx.get(n) {
                    Some(&i) => {
                        self.term_pane(ui, i, r);
                        if i == self.active {
                            ui.painter().rect_stroke(r, 0.0, egui::Stroke::new(1.5, crate::theme::pal().accent), egui::StrokeKind::Inside);
                        }
                    }
                    None => {
                        ui.painter().rect_filled(r, 0.0, ui.visuals().faint_bg_color);
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, t("ui.split.empty_pane"), egui::FontId::proportional(13.0), ui.visuals().weak_text_color());
                    }
                }
            }
            return;
        }
        if self.tabs[a].detached {
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(rect.height() / 3.0);
                    ui.label(t("ui.tab.detached"));
                    if ui.button(t("ui.tab.reattach_this")).clicked() {
                        let id = self.tabs[a].id;
                        self.actions.push(Action::Detach(id, false));
                    }
                });
            });
            return;
        }
        // RDP tabs not shown: nothing stays pressed on their servers (Ctrl+Tab, a click on another tab)
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if let (true, TabKind::Rdp(r)) = (i != a, &mut t.kind) {
                r.blur();
            }
        }
        match &self.tabs[a].kind {
            TabKind::Home => {
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| self.home(ui));
            }
            TabKind::Term(_) if self.tabs[a].has_switch() => self.ssh_tab_with_files(ui, a, rect),
            TabKind::Term(_) => self.term_pane(ui, a, rect),
            TabKind::Files(_) => {
                let id = self.tabs[a].id;
                let mut events = Vec::new();
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink(4.0)), |ui| {
                    if let TabKind::Files(f) = &mut self.tabs[a].kind {
                        events = f.ui(ui);
                    }
                });
                self.file_events(id, events);
            }
            TabKind::Editor(_) => {
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    if let TabKind::Editor(e) = &mut self.tabs[a].kind {
                        e.ui(ui, true);
                    }
                });
            }
            TabKind::Rdp(_) => {
                let id = self.tabs[a].id;
                let focused = !self.dialog_open() && !self.marks_active;
                let mut acts = Vec::new();
                if let TabKind::Rdp(r) = &mut self.tabs[a].kind {
                    acts = r.ui(ui, rect, focused);
                }
                self.rdp_acts(id, acts);
            }
        }
    }

    /// An SSH tab with a file view: the Terminal / Files / Both switch above, then the chosen view.
    fn ssh_tab_with_files(&mut self, ui: &mut egui::Ui, i: usize, rect: egui::Rect) {
        const BAR: f32 = 34.0;
        let (bar, body) = rect.split_top_bottom_at_y(rect.top() + BAR);
        let mut v = match self.tabs[i].view {
            TabView::Terminal => 0u8,
            TabView::Files => 1,
            TabView::Both => 2,
        };
        ui.scope_builder(egui::UiBuilder::new().max_rect(bar.shrink2(Vec2::new(6.0, 2.0))), |ui| {
            ui.horizontal_centered(|ui| {
                theme::segmented(ui, &mut v, &[(0, format!("⌨  {}", t("ftp.view.terminal"))), (1, format!("📁  {}", t("ftp.view.files"))), (2, format!("🗗  {}", t("ftp.view.both")))]);
            });
        });
        self.tabs[i].view = match v {
            1 => TabView::Files,
            2 => TabView::Both,
            _ => TabView::Terminal,
        };
        let id = self.tabs[i].id;
        let files_in = |app: &mut Self, ui: &mut egui::Ui, r: egui::Rect| {
            let mut events = Vec::new();
            ui.scope_builder(egui::UiBuilder::new().max_rect(r.shrink(4.0)), |ui| {
                if let Some(f) = app.tabs[i].files.as_mut() {
                    events = f.ui(ui);
                }
            });
            app.file_events(id, events);
        };
        match self.tabs[i].view {
            TabView::Terminal => self.term_pane(ui, i, body),
            TabView::Files => files_in(self, ui, body),
            TabView::Both => {
                // terminal above, files below; the line between them can be dragged
                let share = self.tabs[i].both_split.clamp(0.25, 0.8);
                let y = body.top() + body.height() * share;
                let handle = egui::Rect::from_min_max(egui::pos2(body.left(), y - 3.0), egui::pos2(body.right(), y + 3.0));
                let r = ui.interact(handle, egui::Id::new(("both_split", id)), egui::Sense::drag());
                if r.hovered() || r.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                }
                if r.dragged() {
                    if let Some(p) = r.interact_pointer_pos() {
                        self.tabs[i].both_split = ((p.y - body.top()) / body.height()).clamp(0.25, 0.8);
                    }
                }
                let top = egui::Rect::from_min_max(body.min, egui::pos2(body.right(), y - 3.0));
                let bottom = egui::Rect::from_min_max(egui::pos2(body.left(), y + 3.0), body.max);
                // the keyboard goes to the part clicked last
                if let Some(p) = ui.input(|i| if i.pointer.any_pressed() { i.pointer.interact_pos() } else { None }) {
                    if bottom.contains(p) {
                        self.tabs[i].files_focus = true;
                    } else if top.contains(p) {
                        self.tabs[i].files_focus = false;
                    }
                }
                self.term_pane(ui, i, top);
                let line = if r.hovered() || r.dragged() { crate::theme::pal().accent } else { ui.visuals().widgets.noninteractive.bg_stroke.color };
                ui.painter().hline(body.x_range(), y, egui::Stroke::new(if r.dragged() { 2.0 } else { 1.0 }, line));
                files_in(self, ui, bottom);
            }
        }
    }

    pub fn term_pane(&mut self, ui: &mut egui::Ui, i: usize, rect: egui::Rect) {
        let pal = self.palette();
        let focused = i == self.active && !self.dialog_open() && !self.marks_active && !self.sftp_side_active && self.tabs[i].terminal_gets_keys();
        let id = self.tabs[i].id;
        // Remote monitoring bar under SSH terminals.
        let mut show_overview_again = false;
        let rect = if let Some(m) = &self.tabs[i].monitor {
            let (top, bar) = rect.split_top_bottom_at_y(rect.bottom() - crate::monitor::BAR_HEIGHT);
            show_overview_again = m.bar(ui, bar);
            top
        } else {
            rect
        };
        let mut clip = self.clipboard.take();
        let resp = match &mut self.tabs[i].kind {
            TabKind::Term(t) => t.ui(ui, rect, focused, &pal, &mut clip),
            _ => return,
        };
        self.clipboard = clip;
        // A connection problem, explained, with the fix one click away.
        if let (Some(h), false) = (self.tabs[i].hint, self.tabs[i].hint_closed) {
            let p = theme::pal();
            let w = (rect.width() - 24.0).min(560.0);
            let area = egui::Rect::from_min_size(egui::pos2(rect.right() - w - 12.0, rect.top() + 10.0), egui::vec2(w, 200.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
            let mut close = false;
            let mut forget = false;
            let mut edit = false;
            let mut reconnect = false;
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(40, 26, 20, 245))
                .stroke(egui::Stroke::new(1.0, p.warn))
                .corner_radius(10)
                .inner_margin(egui::Margin::same(14))
                .show(&mut child, |ui| {
                    ui.set_width(w - 28.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("⚠ {}", h.title())).strong().color(Color32::from_rgb(255, 196, 120)));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(egui::Button::new(RichText::new("✖").color(Color32::LIGHT_GRAY)).frame(false)).clicked() {
                                close = true;
                            }
                        });
                    });
                    ui.add(egui::Label::new(RichText::new(h.help()).color(Color32::from_rgb(235, 228, 220))).wrap());
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        if h == crate::diag::Hint::HostKeyChanged && theme::primary(ui, t("ui.hint.forget_key")).clicked() {
                            forget = true;
                        }
                        if h != crate::diag::Hint::HostKeyChanged && ui.button(t("ui.session.edit")).clicked() {
                            edit = true;
                        }
                        if ui.button(t("ui.hint.reconnect")).clicked() {
                            reconnect = true;
                        }
                    });
                });
            let id = self.tabs[i].id;
            if close {
                self.tabs[i].hint_closed = true;
            }
            if forget {
                if let Some(s) = self.tabs[i].session.clone() {
                    match crate::diag::forget_host_key(&s.host, s.port) {
                        Ok(()) => self.actions.push(Action::Restart(id)),
                        Err(e) => self.win.error = Some(e),
                    }
                }
            }
            if edit {
                let idx = self.tabs[i].session.as_ref().and_then(|s| self.store.sessions.iter().position(|x| x == s));
                let kind = self.tabs[i].session.as_ref().map(|s| s.kind);
                match idx {
                    Some(n) => self.actions.push(Action::EditSession(Some(n), None)),
                    None => {
                        if let Some(s) = self.tabs[i].session.clone() {
                            self.editor = Some(crate::app::Editor::open(None, s));
                        } else {
                            self.actions.push(Action::EditSession(None, kind));
                        }
                    }
                }
            }
            if reconnect {
                self.actions.push(Action::Restart(id));
            }
        }
        // Server overview, written into the terminal like a welcome message once the first
        // complete figures arrived after login: it waits for an empty prompt, clears that line,
        // prints the overview and lets the shell print its prompt again below it.
        use crate::app::Overview;
        let now = std::time::Instant::now();
        let stats = self.tabs[i].monitor.as_ref().and_then(|m| m.stats()).filter(|s| s.samples >= 2);
        if show_overview_again {
            self.tabs[i].overview = Overview::Waiting;
        }
        if let Some(s) = stats {
            if self.tabs[i].overview == Overview::Waiting {
                self.tabs[i].overview = Overview::Until(now + std::time::Duration::from_secs(120));
            }
            if let Overview::Until(t) = self.tabs[i].overview {
                if let TabKind::Term(term) = &self.tabs[i].kind {
                    if term.idle_prompt() {
                        let text = format!("\r\x1b[2K{}", crate::monitor::overview_ansi(&s, term.cols()));
                        crate::dlog!("overview", "server overview printed at the prompt ({} columns)", term.cols());
                        term.inject(text.as_bytes());
                        term.write(b"\r");
                        self.tabs[i].overview = Overview::Closed;
                    } else if now > t {
                        self.tabs[i].overview = Overview::Closed;
                    } else {
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
                    }
                }
            }
        }
        if resp.clicked {
            self.active = i;
        }
        if !resp.typed.is_empty() {
            self.send_typed(i, &resp.typed);
        }
        let zoom = ui.input(|inp| inp.zoom_delta());
        let ctrl_wheel = (zoom - 1.0).abs() > 0.001;
        if ctrl_wheel && ui.rect_contains_pointer(rect) {
            let d = if zoom > 1.0 { 1.0 } else { -1.0 };
            if let TabKind::Term(t) = &mut self.tabs[i].kind {
                t.zoom(d);
            }
        }
        if resp.context_menu {
            let pos = ui.ctx().pointer_latest_pos().unwrap_or_default();
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("term_menu"), (id, pos)));
        }
        self.term_context_menu(ui.ctx());
    }

    pub(crate) fn dialog_open(&self) -> bool {
        let paste = self.tabs.get(self.active).map(|t| matches!(&t.kind, TabKind::Term(term) if term.pending_paste.is_some())).unwrap_or(false);
        // Questions of file views. "The file exists" is asked in front of whatever tab is shown; a file
        // view's own questions (new folder, password, refused host key) only show while that view is
        // drawn, which beside a terminal means "Both".
        let asks = self.tabs.iter().any(|t| t.file_tab().is_some_and(|f| f.has_question()));
        let beside = self.tabs.get(self.active).is_some_and(|t| t.view == TabView::Both && t.file_tab().is_some_and(|f| f.modal_open()));
        let files = asks || beside;
        let csv = matches!(self.pw_action, Some(crate::pwui::PwAction::ConfirmCsv));
        files || csv || self.win.tab_color.is_some() || self.win.folder_color.is_some() || self.editor.is_some() || self.win.find || self.win.rename_tab.is_some() || self.win.new_folder.is_some() || self.win.delete_sessions.is_some() || self.win.macro_name.is_some() || self.tunnel_edit.is_some()
            || self.win.error.is_some() || self.win.confirm_exit || self.win.confirm_reset || self.win.confirm_close_editor.is_some() || self.win.confirm_close_files.is_some() || self.vault_dialog.is_some() || self.save_prompt.is_some() || self.cred_edit.is_some() || paste
    }

    fn term_context_menu(&mut self, ctx: &egui::Context) {
        let Some((id, pos)) = ctx.data(|d| d.get_temp::<(u64, egui::Pos2)>(egui::Id::new("term_menu"))) else { return };
        let mut close = false;
        let r = egui::Area::new(egui::Id::new("term_menu_area")).fixed_pos(pos).order(egui::Order::Foreground).show(ctx, |ui| {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                let Some(i) = self.tabs.iter().position(|t| t.id == id) else {
                    close = true;
                    return;
                };
                if ui.button(t("ui.copy")).clicked() {
                    if let Some(t) = self.tabs[i].term() {
                        if let Some(s) = t.selection_text() {
                            ctx.copy_text(s);
                        }
                    }
                    close = true;
                }
                if ui.button(t("ui.paste")).clicked() {
                    let text = self.clipboard.as_mut().and_then(|c| c.get_text().ok());
                    if let (Some(text), Some(t)) = (text, self.tabs[i].term()) {
                        t.request_paste(text);
                    }
                    close = true;
                }
                ui.separator();
                if ui.button(t("ui.find")).clicked() {
                    self.win.find = true;
                    close = true;
                }
                if ui.button(t("ui.save_output")).clicked() {
                    self.actions.push(Action::SaveOutput(id));
                    close = true;
                }
                if ui.button(t("ui.clear_scrollback")).clicked() {
                    self.actions.push(Action::ClearScrollback(id));
                    close = true;
                }
                if ui.button(t("ui.term.font_bigger")).clicked() {
                    if let Some(t) = self.tabs[i].term() {
                        t.zoom(1.0);
                    }
                    close = true;
                }
                if ui.button(t("ui.term.font_smaller")).clicked() {
                    if let Some(t) = self.tabs[i].term() {
                        t.zoom(-1.0);
                    }
                    close = true;
                }
                if ui.button(t("ui.term.rename")).clicked() {
                    self.win.rename_tab = Some((id, self.tabs[i].label()));
                    close = true;
                }
            });
        });
        if close || r.response.clicked_elsewhere() {
            ctx.data_mut(|d| d.remove::<(u64, egui::Pos2)>(egui::Id::new("term_menu")));
        }
    }

    /// The "+" after the tabs: a menu of the local terminals this computer has, the text editor
    /// and a new connection.
    fn new_tab_button(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal();
        let (rect, r) = ui.allocate_exact_size(Vec2::new(30.0, ui.available_height().min(34.0)), egui::Sense::click());
        let spot = egui::Rect::from_center_size(rect.center() + Vec2::new(0.0, 1.0), Vec2::splat(24.0));
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&r));
        if r.hovered() || open {
            ui.painter().rect_filled(spot, 6.0, if r.is_pointer_button_down_on() { theme::tint(p.accent, Color32::BLACK, 0.15) } else { p.accent });
        }
        let stroke = egui::Stroke::new(1.8, if r.hovered() || open { Color32::WHITE } else { p.text });
        let c = spot.center();
        ui.painter().line_segment([c - Vec2::new(5.5, 0.0), c + Vec2::new(5.5, 0.0)], stroke);
        ui.painter().line_segment([c - Vec2::new(0.0, 5.5), c + Vec2::new(0.0, 5.5)], stroke);
        let r = r.on_hover_text(t("ui.tab.new_tip")).on_hover_cursor(egui::CursorIcon::PointingHand);
        egui::Popup::menu(&r).gap(6.0).frame(theme::menu_frame()).show(|ui| {
            theme::menu_items(ui);
            ui.set_min_width(190.0);
            for s in crate::app::new_tab_choices() {
                if ui.button(format!("{}  {}", s.kind.icon(), s.name)).clicked() {
                    self.actions.push(Action::Open(s));
                    ui.close();
                }
            }
            ui.separator();
            if ui.button(t("ui.tools.builtin_editor")).clicked() {
                self.actions.push(Action::OpenLocalEditor);
                ui.close();
            }
            if ui.button(format!("➕  {}", t("conn.title_new"))).clicked() {
                self.actions.push(Action::EditSession(None, None));
                ui.close();
            }
        });
    }

    fn home(&mut self, ui: &mut egui::Ui) {
        let rect = ui.max_rect();
        let bg = ui.visuals().extreme_bg_color;
        ui.painter().rect_filled(rect, 0.0, bg);
        if self.store.settings.home_animation {
            crate::homeart::show(ui, rect, bg, self.screenshot.is_some());
        }
        // the logo and the name in the middle; with recent connections, both together centred
        let recent: Vec<Session> = self.store.recent.iter().take(10).cloned().collect();
        const ROW: f32 = 30.0;
        let list_h = if recent.is_empty() { 0.0 } else { 28.0 + 22.0 + recent.len() as f32 * ROW + 8.0 };
        let c = if recent.is_empty() {
            rect.center() - Vec2::new(0.0, 40.0)
        } else {
            let top = (rect.center().y - (208.0 + list_h) / 2.0).max(rect.top() + 24.0);
            egui::pos2(rect.center().x, top + 48.0)
        };
        let logo = egui::Rect::from_center_size(c, Vec2::splat(96.0));
        theme::logo(ui.painter(), logo, 20.0, ">_", egui::FontId::monospace(38.0));
        let p = theme::pal();
        ui.painter().text(c + Vec2::new(0.0, 84.0), egui::Align2::CENTER_CENTER, t("app.name"), egui::FontId::proportional(28.0), p.text);
        ui.painter().text(c + Vec2::new(0.0, 114.0), egui::Align2::CENTER_CENTER, t("ui.home.tagline"), egui::FontId::proportional(14.0), p.weak);
        // one line per start, drawn by chance; a click brings another (none in screenshots)
        if self.store.settings.home_quips && self.screenshot.is_none() {
            let id = egui::Id::new("home_quip");
            let chance = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() as usize).unwrap_or(0);
            let i = ui.data(|d| d.get_temp::<usize>(id)).unwrap_or_else(|| {
                let i = chance() % HOME_QUIPS.len();
                ui.data_mut(|d| d.insert_temp(id, i));
                i
            });
            let r = ui.painter().text(c + Vec2::new(0.0, 152.0), egui::Align2::CENTER_CENTER, t(HOME_QUIPS[i]), egui::FontId::proportional(13.0), p.weak.gamma_multiply(0.85));
            let click = ui.interact(r.expand(6.0), id, egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if click.clicked() {
                ui.data_mut(|d| d.insert_temp(id, next_quip(i, chance(), HOME_QUIPS.len())));
            }
        }
        if !recent.is_empty() {
            self.home_recent(ui, egui::pos2(c.x, c.y + 160.0 + 28.0), &recent);
        }
    }

    /// The last connections started, on the start page: a click connects again.
    fn home_recent(&mut self, ui: &mut egui::Ui, top: egui::Pos2, recent: &[Session]) {
        const ROW: f32 = 30.0;
        let p = theme::pal();
        let w = 380.0_f32.min(ui.max_rect().width() - 32.0);
        let painter = ui.painter().clone();
        painter.text(egui::pos2(top.x - w / 2.0 + 4.0, top.y + 8.0), egui::Align2::LEFT_CENTER, t("ui.home.recent"), egui::FontId::proportional(12.5), p.weak);
        let card = egui::Rect::from_min_size(egui::pos2(top.x - w / 2.0, top.y + 22.0), Vec2::new(w, recent.len() as f32 * ROW + 8.0));
        painter.rect_filled(card, 8.0, p.card.gamma_multiply(0.92));
        painter.rect_stroke(card, 8.0, egui::Stroke::new(1.0, p.border.gamma_multiply(0.6)), egui::StrokeKind::Inside);
        for (n, s) in recent.iter().enumerate() {
            let row = egui::Rect::from_min_size(card.left_top() + Vec2::new(4.0, 4.0 + n as f32 * ROW), Vec2::new(w - 8.0, ROW));
            let r = ui.interact(row, egui::Id::new(("home_recent", n)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if r.hovered() {
                painter.rect_filled(row, 5.0, ui.visuals().widgets.hovered.weak_bg_fill);
            }
            let (label, rgb) = s.badge();
            let badge = theme::kind_badge(&painter, egui::pos2(row.left() + 8.0, row.center().y), label, rgb);
            let name = s.display_name();
            let host = if s.host.is_empty() || name.contains(s.host.as_str()) { String::new() } else { s.host.clone() };
            let mut right = row.right() - 10.0;
            if !host.is_empty() {
                let g = painter.layout_job(one_line(host, 12.0, p.weak, (w * 0.4).max(0.0)));
                right -= g.size().x;
                painter.galley(egui::pos2(right, row.center().y - g.size().y / 2.0), g, p.weak);
                right -= 12.0;
            }
            let nx = badge.right() + 9.0;
            let g = painter.layout_job(one_line(name, 13.5, p.text, right - nx));
            painter.galley(egui::pos2(nx, row.center().y - g.size().y / 2.0), g, p.text);
            if r.clicked() {
                self.actions.push(Action::Open(s.clone()));
            }
        }
    }

    pub fn detached_windows(&mut self, ctx: &egui::Context) {
        let ids: Vec<(usize, u64, String)> = self.tabs.iter().enumerate().filter(|(_, t)| t.detached).map(|(i, t)| (i, t.id, t.label())).collect();
        for (i, id, title) in ids {
            let vid = egui::ViewportId::from_hash_of(("detached", id));
            let mut reattach = false;
            ctx.show_viewport_immediate(vid, egui::ViewportBuilder::default().with_title(title).with_inner_size([820.0, 520.0]), |ui, _class| {
                if ui.ctx().input(|inp| inp.viewport().close_requested()) {
                    reattach = true;
                }
                egui::CentralPanel::no_frame().show(ui, |ui| {
                    let rect = ui.available_rect_before_wrap();
                    let pal = self.palette();
                    let mut clip = self.clipboard.take();
                    let resp = match &mut self.tabs[i].kind {
                        TabKind::Term(t) => Some(t.ui(ui, rect, true, &pal, &mut clip)),
                        _ => None,
                    };
                    self.clipboard = clip;
                    if let Some(resp) = resp {
                        if !resp.typed.is_empty() {
                            self.send_typed(i, &resp.typed);
                        }
                    }
                });
            });
            if reattach {
                self.actions.push(Action::Detach(id, false));
            }
        }
    }

    pub fn windows(&mut self, ctx: &egui::Context) {
        if let Some(msg) = self.win.error.clone() {
            let mut open = !crate::theme::escape(ctx);
            crate::theme::modal(egui::Id::new("message")).show(ctx, |ui| {
                ui.set_width(420.0);
                theme::ask_header(ui, "ℹ", theme::pal().accent, t("ui.message.title"), "");
                ui.add(egui::Label::new(msg.as_str()).wrap());
                if theme::ask_buttons(ui, &[(t("common.ok"), theme::Btn::Primary)]).is_some() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    open = false;
                }
            });
            if !open {
                self.win.error = None;
            }
        }
        if let Some(id) = self.win.confirm_close_editor {
            let name = self.tabs.iter().find(|t| t.id == id).map(|t| t.label()).unwrap_or_default();
            let mut done = false;
            if crate::theme::escape(ctx) {
                done = true;
            }
            crate::theme::modal(egui::Id::new("confirm_close_editor")).show(ctx, |ui| {
                ui.set_width(440.0);
                theme::ask_header(ui, "💾", theme::pal().warn, t("ui.unsaved.title"), &name);
                ui.add(egui::Label::new(tf("ui.unsaved.text", &[("name", &name)])).wrap());
                match theme::ask_buttons(ui, &[(t("ui.unsaved.discard"), theme::Btn::Danger), (t("common.cancel"), theme::Btn::Plain), (t("ui.unsaved.save_close"), theme::Btn::Primary)]) {
                    Some(2) => {
                        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                            if let TabKind::Editor(e) = &mut t.kind {
                                e.save();
                            }
                        }
                        self.actions.push(Action::ForceClose(id));
                        done = true;
                    }
                    Some(0) => {
                        self.actions.push(Action::ForceClose(id));
                        done = true;
                    }
                    Some(_) => done = true,
                    None => {}
                }
            });
            if done {
                self.win.confirm_close_editor = None;
            }
        }
        if let Some(at) = self.win.delete_sessions.clone() {
            let names: Vec<String> = at.iter().filter_map(|&i| self.store.sessions.get(i)).map(|s| s.display_name()).collect();
            let (shown, more) = crate::marks::names_for_question(&names, 5);
            let mut done = crate::theme::escape(ctx) || names.is_empty();
            crate::theme::modal(egui::Id::new("confirm_delete_sessions")).show(ctx, |ui| {
                ui.set_width(440.0);
                let title = if names.len() == 1 { t("ui.sessions.delete_one_title").to_string() } else { tf("ui.sessions.delete_title", &[("n", &names.len())]) };
                theme::ask_header(ui, "🗑", theme::pal().danger, &title, t("ui.sessions.delete_note"));
                theme::ask_box(ui, |ui| {
                    for n in &shown {
                        ui.label(format!("•  {n}"));
                    }
                    if more > 0 {
                        ui.label(RichText::new(tf("ui.sessions.delete_more", &[("n", &more)])).weak());
                    }
                });
                match theme::ask_buttons(ui, &[(t("common.cancel"), theme::Btn::Plain), (t("common.delete"), theme::Btn::Danger)]) {
                    Some(1) => {
                        self.actions.push(Action::DeleteSessions(at.clone()));
                        done = true;
                    }
                    Some(_) => done = true,
                    None => {}
                }
            });
            if done {
                self.win.delete_sessions = None;
            }
        }
        if let Some(id) = self.win.confirm_close_files {
            let name = self.tabs.iter().find(|t| t.id == id).map(|t| t.label()).unwrap_or_default();
            let n = self.tabs.iter().find(|t| t.id == id).and_then(|t| t.file_tab()).map(|f| f.pending()).unwrap_or(0);
            let mut done = crate::theme::escape(ctx);
            crate::theme::modal(egui::Id::new("confirm_close_files")).show(ctx, |ui| {
                ui.set_width(440.0);
                theme::ask_header(ui, "⚠", theme::pal().warn, t("ftp.close.title"), &name);
                ui.add(egui::Label::new(tf("ftp.close.text", &[("name", &name), ("n", &n)])).wrap());
                match theme::ask_buttons(ui, &[(t("common.cancel"), theme::Btn::Plain), (t("ftp.close.confirm"), theme::Btn::Danger)]) {
                    Some(1) => {
                        self.actions.push(Action::ForceClose(id));
                        done = true;
                    }
                    Some(_) => done = true,
                    None => {}
                }
            });
            if done {
                self.win.confirm_close_files = None;
            }
        }
        if self.win.confirm_reset {
            let mut done = crate::theme::escape(ctx);
            crate::theme::modal(egui::Id::new("confirm_reset")).show(ctx, |ui| {
                ui.set_width(440.0);
                // asked twice: the first yes only leads to the second question
                let sure = self.win.confirm_reset_sure;
                theme::ask_header(ui, "⚠", if sure { theme::pal().danger } else { theme::pal().warn }, t("ui.menu.reset_config"), if sure { t("ui.reset.sub2") } else { t("ui.reset.sub") });
                ui.add(egui::Label::new(if sure { t("ui.reset.text2") } else { t("ui.reset.text") }).wrap());
                match theme::ask_buttons(ui, &[(t("common.cancel"), theme::Btn::Plain), (if sure { t("ui.reset.confirm2") } else { t("ui.reset.confirm") }, theme::Btn::Danger)]) {
                    Some(1) if !sure => self.win.confirm_reset_sure = true,
                    Some(1) => {
                        self.store.settings = Default::default();
                        // what the settings switch on outside themselves follows at once
                        crate::i18n::apply_setting(&self.store.settings.language);
                        crate::debuglog::set_enabled(self.store.settings.debug_log);
                        self.dirty = true;
                        done = true;
                    }
                    Some(_) => done = true,
                    None => {}
                }
            });
            if done {
                self.win.confirm_reset = false;
                self.win.confirm_reset_sure = false;
            }
        }
        if self.win.confirm_exit {
            if crate::theme::escape(ctx) {
                self.win.confirm_exit = false;
            }
            let restorable = self.tabs.iter().filter(|t| t.session.as_ref().is_some_and(crate::app::reopens)).count();
            let ask_reopen = self.store.settings.reopen_sessions == "ask" && restorable > 0;
            let dont_ask_id = egui::Id::new("exit_dont_ask");
            crate::theme::modal(egui::Id::new("confirm_exit")).show(ctx, |ui| {
                ui.set_width(420.0);
                let n = self.tabs.len() - 1;
                let busy = self.files_busy();
                let color = if busy > 0 { theme::pal().warn } else { theme::pal().accent };
                if ask_reopen {
                    theme::ask_header(ui, "✖", color, t("ui.exit"), &tf("ui.exit.reopen_head", &[("n", &restorable)]));
                    ui.add(egui::Label::new(t("ui.exit.reopen_text")).wrap());
                } else {
                    theme::ask_header(ui, "✖", color, t("ui.exit"), &tf("ui.exit.text", &[("n", &n)]));
                }
                if busy > 0 {
                    theme::ask_box(ui, |ui| {
                        ui.colored_label(theme::pal().warn, tf("ftp.exit.busy", &[("n", &busy)]));
                    });
                }
                if ask_reopen {
                    let mut dont_ask = ui.data(|d| d.get_temp::<bool>(dont_ask_id)).unwrap_or(false);
                    ui.add_space(4.0);
                    if ui.checkbox(&mut dont_ask, t("ui.exit.dont_ask")).changed() {
                        ui.data_mut(|d| d.insert_temp(dont_ask_id, dont_ask));
                    }
                    let answer = match theme::ask_buttons(ui, &[(t("common.cancel"), theme::Btn::Plain), (t("ui.exit.no"), theme::Btn::Plain), (t("ui.exit.yes"), theme::Btn::Primary)]) {
                        Some(0) => {
                            self.win.confirm_exit = false;
                            None
                        }
                        Some(b) => Some(b == 2),
                        None if ui.input(|i| i.key_pressed(egui::Key::Enter)) => Some(true),
                        None => None,
                    };
                    if let Some(yes) = answer {
                        if dont_ask {
                            self.store.settings.reopen_sessions = if yes { "always" } else { "never" }.into();
                            self.dirty = true;
                        }
                        self.exit_reopen = Some(yes);
                        self.win.confirm_exit = false;
                        self.actions.push(Action::Exit);
                    }
                } else {
                    match theme::ask_buttons(ui, &[(t("common.cancel"), theme::Btn::Plain), (t("ui.exit"), theme::Btn::Primary)]) {
                        Some(1) => {
                            self.win.confirm_exit = false;
                            self.actions.push(Action::Exit);
                        }
                        Some(_) => self.win.confirm_exit = false,
                        None => {}
                    }
                }
            });
        }
        // Multi-line paste confirmation.
        let a = self.active;
        if let Some(t) = self.tabs.get_mut(a).and_then(|t| t.term()) {
            if let Some(text) = t.pending_paste.clone() {
                let mut done: Option<bool> = None;
                if crate::theme::escape(ctx) {
                    done = Some(false);
                }
                crate::theme::modal(egui::Id::new("paste_warn")).show(ctx, |ui| {
                    ui.set_width(480.0);
                    theme::ask_header(ui, "📋", theme::pal().warn, crate::i18n::t("ui.paste"), &tf("ui.paste.text", &[("n", &text.lines().count())]));
                    theme::ask_box(ui, |ui| {
                        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| ui.monospace(&text));
                    });
                    match theme::ask_buttons(ui, &[(crate::i18n::t("common.cancel"), theme::Btn::Plain), (crate::i18n::t("ui.paste"), theme::Btn::Primary)]) {
                        Some(1) => done = Some(true),
                        Some(_) => done = Some(false),
                        None => {}
                    }
                });
                if let Some(ok) = done {
                    t.pending_paste = None;
                    if ok {
                        t.paste(&text);
                    }
                }
            }
        }
        if let Some((id, mut name)) = self.win.rename_tab.clone() {
            let mut keep = true;
            if crate::theme::escape(ctx) {
                keep = false;
            }
            crate::theme::modal(egui::Id::new("rename_tab")).show(ctx, |ui| {
                ui.set_width(400.0);
                theme::ask_header(ui, "✏", theme::pal().accent, t("ui.tab.rename"), "");
                theme::ask_field(ui, &mut name);
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                match theme::ask_buttons(ui, &[(t("common.cancel"), theme::Btn::Plain), (t("common.ok"), theme::Btn::Primary)]) {
                    Some(0) => keep = false,
                    Some(_) => {
                        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                            t.custom_title = Some(name.clone());
                        }
                        keep = false;
                    }
                    None if enter => {
                        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                            t.custom_title = Some(name.clone());
                        }
                        keep = false;
                    }
                    None => {}
                }
            });
            self.win.rename_tab = if keep { Some((id, name)) } else { None };
        }
        if let Some((id, mut c)) = self.win.tab_color {
            let mut keep = true;
            if crate::theme::escape(ctx) {
                keep = false;
            }
            crate::theme::modal(egui::Id::new("tab_color")).show(ctx, |ui| {
                ui.set_width(380.0);
                theme::ask_header(ui, "🎨", theme::pal().accent, t("ui.tab.color"), "");
                ui.color_edit_button_srgba(&mut c);
                match theme::ask_buttons(ui, &[(t("ui.no_color"), theme::Btn::Plain), (t("common.ok"), theme::Btn::Primary)]) {
                    Some(1) => {
                        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                            t.color = Some(c);
                        }
                        keep = false;
                    }
                    Some(_) => {
                        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                            t.color = None;
                        }
                        keep = false;
                    }
                    None => {}
                }
            });
            self.win.tab_color = if keep { Some((id, c)) } else { None };
        }
        if let Some((folder, mut c)) = self.win.folder_color.clone() {
            let mut keep = true;
            if crate::theme::escape(ctx) {
                keep = false;
            }
            crate::theme::modal(egui::Id::new("folder_color")).show(ctx, |ui| {
                ui.set_width(400.0);
                theme::ask_header(ui, "🎨", theme::pal().accent, t("ui.folder.color_title"), &folder);
                ui.color_edit_button_srgba(&mut c);
                match theme::ask_buttons(ui, &[(t("ui.no_color"), theme::Btn::Plain), (t("common.cancel"), theme::Btn::Plain), (t("common.ok"), theme::Btn::Primary)]) {
                    Some(2) => {
                        self.store.folder_colors.insert(folder.clone(), [c.r(), c.g(), c.b()]);
                        self.dirty = true;
                        keep = false;
                    }
                    Some(0) => {
                        self.store.folder_colors.remove(&folder);
                        self.dirty = true;
                        keep = false;
                    }
                    Some(_) => keep = false,
                    None => {}
                }
            });
            self.win.folder_color = if keep { Some((folder, c)) } else { None };
        }
        if let Some((mut parent, mut name)) = self.win.new_folder.clone() {
            let folders = crate::connui::folder_choices(&self.store);
            let mut keep = true;
            if crate::theme::escape(ctx) {
                keep = false;
            }
            crate::theme::modal(egui::Id::new("new_folder")).show(ctx, |ui| {
                ui.set_width(400.0);
                theme::ask_header(ui, "📁", theme::pal().accent, t("ui.new_folder"), t("ui.folder.name"));
                theme::ask_field(ui, &mut name);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(t("ui.folder.parent"));
                    let shown = if parent.is_empty() { t("ui.folder.no_parent").to_string() } else { parent.clone() };
                    egui::ComboBox::from_id_salt("new_folder_parent").selected_text(shown).width(ui.available_width() - 8.0).show_ui(ui, |ui| {
                        ui.selectable_value(&mut parent, String::new(), t("ui.folder.no_parent"));
                        for f in &folders {
                            ui.selectable_value(&mut parent, f.clone(), f);
                        }
                    });
                });
                ui.add_space(4.0);
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                let ok = match theme::ask_buttons(ui, &[(t("common.cancel"), theme::Btn::Plain), (t("common.ok"), theme::Btn::Primary)]) {
                    Some(0) => {
                        keep = false;
                        false
                    }
                    Some(_) => true,
                    None => enter,
                };
                if ok && !name.trim().is_empty() {
                    if let Some(f) = crate::connui::new_folder(&format!("{parent}/{name}"), &folders) {
                        self.store.folders.push(f);
                        self.dirty = true;
                    }
                    keep = false;
                }
            });
            self.win.new_folder = if keep { Some((parent, name)) } else { None };
        }
        if let Some(mut name) = self.win.macro_name.clone() {
            let mut keep = true;
            crate::theme::modal(egui::Id::new("macro_name")).show(ctx, |ui| {
                ui.set_width(400.0);
                theme::ask_header(ui, "▶", theme::pal().accent, t("ui.macros.save_title"), t("ui.macros.name"));
                theme::ask_field(ui, &mut name);
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if theme::ask_buttons(ui, &[(t("common.ok"), theme::Btn::Primary)]).is_some() || enter {
                    if let Some(m) = self.store.macros.last_mut() {
                        m.name = name.clone();
                    }
                    self.dirty = true;
                    keep = false;
                }
            });
            self.win.macro_name = if keep { Some(name) } else { None };
        }
        if self.win.find {
            let mut open = true;
            egui::Window::new(t("ui.find")).id(egui::Id::new("Find in terminal")).open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                let r = ui.text_edit_singleline(&mut self.find_text);
                ui.checkbox(&mut self.find_case, t("ui.find.case"));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    let text = self.find_text.clone();
                    let case = self.find_case;
                    if ui.button(t("ui.find.prev")).clicked() {
                        if let Some(t) = self.active_term() {
                            if !t.find(&text, case, true) {
                                t.search_hit = None;
                            }
                        }
                    }
                    if ui.button(t("ui.find.next")).clicked() || enter {
                        if let Some(t) = self.active_term() {
                            if !t.find(&text, case, false) {
                                t.search_hit = None;
                            }
                        }
                    }
                });
            });
            if !open {
                self.win.find = false;
                if let Some(t) = self.active_term() {
                    t.search_hit = None;
                }
            }
        }
        if self.win.about {
            let mut open = true;
            egui::Window::new(t("ui.about")).id(egui::Id::new("About")).open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.heading(t("app.name"));
                ui.label(tf("ui.about.version", &[("version", &env!("CARGO_PKG_VERSION"))]));
                ui.label(t("ui.about.text"));
            });
            self.win.about = open;
        }
        if self.win.shortcuts {
            let mut open = true;
            egui::Window::new(t("ui.shortcuts")).id(egui::Id::new("Keyboard shortcuts")).open(&mut open).collapsible(false).show(ctx, |ui| {
                egui::Grid::new("keys").striped(true).show(ui, |ui| {
                    for (k, what) in [
                        ("Ctrl+Shift+T", t("ui.keys.new_tab")),
                        ("Ctrl+Shift+W", t("ui.menu.close_tab")),
                        ("Ctrl+Tab / Ctrl+Shift+Tab", t("ui.keys.next_prev")),
                        ("Ctrl+Shift+N", t("ui.new_session")),
                        ("Ctrl+Shift+D", t("ui.menu.duplicate_tab")),
                        ("Ctrl+Shift+F", t("ui.find")),
                        ("Ctrl+Shift+C", t("ui.keys.copy")),
                        ("Ctrl+V / Shift+Insert", t("ui.paste")),
                        (t("ui.keys.zoom_keys"), t("ui.keys.zoom")),
                        ("Shift+PageUp / PageDown", t("ui.keys.scroll")),
                        ("F11", t("ui.keys.fullscreen")),
                        (t("ui.keys.select"), t("ui.keys.select_what")),
                        (t("ui.keys.right"), t("ui.keys.right_what")),
                        (t("ui.keys.middle"), t("ui.keys.middle_what")),
                    ] {
                        ui.monospace(k);
                        ui.label(what);
                        ui.end_row();
                    }
                });
            });
            self.win.shortcuts = open;
        }
        self.settings_window(ctx);
        self.tunnels_window(ctx);
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.win.settings {
            return;
        }
        use crate::settingsui::{AREAS, group, nav_item};
        let mut open = true;
        let before = format!("{:?}", self.store.settings);
        let page_id = egui::Id::new("settings_page");
        let query_id = egui::Id::new("settings_query");
        let mut page = ctx.data(|d| d.get_temp::<u8>(page_id)).unwrap_or(0).min(crate::settingsui::RESET_AREA);
        let mut query = ctx.data(|d| d.get_temp::<String>(query_id)).unwrap_or_default();
        let mut backup_now = false;
        let mut ai_key_save = false;
        let p = theme::pal();
        let screen = ctx.content_rect();
        let size = Vec2::new(880.0_f32.min(screen.width() - 40.0), 580.0_f32.min(screen.height() - 80.0));
        egui::Window::new(t("ui.settings.title"))
            .id(egui::Id::new("Configuration"))
            .collapsible(false)
            .resizable(false)
            .title_bar(false)
            .fixed_size(size)
            .frame(egui::Frame::window(&ctx.global_style()).inner_margin(0))
            .show(ctx, |ui| {
            ui.set_min_size(size);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            // the head: sign and name on the left, the cross on the right, a line below
            let head = 48.0;
            let (bar, _) = ui.allocate_exact_size(Vec2::new(size.x, head), egui::Sense::hover());
            let top = egui::CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 };
            ui.painter().rect_filled(bar, top, theme::tint(p.panel, Color32::BLACK, 0.18));
            ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, egui::Stroke::new(1.0, p.border.gamma_multiply(0.7)));
            ui.painter().text(egui::pos2(bar.left() + 30.0, bar.center().y), egui::Align2::CENTER_CENTER, "⚙", egui::FontId::proportional(18.0), p.accent);
            ui.painter().text(egui::pos2(bar.left() + 48.0, bar.center().y), egui::Align2::LEFT_CENTER, t("ui.settings.title"), egui::FontId::proportional(17.0), p.text);
            let cross = egui::Rect::from_center_size(egui::pos2(bar.right() - 26.0, bar.center().y), Vec2::splat(28.0));
            let x = ui.interact(cross, egui::Id::new("settings_close"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if x.hovered() {
                ui.painter().rect_filled(cross, 6.0, theme::tint(p.panel, p.text, 0.12));
            }
            let stroke = egui::Stroke::new(1.5, if x.hovered() { p.text } else { p.weak });
            let c = cross.center();
            ui.painter().line_segment([c + Vec2::new(-5.0, -5.0), c + Vec2::new(5.0, 5.0)], stroke);
            ui.painter().line_segment([c + Vec2::new(-5.0, 5.0), c + Vec2::new(5.0, -5.0)], stroke);
            if x.clicked() {
                open = false;
            }
            let size = Vec2::new(size.x, size.y - head);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(0.0, 6.0);
                // the side list
                egui::Frame::new().fill(theme::tint(p.panel, Color32::BLACK, 0.18)).inner_margin(egui::Margin::symmetric(10, 12)).show(ui, |ui| {
                    ui.set_width(196.0);
                    ui.set_min_height(size.y - 24.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(egui::TextEdit::singleline(&mut query).hint_text(format!("🔍  {}", t("set.search"))).margin(egui::Margin::symmetric(8, 5)).desired_width(f32::INFINITY));
                        for (n, icon, name, _, heading) in AREAS {
                            if let Some(h) = heading {
                                ui.add_space(10.0);
                                ui.label(RichText::new(format!("  {}", t(h).to_uppercase())).size(10.5).color(p.weak));
                                ui.add_space(2.0);
                            }
                            if nav_item(ui, icon, t(name), page == n && query.trim().is_empty(), n == crate::settingsui::RESET_AREA) {
                                page = n;
                                query.clear();
                            }
                        }
                    });
                });
                // the chosen area, or everything the search finds
                let rest = Vec2::new(size.x - 216.0, size.y);
                ui.allocate_ui_with_layout(rest, egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::Frame::new().inner_margin(egui::Margin { left: 22, right: 6, top: 14, bottom: 10 }).show(ui, |ui| {
                    ui.set_width(rest.x - 28.0);
                    ui.set_height(rest.y - 24.0);
                    egui::ScrollArea::vertical().id_salt("settings_area").auto_shrink([false, false]).show(ui, |ui| {
                        ui.set_width(ui.available_width() - 14.0);
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let q = query.trim().to_string();
                        let q = q.as_str();
                        let st = &mut self.store.settings;
                        let grid = |id: &str| egui::Grid::new(id).num_columns(2).spacing([16.0, 10.0]).min_col_width(170.0);
                        let text = |ui: &mut egui::Ui, value: &mut String, hint: &str| {
                            ui.add(egui::TextEdit::singleline(value).hint_text(hint).margin(egui::Margin::symmetric(8, 4)).desired_width(230.0));
                        };
                        let mut found = 0;
                        for (n, _, name, sub, _) in AREAS {
                            if q.is_empty() && n != page {
                                continue;
                            }
                            if q.is_empty() {
                                ui.label(RichText::new(t(name)).size(19.0).strong().color(p.text));
                                ui.label(RichText::new(t(sub)).color(p.weak));
                            }
                            match n {
                                0 => {
                                    found += group(ui, q, t("set.g.program"), |r| {
                                        r.row(t("settings.language"), "", |ui| {
                                            let system = crate::i18n::tf("settings.language.system", &[("lang", &crate::i18n::detect_system_lang().native_name())]);
                                            let shown = match st.language.as_str() {
                                                "en" => crate::i18n::Lang::En.native_name().to_string(),
                                                "de" => crate::i18n::Lang::De.native_name().to_string(),
                                                _ => system.clone(),
                                            };
                                            egui::ComboBox::from_id_salt("language").selected_text(shown).show_ui(ui, |ui| {
                                                for (v, label) in [("system", system.clone()), ("en", crate::i18n::Lang::En.native_name().to_string()), ("de", crate::i18n::Lang::De.native_name().to_string())] {
                                                    if ui.selectable_value(&mut st.language, v.to_string(), label).changed() {
                                                        crate::i18n::apply_setting(v);
                                                    }
                                                }
                                            });
                                        });
                                        r.toggle(t("update.setting_check"), t("update.setting_hint"), &mut st.update_check);
                                        r.toggle(t("ui.settings.confirm_close"), "", &mut st.confirm_close);
                                        r.row(t("settings.reopen.label"), t("settings.reopen.hint"), |ui| {
                                            let label = |v: &str| match v {
                                                "always" => t("settings.reopen.always"),
                                                "never" => t("settings.reopen.never"),
                                                _ => t("settings.reopen.ask"),
                                            };
                                            egui::ComboBox::from_id_salt("reopen_sessions").selected_text(label(&st.reopen_sessions)).show_ui(ui, |ui| {
                                                for v in ["ask", "always", "never"] {
                                                    ui.selectable_value(&mut st.reopen_sessions, v.to_string(), label(v));
                                                }
                                            });
                                        });
                                    }) as usize;
                                    found += group(ui, q, t("set.g.local"), |r| {
                                        r.row(t("ui.settings.shell"), t("set.hint.shell"), |ui| text(ui, &mut st.shell, "<$SHELL>")); // i18n-ok
                                        r.row(t("ui.settings.home_dir"), "", |ui| text(ui, &mut st.home_dir, t("ui.settings.home_dir_hint")));
                                    }) as usize;
                                }
                                1 => {
                                    found += group(ui, q, t("set.g.design"), |r| {
                                        r.row(t("ui.settings.theme"), "", |ui| {
                                            // right to left: the last one first
                                            if ui.selectable_label(st.dark, t("ui.settings.dark")).clicked() {
                                                st.dark = true;
                                            }
                                            if ui.selectable_label(!st.dark, t("ui.settings.light")).clicked() {
                                                st.dark = false;
                                            }
                                        });
                                        r.toggle(t("ui.settings.home_animation"), t("set.hint.stars"), &mut st.home_animation);
                                        r.toggle(t("ui.settings.home_quips"), t("set.hint.quips"), &mut st.home_quips);
                                    }) as usize;
                                    found += group(ui, q, t("set.g.window"), |r| {
                                        r.toggle(t("ui.settings.captions"), "", &mut st.button_captions);
                                        r.toggle(t("ui.view.show_menu"), "", &mut st.show_menu);
                                        r.toggle(t("ui.view.sidebar_right"), "", &mut st.sidebar_right);
                                        r.toggle(t("ui.view.tab_numbers"), "", &mut st.show_tab_numbers);
                                    }) as usize;
                                }
                                2 => {
                                    found += group(ui, q, t("ui.settings.font_size"), |r| {
                                        r.row(t("set.font.default"), t("set.font.hint"), |ui| crate::settingsui::font_stepper(ui, &mut st.font_size, t("set.font.reset")));
                                        let size = st.font_size;
                                        r.block(t("set.font.preview"), |ui| crate::settingsui::terminal_preview(ui, size));
                                    }) as usize;
                                    found += group(ui, q, t("set.g.input"), |r| {
                                        r.toggle(t("ui.settings.paste_right"), "", &mut st.paste_right_click);
                                        r.toggle(t("ui.settings.copy_select"), "", &mut st.copy_on_select);
                                        r.toggle(t("ui.settings.warn_paste"), "", &mut st.warn_multiline_paste);
                                        r.toggle(t("ui.settings.backspace"), "", &mut st.backspace_ctrl_h);
                                    }) as usize;
                                    found += group(ui, q, t("set.g.display"), |r| {
                                        r.row(t("ui.terminal_type"), "", |ui| {
                                            egui::ComboBox::from_id_salt("tt").selected_text(st.term_type.clone()).show_ui(ui, |ui| {
                                                for t in ["xterm", "xterm-256color", "vt100", "vt220", "linux", "screen-256color"] {
                                                    ui.selectable_value(&mut st.term_type, t.to_string(), t);
                                                }
                                            });
                                        });
                                        r.row(t("ui.cursor_type"), "", |ui| {
                                            egui::ComboBox::from_id_salt("cur").selected_text(choice_label(&st.cursor)).show_ui(ui, |ui| {
                                                for t in ["Block", "Underline", "Line"] {
                                                    ui.selectable_value(&mut st.cursor, t.to_string(), choice_label(t));
                                                }
                                            });
                                        });
                                        r.row(t("ui.settings.scrollback"), t("set.hint.scrollback"), |ui| {
                                            ui.add(egui::DragValue::new(&mut st.scrollback).range(100..=200000));
                                        });
                                    }) as usize;
                                    found += group(ui, q, t("set.g.log"), |r| {
                                        r.toggle(t("ui.settings.log_output"), "", &mut st.log_output);
                                        r.row(t("ui.settings.log_dir"), "", |ui| text(ui, &mut st.log_dir, t("ui.settings.log_dir_hint")));
                                    }) as usize;
                                }
                                3 => {
                                    found += group(ui, q, "SSH", |r| { // i18n-ok
                                        r.toggle(t("ui.settings.keepalive"), "", &mut st.ssh_keepalive);
                                        r.toggle(t("ui.settings.monitoring"), "", &mut st.remote_monitoring);
                                        r.row(t("ui.settings.login"), t("set.hint.login"), |ui| text(ui, &mut st.default_login, t("ui.settings.login_hint")));
                                        r.row(t("ftp.view.default"), t("ftp.view.default_note"), |ui| {
                                            ui.radio_value(&mut st.ssh_default_view, "both".to_string(), t("ftp.view.both"));
                                            ui.radio_value(&mut st.ssh_default_view, "terminal".to_string(), t("ftp.view.terminal"));
                                        });
                                    }) as usize;
                                    found += group(ui, q, t("ftp.set.page"), |r| {
                                        r.block(t("ftp.set.page"), |ui| crate::ftp::forms::settings_page(ui, st));
                                    }) as usize;
                                }
                                4 => {
                                    found += group(ui, q, t("ui.passwords"), |r| {
                                        r.row(t("pw.manager.save_sessions"), "", |ui| {
                                            for (o, label) in [("Ask", t("pw.manager.ask")), ("Never", t("pw.manager.never")), ("Always", t("pw.manager.always"))] {
                                                ui.radio_value(&mut st.save_passwords, o.to_string(), label);
                                            }
                                        });
                                        r.row(t("pw.manager.prompt"), "", |ui| {
                                            ui.radio_value(&mut st.master_prompt, "needed".to_string(), t("pw.manager.prompt_needed")); // i18n-ok: stored setting value
                                            ui.radio_value(&mut st.master_prompt, "startup".to_string(), t("pw.manager.prompt_startup")); // i18n-ok: stored setting value
                                        });
                                        r.row(t("ui.settings.passwords"), t("set.hint.manager"), |ui| {
                                            if ui.button(t("set.open")).clicked() {
                                                self.win.passwords = true;
                                            }
                                        });
                                    }) as usize;
                                    found += group(ui, q, t("ui.backup.section"), |r| {
                                        r.toggle(t("ui.backup.on_exit"), t("ui.backup.note"), &mut st.backup_on_exit);
                                        r.row(t("ui.backup.folder"), "", |ui| {
                                            if ui.button("📁").on_hover_text(t("ui.backup.choose")).clicked() {
                                                if let Some(d) = rfd::FileDialog::new().set_title(t("ui.backup.folder")).pick_folder() {
                                                    st.backup_dir = d.display().to_string();
                                                }
                                            }
                                            ui.add(egui::TextEdit::singleline(&mut st.backup_dir).hint_text(crate::backup::default_dir().display().to_string()).margin(egui::Margin::symmetric(8, 4)).desired_width(200.0));
                                        });
                                        r.row(t("ui.backup.keep"), "", |ui| {
                                            ui.label(t("ui.backup.keep_unit"));
                                            ui.add(egui::DragValue::new(&mut st.backup_keep).range(1..=500));
                                        });
                                        r.row("", "", |ui| {
                                            if theme::primary(ui, t("ui.backup.now")).clicked() {
                                                backup_now = true;
                                            }
                                            if ui.button(t("ui.backup.open")).clicked() {
                                                let d = crate::backup::dir_for(&st.backup_dir);
                                                let _ = std::fs::create_dir_all(&d);
                                                let _ = crate::session::open_with_desktop(&d.display().to_string());
                                            }
                                        });
                                    }) as usize;
                                }
                                crate::settingsui::RESET_AREA => {
                                    found += group(ui, q, t("set.area.reset"), |r| {
                                        r.block(t("set.reset.resets"), |ui| {
                                            // a heading with a sign, then one line per point
                                            let list = |ui: &mut egui::Ui, sign: &str, color: Color32, title: &str, points: &str| {
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new(sign).size(16.0).color(color));
                                                    ui.label(RichText::new(title).size(15.5).strong().color(color));
                                                });
                                                ui.add_space(2.0);
                                                for point in points.split('|') {
                                                    ui.horizontal_top(|ui| {
                                                        ui.add_space(8.0);
                                                        ui.label(RichText::new("•").color(p.weak));
                                                        ui.add(egui::Label::new(point).wrap());
                                                    });
                                                }
                                            };
                                            ui.add_space(4.0);
                                            list(ui, "↺", p.danger, t("set.reset.resets_title"), t("set.reset.resets"));
                                            ui.add_space(12.0);
                                            list(ui, "✔", p.ok, t("set.reset.keeps_title"), t("set.reset.keeps"));
                                            ui.add_space(6.0);
                                        });
                                        r.block(t("ui.menu.reset_config"), |ui| {
                                            ui.add_space(2.0);
                                            if ui.add(egui::Button::new(RichText::new(format!("⚠ {}…", t("ui.menu.reset_config"))).color(Color32::WHITE)).fill(p.danger).min_size(Vec2::new(0.0, 30.0))).clicked() {
                                                self.win.confirm_reset = true;
                                                self.win.confirm_reset_sure = false;
                                            }
                                            ui.label(RichText::new(t("set.reset.twice")).small().color(p.weak));
                                        });
                                    }) as usize;
                                }
                                6 => {
                                    let choices = crate::teamui::own_folders(&self.store.sessions, &self.store.folders, &self.store.team);
                                    found += crate::teamui::settings(ui, q, &mut self.team_ui, &self.store.team, &choices, self.vault.is_some());
                                }
                                _ => {
                                    found += group(ui, q, t("ui.ai.section"), |r| {
                                        r.block(t("ui.ai.section"), |ui| {
                                            ui.label(RichText::new(t("ui.ai.quick")).small().weak());
                                            ui.horizontal_wrapped(|ui| {
                                                if ui.button("OpenAI").clicked() { // i18n-ok
                                                    st.ai_provider = "openai".into();
                                                    st.ai_base_url = "https://api.openai.com/v1".into();
                                                    st.ai_model = "gpt-4o-mini".into();
                                                }
                                                if ui.button("Claude (Anthropic API)").clicked() { // i18n-ok
                                                    st.ai_provider = "anthropic".into();
                                                    st.ai_base_url = "https://api.anthropic.com/v1".into();
                                                    st.ai_model = "claude-sonnet-5-5".into();
                                                }
                                                if ui.button("Claude Code (CLI)").clicked() { // i18n-ok
                                                    st.ai_provider = "claude_cli".into();
                                                    st.ai_model = String::new();
                                                }
                                                if ui.button(t("ui.ai.local")).clicked() {
                                                    st.ai_provider = "openai".into();
                                                    st.ai_base_url = "http://localhost:8080/v1".into();
                                                    st.ai_model = "local".into();
                                                }
                                                if ui.button("Ollama").clicked() { // i18n-ok
                                                    st.ai_provider = "openai".into();
                                                    st.ai_base_url = "http://localhost:11434/v1".into();
                                                    st.ai_model = "llama3.1".into();
                                                }
                                            });
                                            ui.add_space(6.0);
                                            grid("ai").show(ui, |ui| {
                                                ui.label(t("ui.service"));
                                                egui::ComboBox::from_id_salt("aiprov")
                                                    .selected_text(match st.ai_provider.as_str() {
                                                        "anthropic" => "Claude (Anthropic API)",
                                                        "claude_cli" => t("ui.ai.claude_cli"),
                                                        _ => t("ui.ai.openai_compat"),
                                                    })
                                                    .show_ui(ui, |ui| {
                                                        ui.selectable_value(&mut st.ai_provider, "openai".to_string(), t("ui.ai.openai_compat"));
                                                        ui.selectable_value(&mut st.ai_provider, "anthropic".to_string(), "Claude (Anthropic API)");
                                                        ui.selectable_value(&mut st.ai_provider, "claude_cli".to_string(), t("ui.ai.claude_cli"));
                                                    });
                                                ui.end_row();
                                                if st.ai_provider == "claude_cli" {
                                                    ui.label(t("ui.ai.claude_cmd"));
                                                    ui.add(egui::TextEdit::singleline(&mut st.ai_claude_cmd).hint_text("claude").margin(egui::Margin::symmetric(8, 4))); // i18n-ok
                                                    ui.end_row();
                                                } else {
                                                    ui.label(t("ui.ai.address"));
                                                    ui.add(egui::TextEdit::singleline(&mut st.ai_base_url).hint_text("https://api.openai.com/v1").margin(egui::Margin::symmetric(8, 4))); // i18n-ok
                                                    ui.end_row();
                                                    ui.label(t("ui.ai.key"));
                                                    ui.horizontal(|ui| {
                                                        ui.add(egui::TextEdit::singleline(&mut self.ai_key).password(true).hint_text(if st.ai_provider == "anthropic" { t("ui.ai.key_hint_anthropic") } else { t("ui.ai.key_hint_openai") }).margin(egui::Margin::symmetric(8, 4)).desired_width(200.0));
                                                        if self.vault.is_some() && !self.ai_key.is_empty() && ui.button(t("ui.ai.save_vault")).on_hover_text(t("ui.ai.save_vault_tip")).clicked() {
                                                            ai_key_save = true;
                                                        }
                                                    });
                                                    ui.end_row();
                                                }
                                                ui.label(t("ui.ai.model"));
                                                ui.add(egui::TextEdit::singleline(&mut st.ai_model).hint_text(if st.ai_provider == "claude_cli" { t("ui.ai.model_hint_cli") } else { t("ui.ai.model_hint") }).margin(egui::Margin::symmetric(8, 4)));
                                                ui.end_row();
                                                ui.label(t("ui.ai.lines"));
                                                ui.add(egui::DragValue::new(&mut st.ai_context_lines).range(0..=2000));
                                                ui.end_row();
                                                ui.label(t("ui.ai.steps"));
                                                ui.add(egui::DragValue::new(&mut st.ai_max_steps).range(1..=50));
                                                ui.end_row();
                                            });
                                            ui.add_space(4.0);
                                            ui.add_space(6.0);
                                            ui.label(RichText::new(t("ui.ai.privacy")).small().weak());
                                        });
                                    }) as usize;
                                    found += group(ui, q, t("agents.page"), |r| {
                                        r.block(t("agents.page"), |ui| {
                                            let env = crate::agentui::Env { sessions: &self.store.sessions, vault: self.vault.as_ref(), vault_exists: crate::vault::exists(), default_login: &st.default_login };
                                            crate::agentui::page(ui, &mut self.agents_ui, &env);
                                        });
                                    }) as usize;
                                    found += group(ui, q, t("ui.remote.section"), |r| {
                                        r.block(t("ui.remote.section"), |ui| {
                                            ui.add(egui::Label::new(RichText::new(t("ui.remote.note")).small().weak()).wrap());
                                            ui.add_space(6.0);
                                            ui.horizontal_wrapped(|ui| {
                                                for (v, label, tip) in [("off", t("ui.remote.off"), t("ui.remote.off_tip")), ("ask", t("ui.remote.ask"), t("ui.remote.ask_tip")), ("allow", t("ui.remote.allow"), t("ui.remote.allow_tip"))] {
                                                    if ui.radio(st.remote_mode == v, label).on_hover_text(tip).clicked() {
                                                        st.remote_mode = v.to_string();
                                                    }
                                                }
                                            });
                                            ui.add_space(4.0);
                                            match &self.remote.server {
                                                Some(s) => ui.label(RichText::new(tf("ui.remote.listening", &[("port", &s.port)])).small().color(theme::pal().ok)),
                                                None if !self.remote.error.is_empty() => ui.label(RichText::new(tf("ui.remote.start_failed", &[("error", &self.remote.error)])).small().color(theme::pal().danger)),
                                                None => ui.label(RichText::new(t("ui.remote.state_off")).small().weak()),
                                            };
                                            ui.add_space(8.0);
                                            let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "osulzer-connect".into());
                                            let mcp = format!("claude mcp add osulzer-connect -- \"{exe}\" mcp");
                                            let ctl = format!("\"{exe}\" ctl tabs");
                                            theme::section(ui, "Claude Code (MCP)"); // i18n-ok
                                            ui.horizontal(|ui| {
                                                ui.add(egui::Label::new(RichText::new(&mcp).monospace().size(11.5)).wrap());
                                                if ui.small_button("📋").on_hover_text(t("ui.copy")).clicked() {
                                                    ui.ctx().copy_text(mcp.clone());
                                                }
                                            });
                                            ui.add(egui::Label::new(RichText::new(t("ui.remote.mcp_tools")).small().weak()).wrap());
                                            ui.add_space(6.0);
                                            theme::section(ui, t("ui.remote.cli"));
                                            ui.horizontal(|ui| {
                                                ui.add(egui::Label::new(RichText::new(&ctl).monospace().size(11.5)).wrap());
                                                if ui.small_button("📋").on_hover_text(t("ui.copy")).clicked() {
                                                    ui.ctx().copy_text(ctl.clone());
                                                }
                                            });
                                            ui.add(egui::Label::new(RichText::new(t("ui.remote.cli_more")).small().weak()).wrap());
                                        });
                                    }) as usize;
                                }
                            }
                        }
                        if found == 0 && !q.is_empty() {
                            ui.add_space(20.0);
                            ui.label(RichText::new(t("set.none")).color(p.weak));
                        }
                        ui.add_space(10.0);
                    });
                });
                });
            });
        });
        ctx.data_mut(|d| d.insert_temp(query_id, query));
        ctx.data_mut(|d| d.insert_temp(page_id, page));
        if ai_key_save {
            if let Some(v) = self.vault.as_mut() {
                v.data.credentials.retain(|c| c.name != "AI API key");
                v.data.credentials.push(crate::vault::Credential { name: "AI API key".into(), user: self.store.settings.ai_provider.clone(), password: self.ai_key.clone() });
                self.win.error = Some(match v.save() {
                    Ok(()) => t("ui.ai.key_saved").into(),
                    Err(e) => tf("ui.ai.key_save_failed", &[("error", &e)]),
                });
            }
        }
        if backup_now {
            let dir = crate::backup::dir_for(&self.store.settings.backup_dir);
            self.win.error = Some(match crate::backup::backup(&self.store, &dir, self.store.settings.backup_keep) {
                Ok(p) => tf("ui.backup.done", &[("path", &p.display())]),
                Err(e) => tf("ui.backup.failed", &[("error", &e)]),
            });
        }
        if before != format!("{:?}", self.store.settings) {
            self.dirty = true;
        }
        self.win.settings = open;
    }

    fn tunnels_window(&mut self, ctx: &egui::Context) {
        if self.win.tunnels {
            let mut open = true;
            egui::Window::new(t("ui.tunnels.title")).id(egui::Id::new("SSH tunnels (port forwarding)")).collapsible(false).open(&mut open).default_width(720.0).show(ctx, |ui| {
                ui.label(t("ui.tunnels.note"));
                ui.separator();
                let n = self.store.tunnels.len();
                let mut delete: Option<usize> = None;
                egui::Grid::new("tunnels").striped(true).num_columns(7).show(ui, |ui| {
                    for h in [t("ui.tunnels.name"), t("ui.tunnels.type"), t("ui.tunnels.port"), t("ui.tunnels.server"), t("ui.tunnels.dest"), t("ui.tunnels.status"), ""] {
                        ui.strong(h);
                    }
                    ui.end_row();
                    for i in 0..n {
                        let t = self.store.tunnels[i].clone();
                        let (running, status) = self.tunnel_status(i);
                        ui.label(&t.name);
                        ui.label(match t.kind {
                            TunnelKind::Local => crate::i18n::t("ui.tunnels.local"),
                            TunnelKind::Remote => crate::i18n::t("ui.tunnels.remote"),
                            TunnelKind::Dynamic => crate::i18n::t("ui.tunnels.dynamic"),
                        });
                        ui.label(t.listen_port.to_string());
                        ui.label(format!("{}{}:{}", if t.ssh_user.is_empty() { String::new() } else { format!("{}@", t.ssh_user) }, t.ssh_host, t.ssh_port));
                        ui.label(if t.kind == TunnelKind::Dynamic { "-".to_string() } else { format!("{}:{}", t.dest_host, t.dest_port) });
                        ui.label(RichText::new(status).color(if running { Color32::from_rgb(20, 150, 60) } else { ui.visuals().weak_text_color() }));
                        ui.horizontal(|ui| {
                            if running {
                                if ui.button(crate::i18n::t("ui.stop")).clicked() {
                                    self.actions.push(Action::StopTunnel(i));
                                }
                            } else {
                                if ui.button(crate::i18n::t("ui.tunnels.start")).clicked() {
                                    self.tunnel_errors.remove(&i);
                                    self.actions.push(Action::StartTunnel(i));
                                }
                                if ui.button(crate::i18n::t("ui.tunnels.start_term")).clicked() {
                                    self.actions.push(Action::TunnelInTerminal(i));
                                }
                            }
                            if ui.button("✏").on_hover_text(crate::i18n::t("ui.edit")).clicked() {
                                self.tunnel_edit = Some((Some(i), t.clone()));
                            }
                            if ui.add_enabled(!running, egui::Button::new("🗑")).on_hover_text(crate::i18n::t("common.delete")).clicked() {
                                delete = Some(i);
                            }
                        });
                        ui.end_row();
                    }
                });
                if let Some(i) = delete {
                    self.store.tunnels.remove(i);
                    // what is kept per tunnel follows the tunnels that moved up
                    crate::marks::keys_after_delete(&mut self.tunnel_procs, i);
                    crate::marks::keys_after_delete(&mut self.tunnel_errors, i);
                    self.tunnel_edit = match self.tunnel_edit.take() {
                        Some((Some(n), t)) => crate::marks::index_after_delete(n, &[i]).map(|n| (Some(n), t)),
                        other => other,
                    };
                    self.dirty = true;
                }
                if ui.button(crate::i18n::t("ui.tunnels.new")).clicked() {
                    self.tunnel_edit = Some((None, Tunnel::default()));
                }
            });
            self.win.tunnels = open;
        }
        if let Some((idx, mut t)) = self.tunnel_edit.clone() {
            let mut keep = true;
            egui::Window::new(crate::i18n::t("ui.tunnel.title")).id(egui::Id::new("Edit SSH tunnel")).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut t.kind, TunnelKind::Local, crate::i18n::t("ui.tunnel.local"));
                    ui.radio_value(&mut t.kind, TunnelKind::Remote, crate::i18n::t("ui.tunnel.remote"));
                    ui.radio_value(&mut t.kind, TunnelKind::Dynamic, crate::i18n::t("ui.tunnel.dynamic"));
                });
                ui.small(match t.kind {
                    TunnelKind::Local => crate::i18n::t("ui.tunnel.local_note"),
                    TunnelKind::Remote => crate::i18n::t("ui.tunnel.remote_note"),
                    TunnelKind::Dynamic => crate::i18n::t("ui.tunnel.dynamic_note"),
                });
                egui::Grid::new("te").num_columns(2).show(ui, |ui| {
                    ui.label(crate::i18n::t("ui.tunnel.name"));
                    ui.text_edit_singleline(&mut t.name);
                    ui.end_row();
                    ui.label(if t.kind == TunnelKind::Remote { crate::i18n::t("ui.tunnel.remote_port") } else { crate::i18n::t("ui.tunnel.local_port") });
                    ui.add(egui::DragValue::new(&mut t.listen_port).range(1..=65535));
                    ui.end_row();
                    ui.label(crate::i18n::t("ui.tunnel.server"));
                    ui.text_edit_singleline(&mut t.ssh_host);
                    ui.end_row();
                    ui.label(crate::i18n::t("ui.tunnel.login"));
                    ui.text_edit_singleline(&mut t.ssh_user);
                    ui.end_row();
                    ui.label(crate::i18n::t("ui.tunnel.ssh_port"));
                    ui.add(egui::DragValue::new(&mut t.ssh_port).range(1..=65535));
                    ui.end_row();
                    if t.kind != TunnelKind::Dynamic {
                        ui.label(crate::i18n::t("ui.tunnel.dest_host"));
                        ui.text_edit_singleline(&mut t.dest_host);
                        ui.end_row();
                        ui.label(crate::i18n::t("ui.tunnel.dest_port"));
                        ui.add(egui::DragValue::new(&mut t.dest_port).range(1..=65535));
                        ui.end_row();
                    }
                });
                ui.checkbox(&mut t.autostart, crate::i18n::t("ui.tunnel.autostart"));
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::t("common.save")).clicked() && !t.ssh_host.trim().is_empty() {
                        match idx {
                            Some(i) if i < self.store.tunnels.len() => self.store.tunnels[i] = t.clone(),
                            _ => self.store.tunnels.push(t.clone()),
                        }
                        self.dirty = true;
                        keep = false;
                    }
                    if ui.button(crate::i18n::t("common.cancel")).clicked() {
                        keep = false;
                    }
                });
            });
            self.tunnel_edit = if keep { Some((idx, t)) } else { None };
        }
    }

}

/// The shown text of a stored choice (cursor type, parity, start mode ...); the stored value stays English.
pub(crate) fn choice_label(v: &str) -> String {
    match v {
        "Block" => t("ui.choice.block").into(),
        "Underline" => t("ui.choice.underline").into(),
        "Line" => t("ui.choice.line").into(),
        "Normal tab" => t("ui.choice.normal_tab").into(),
        "Detached tab" => t("ui.choice.detached_tab").into(),
        "Fit to terminal" => t("ui.choice.fit").into(),
        _ => v.to_string(),
    }
}

/// A top-level menu of the menu bar. Like on Windows: once one menu is open, moving the mouse
/// over another menu title opens that one (no extra click needed).
pub fn bar_menu<R>(ui: &mut egui::Ui, title: &str, content: impl FnOnce(&mut egui::Ui) -> R) {
    let ctx = ui.ctx().clone();
    let key = egui::Id::new("menubar_open");
    let open_now: Option<egui::Id> = ctx.data(|d| d.get_temp(key));
    let open_now = open_now.filter(|id| egui::Popup::is_id_open(&ctx, *id));
    // the word with room on both sides; under the pointer or open it sits on a rounded field
    let p = theme::pal();
    let g = ui.painter().layout_no_wrap(title.to_string(), egui::FontId::proportional(14.0), p.text);
    let (rect, r) = ui.allocate_exact_size(g.size() + Vec2::new(24.0, 10.0), egui::Sense::click());
    let id = egui::Popup::default_response_id(&r);
    // for screenshots: the first menu shown open
    if ctx.data(|d| d.get_temp::<bool>(egui::Id::new("menubar_demo"))).unwrap_or(false) {
        ctx.data_mut(|d| d.remove::<bool>(egui::Id::new("menubar_demo")));
        egui::Popup::open_id(&ctx, id);
    }
    let open = egui::Popup::is_id_open(&ctx, id);
    if open || r.hovered() {
        let fill = theme::tint(p.toolbar, p.text, if open { 0.14 } else { 0.09 });
        ui.painter().rect_filled(rect, 7.0, fill);
    }
    ui.painter().galley(rect.center() - g.size() / 2.0, g, p.text);
    if let Some(other) = open_now {
        if other != id && r.hovered() {
            egui::Popup::close_id(&ctx, other);
            egui::Popup::open_id(&ctx, id);
        }
    }
    egui::Popup::menu(&r).gap(6.0).frame(theme::menu_frame()).show(|ui| {
        theme::menu_items(ui);
        content(ui)
    });
    if egui::Popup::is_id_open(&ctx, id) {
        ctx.data_mut(|d| d.insert_temp(key, id));
    } else if open_now == Some(id) {
        ctx.data_mut(|d| d.remove::<egui::Id>(key));
    }
}

/// Preset folder colors offered in the folder menu.
const FOLDER_COLORS: [[u8; 3]; 8] = [[0x26, 0x64, 0xb4], [155, 123, 255], [61, 201, 176], [95, 210, 138], [240, 181, 74], [255, 159, 67], [255, 107, 107], [255, 122, 198]];

/// One session in the tree: colored type badge and name, with a thin line above.
/// Returns the row and where its name starts; `renaming` leaves the name out (a field is there).
fn session_row(ui: &mut egui::Ui, s: &Session, depth: usize, marked: bool, renaming: bool) -> (egui::Response, f32) {
    let p = theme::pal();
    let dark = theme::is_dark();
    let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), egui::Sense::click_and_drag());
    let painter = ui.painter();
    painter.hline(rect.x_range().shrink(1.0), rect.top(), egui::Stroke::new(1.0, p.border.gamma_multiply(0.4)));
    if marked {
        painter.rect_filled(rect.shrink(1.0), 4.0, theme::tint(p.card, p.accent, if dark { 0.30 } else { 0.18 }));
        painter.rect_filled(egui::Rect::from_min_size(rect.left_top() + Vec2::new(1.0, 5.0), Vec2::new(3.0, rect.height() - 10.0)), 1.5, p.accent);
    } else if r.hovered() {
        painter.rect_filled(rect.shrink(1.0), 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let (label, rgb) = s.badge();
    let x = rect.left() + 10.0 + depth as f32 * 12.0;
    let badge = theme::kind_badge(&painter, egui::pos2(x, rect.center().y), label, rgb);
    let mut nx = badge.right() + 9.0;
    // SSH with a file view: a small "+F" next to the kind
    if s.kind == Kind::Ssh && s.sftp_browser {
        let teal = Color32::from_rgb(61, 201, 176);
        let f = egui::Rect::from_min_size(egui::pos2(badge.right() + 3.0, badge.top()), Vec2::new(20.0, 16.0));
        painter.rect_filled(f, 4.0, theme::tint(p.card, teal, if dark { 0.18 } else { 0.16 }));
        let ft = if dark { teal } else { theme::tint(teal, Color32::BLACK, 0.45) };
        painter.text(f.center(), egui::Align2::CENTER_CENTER, "+F", egui::FontId::proportional(9.5), ft); // i18n-ok
        nx = f.right() + 9.0;
    }
    // taken over from a team: a sign at the right end
    let mut right = rect.right() - 8.0;
    if !s.team.is_empty() {
        painter.text(egui::pos2(right, rect.center().y), egui::Align2::RIGHT_CENTER, "👥", egui::FontId::proportional(12.0), p.weak);
        right -= 20.0;
    }
    if !renaming {
        let g = painter.layout_job(one_line(s.display_name(), 13.5, p.text, right - nx));
        painter.galley(egui::pos2(nx, rect.center().y - g.size().y / 2.0), g, p.text);
    }
    (r, nx)
}

/// A single line of text cut to `width` with "…".
fn one_line(text: String, size: f32, color: Color32, width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::single_section(text, egui::TextFormat { font_id: egui::FontId::proportional(size), color, ..Default::default() });
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    job
}

/// The accent line on top of the active tab, fading out towards both ends.
fn accent_glow(painter: &egui::Painter, tab: egui::Rect, accent: Color32) {
    const STEPS: usize = 24;
    let left = tab.left() + 10.0;
    let w = (tab.width() - 20.0).max(0.0) / STEPS as f32;
    let mut mesh = egui::Mesh::default();
    for k in 0..=STEPS {
        let a = (std::f32::consts::PI * k as f32 / STEPS as f32).sin().clamp(0.0, 1.0);
        let x = left + w * k as f32;
        let c = accent.gamma_multiply(a);
        mesh.colored_vertex(egui::pos2(x, tab.top()), c);
        mesh.colored_vertex(egui::pos2(x, tab.top() + 2.0), c);
        if k > 0 {
            let i = (k as u32) * 2;
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i, i + 1);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

pub fn list_item(ui: &mut egui::Ui, text: &str, selected: bool) -> egui::Response {
    let p = theme::pal();
    let w = ui.available_width();
    let (rect, r) = ui.allocate_exact_size(Vec2::new(w, 26.0), egui::Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 6.0, p.accent_soft);
    } else if r.hovered() {
        ui.painter().rect_filled(rect, 6.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let color = if selected { p.text } else { ui.visuals().text_color() };
    let clip = rect.shrink2(Vec2::new(8.0, 0.0));
    let painter = ui.painter().with_clip_rect(clip);
    // "icon  label": the icon gets its own column so labels line up.
    let (icon, label) = match text.split_once("  ") {
        Some((i, l)) if i.chars().count() <= 2 => (Some(i), l),
        _ => (None, text),
    };
    let mut x = clip.left();
    if let Some(i) = icon {
        painter.text(egui::pos2(x + 9.0, rect.center().y), egui::Align2::CENTER_CENTER, i, egui::FontId::proportional(14.0), if selected { p.accent } else { p.weak });
        x += 26.0;
    }
    let galley = ui.painter().layout_no_wrap(label.to_string(), egui::FontId::proportional(13.5), color);
    painter.galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, color);
    r
}
