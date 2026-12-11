//! Server options in the session editor and the "File transfer" page of the settings.

use crate::ftp::model::ExistsAction;
use crate::i18n::t;
use crate::session::{Kind, Session};
use eframe::egui;

const SECURITY: [&str; 4] = ["auto", "explicit", "implicit", "plain"];

fn security_label(v: &str) -> &'static str {
    match v {
        "explicit" => t("ftp.ed.security_explicit"),
        "implicit" => t("ftp.ed.security_implicit"),
        "plain" => t("ftp.ed.security_plain"),
        _ => t("ftp.ed.security_auto"),
    }
}

/// A folder path with a button for the system's folder dialog.
fn folder_field(ui: &mut egui::Ui, path: &mut String, hint: &str) {
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(path).hint_text(hint).desired_width(250.0));
        if ui.button("📁").on_hover_text(t("ftp.ed.pick_folder")).clicked() {
            if let Some(p) = rfd::FileDialog::new().pick_folder() {
                *path = p.display().to_string();
            }
        }
    });
}

/// The FTP/FTPS/SFTP part of the session editor's advanced page.
pub fn session_options(ui: &mut egui::Ui, s: &mut Session) {
    egui::Grid::new("ftp_session_opts").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
        if s.kind == Kind::Ftp {
            ui.label(t("ftp.ed.security"));
            egui::ComboBox::from_id_salt("ftp_security").width(280.0).selected_text(security_label(&s.ftp_security)).show_ui(ui, |ui| {
                for v in SECURITY {
                    ui.selectable_value(&mut s.ftp_security, v.to_string(), security_label(v));
                }
            });
            ui.end_row();
            ui.label("");
            ui.horizontal(|ui| {
                ui.checkbox(&mut s.passive, t("ui.adv.passive"));
                ui.checkbox(&mut s.anonymous, t("ftp.ed.anonymous"));
            });
            ui.end_row();
        } else {
            ui.label(t("ui.adv.key"));
            ui.add(egui::TextEdit::singleline(&mut s.private_key).desired_width(280.0));
            ui.end_row();
        }
        ui.label(t("ui.adv.remote_dir"));
        ui.add(egui::TextEdit::singleline(&mut s.remote_dir).hint_text("/").desired_width(280.0)); // i18n-ok
        ui.end_row();
        ui.label(t("ftp.ed.local_dir"));
        folder_field(ui, &mut s.local_dir, t("ftp.ed.local_dir_hint"));
        ui.end_row();
    });
    ui.add_space(4.0);
    egui::CollapsingHeader::new(t("ftp.ed.performance")).id_salt("ftp_perf").show(ui, |ui| {
        egui::Grid::new("ftp_perf_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label(t("ftp.ed.max_transfers"));
            ui.add(egui::DragValue::new(&mut s.max_transfers).range(0..=20));
            ui.end_row();
            ui.label(t("ftp.ed.max_connections"));
            ui.add(egui::DragValue::new(&mut s.max_connections).range(0..=50));
            ui.end_row();
        });
        ui.label(egui::RichText::new(t("ftp.ed.zero_means_setting")).small().weak());
        if s.kind == Kind::Ftp {
            ui.checkbox(&mut s.accept_any_cert, t("ftp.ed.accept_any_cert"));
        }
        ui.checkbox(&mut s.jobs_one_by_one, t("ftp.ed.one_by_one"));
    });
}

fn exists_combo(ui: &mut egui::Ui, id: &str, value: &mut String) {
    let current = ExistsAction::from_setting(value);
    egui::ComboBox::from_id_salt(id).width(240.0).selected_text(current.label()).show_ui(ui, |ui| {
        for a in ExistsAction::ALL {
            if ui.selectable_label(a == current, a.label()).clicked() {
                *value = a.setting().into();
            }
        }
    });
}

fn sound_label(v: &str) -> &'static str {
    match v {
        "off" | "" => t("ftp.set.sound_off"),
        "bell" => t("ftp.set.sound_bell"),
        "triad" => t("ftp.set.sound_triad"),
        "file" => t("ftp.set.sound_own"),
        _ => t("ftp.set.sound_chime"),
    }
}

/// The sound at the end of the transfers: off, one of the tones, or a file; with a button to hear it.
fn sound_setting(ui: &mut egui::Ui, st: &mut crate::store::Settings) {
    ui.horizontal(|ui| {
        ui.label(t("ftp.set.sound"));
        egui::ComboBox::from_id_salt("ftp_done_sound").width(200.0).selected_text(sound_label(&st.ftp_done_sound)).show_ui(ui, |ui| {
            for v in ["off"].into_iter().chain(crate::sound::TONES).chain(["file"]) {
                ui.selectable_value(&mut st.ftp_done_sound, v.to_string(), sound_label(v));
            }
        });
        let choice = crate::sound::choice(&st.ftp_done_sound, &st.ftp_done_sound_file);
        if choice != crate::sound::Choice::Off && ui.button(format!("▶ {}", t("ftp.set.sound_test"))).clicked() {
            crate::sound::play(choice);
        }
    });
    if st.ftp_done_sound != "file" {
        return;
    }
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut st.ftp_done_sound_file).hint_text(t("ftp.set.sound_file_hint")).desired_width(330.0));
        if ui.button(t("ftp.set.sound_pick")).clicked() {
            if let Some(p) = rfd::FileDialog::new().add_filter(t("ftp.set.sound_filter"), &crate::sound::FILE_TYPES).pick_file() {
                st.ftp_done_sound_file = p.display().to_string();
            }
        }
    });
    // whether the file plays is found out once per path, not every frame
    let file = st.ftp_done_sound_file.trim();
    if !file.is_empty() {
        let id = egui::Id::new("ftp_done_sound_check");
        let known: Option<(String, bool)> = ui.data(|d| d.get_temp(id));
        let ok = match known {
            Some((f, ok)) if f == file => ok,
            _ => {
                let ok = crate::sound::check_file(std::path::Path::new(file)).is_ok();
                ui.data_mut(|d| d.insert_temp(id, (file.to_string(), ok)));
                ok
            }
        };
        if !ok {
            ui.colored_label(crate::theme::pal().danger, t("ftp.set.sound_bad"));
        }
    }
}

/// The "File transfer" page of the settings window.
pub fn settings_page(ui: &mut egui::Ui, st: &mut crate::store::Settings) {
    crate::theme::section(ui, t("ftp.set.transfers"));
    egui::Grid::new("ftp_settings").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
        ui.label(t("ftp.set.per_tab"));
        ui.add(egui::DragValue::new(&mut st.ftp_transfers_per_tab).range(1..=20));
        ui.end_row();
        ui.label(t("ftp.set.per_server"));
        ui.add(egui::DragValue::new(&mut st.ftp_max_connections).range(0..=50)).on_hover_text(t("ftp.set.zero_unlimited"));
        ui.end_row();
        ui.label(t("ftp.set.speed_down"));
        ui.add(egui::DragValue::new(&mut st.ftp_speed_down).range(0..=1_000_000).suffix(" KiB/s")).on_hover_text(t("ftp.set.zero_unlimited")); // i18n-ok
        ui.end_row();
        ui.label(t("ftp.set.speed_up"));
        ui.add(egui::DragValue::new(&mut st.ftp_speed_up).range(0..=1_000_000).suffix(" KiB/s")).on_hover_text(t("ftp.set.zero_unlimited")); // i18n-ok
        ui.end_row();
        ui.label(t("ftp.set.exists_download"));
        exists_combo(ui, "ftp_exists_down", &mut st.ftp_exists_download);
        ui.end_row();
        ui.label(t("ftp.set.exists_upload"));
        exists_combo(ui, "ftp_exists_up", &mut st.ftp_exists_upload);
        ui.end_row();
    });
    ui.checkbox(&mut st.ftp_show_hidden, t("ftp.set.show_hidden"));
    ui.checkbox(&mut st.ftp_clear_successful, t("ftp.set.clear_successful"));
    ui.add_space(4.0);
    sound_setting(ui, st);
    ui.add_space(6.0);
    egui::CollapsingHeader::new(t("ftp.set.advanced")).id_salt("ftp_set_adv").show(ui, |ui| {
        egui::Grid::new("ftp_settings_adv").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label(t("ftp.set.timeout"));
            ui.add(egui::DragValue::new(&mut st.ftp_timeout_secs).range(1..=600).suffix(" s")); // i18n-ok
            ui.end_row();
            ui.label(t("ftp.set.reconnect_count"));
            ui.add(egui::DragValue::new(&mut st.ftp_reconnect_count).range(0..=20));
            ui.end_row();
            ui.label(t("ftp.set.reconnect_delay"));
            ui.add(egui::DragValue::new(&mut st.ftp_reconnect_delay_secs).range(0..=300).suffix(" s")); // i18n-ok
            ui.end_row();
        });
    });
}
