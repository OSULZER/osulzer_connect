//! Turns a session of OSULZER Connect into what the FTP core works with.

use crate::ftp::model::{ExistsAction, Logon, Protocol, Settings, Site, TransferMode};
use crate::session::{Kind, Session};

/// The protocol of a session's file access; an SSH session is reached by SFTP.
pub fn protocol_of(s: &Session) -> Protocol {
    match (s.kind, s.ftp_security.as_str()) {
        (Kind::Sftp | Kind::Ssh, _) => Protocol::Sftp,
        (_, "plain") => Protocol::FtpPlain,
        (_, "explicit") => Protocol::FtpsExplicit,
        (_, "implicit") => Protocol::FtpsImplicit,
        _ => Protocol::Ftp,
    }
}

/// The server as the FTP core needs it. `password` comes from the vault (never stored in the session).
pub fn site_from_session(s: &Session, password: Option<String>) -> Site {
    let protocol = protocol_of(s);
    let key_file = if protocol == Protocol::Sftp && !s.private_key.trim().is_empty() {
        crate::keys::prepared_or_original(&s.key_path())
    } else {
        String::new()
    };
    let logon = if s.anonymous && protocol != Protocol::Sftp {
        Logon::Anonymous
    } else if !key_file.is_empty() {
        Logon::KeyFile
    } else {
        Logon::Normal
    };
    Site {
        id: 0,
        name: s.name.clone(),
        protocol,
        host: s.host.trim().to_string(),
        port: s.port,
        logon,
        user: s.user.clone(),
        password: password.unwrap_or_default(),
        key_file,
        remote_dir: s.remote_dir.clone(),
        local_dir: s.local_dir.clone(),
        transfer_mode: if s.passive { TransferMode::Passive } else { TransferMode::Active },
        max_transfers: s.max_transfers,
        max_connections: s.max_connections,
        accept_any_cert: s.accept_any_cert,
        jobs_one_by_one: s.jobs_one_by_one,
    }
}

/// The SFTP connection of an SSH session (its file view): same host, port, user and key.
pub fn site_from_ssh(s: &Session, default_login: &str, password: Option<String>) -> Site {
    let mut sftp = Session { kind: Kind::Sftp, ..s.clone() };
    if sftp.user.trim().is_empty() {
        sftp.user = default_login.to_string();
    }
    site_from_session(&sftp, password)
}

/// The core's settings from OSULZER Connect's settings (fixed defaults for the rest).
pub fn core_settings(st: &crate::store::Settings) -> Settings {
    Settings {
        transfers_per_tab: st.ftp_transfers_per_tab.max(1),
        max_connections_per_server: st.ftp_max_connections,
        speed_limit_down: st.ftp_speed_down,
        speed_limit_up: st.ftp_speed_up,
        exists_download: ExistsAction::from_setting(&st.ftp_exists_download),
        exists_upload: ExistsAction::from_setting(&st.ftp_exists_upload),
        show_hidden_local: st.ftp_show_hidden,
        clear_successful: st.ftp_clear_successful,
        timeout_secs: st.ftp_timeout_secs.max(1),
        reconnect_count: st.ftp_reconnect_count,
        reconnect_delay_secs: st.ftp_reconnect_delay_secs,
        ..Settings::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ftp::model::{Logon, Protocol};

    #[test]
    fn site_from_ssh_maps_user_port_and_key() {
        let s = Session { kind: Kind::Ssh, name: "web".into(), host: " web01 ".into(), port: 0, user: String::new(), ..Default::default() };
        let site = site_from_ssh(&s, "oliver", Some("pw".into()));
        assert_eq!((site.protocol, site.effective_port(), site.user.as_str(), site.host.as_str(), site.password.as_str()), (Protocol::Sftp, 22, "oliver", "web01", "pw"));
        assert_eq!(site.logon, Logon::Normal);
        let k = Session { kind: Kind::Ssh, host: "h".into(), port: 2222, user: "root".into(), private_key: "C:/k/id_ed25519".into(), ..Default::default() };
        let site = site_from_ssh(&k, "oliver", None);
        assert_eq!((site.effective_port(), site.user.as_str(), site.logon), (2222, "root", Logon::KeyFile));
    }
    use crate::session::{Kind, Session};

    fn ftp(security: &str) -> Session {
        Session { kind: Kind::Ftp, host: "h".into(), port: 0, user: "u".into(), ftp_security: security.into(), ..Default::default() }
    }

    #[test]
    fn ftp_security_maps_to_protocol() {
        assert_eq!(site_from_session(&ftp("auto"), None).protocol, Protocol::Ftp);
        assert_eq!(site_from_session(&ftp("plain"), None).protocol, Protocol::FtpPlain);
        assert_eq!(site_from_session(&ftp("explicit"), None).protocol, Protocol::FtpsExplicit);
        assert_eq!(site_from_session(&ftp("implicit"), None).protocol, Protocol::FtpsImplicit);
        assert_eq!(site_from_session(&ftp("something new"), None).protocol, Protocol::Ftp);
        let sftp = Session { kind: Kind::Sftp, ftp_security: "implicit".into(), ..Default::default() };
        assert_eq!(site_from_session(&sftp, None).protocol, Protocol::Sftp);
    }

    #[test]
    fn port_zero_uses_protocol_default() {
        assert_eq!(site_from_session(&ftp("implicit"), None).effective_port(), 990);
        let mut s = ftp("auto");
        s.port = 2121;
        assert_eq!(site_from_session(&s, None).effective_port(), 2121);
    }

    #[test]
    fn password_key_and_logon() {
        let site = site_from_session(&ftp("auto"), Some("pw".into()));
        assert_eq!((site.password.as_str(), site.logon), ("pw", Logon::Normal));
        let anon = Session { anonymous: true, ..ftp("auto") };
        assert_eq!(site_from_session(&anon, None).logon, Logon::Anonymous);
        let key = Session { kind: Kind::Sftp, private_key: "C:/k/id_ed25519".into(), ..Default::default() };
        let site = site_from_session(&key, None);
        assert_eq!(site.logon, Logon::KeyFile);
        assert!(site.key_file.ends_with("id_ed25519"));
    }

    #[test]
    fn server_options_carry_over() {
        let s = Session { passive: false, remote_dir: "/www".into(), local_dir: "C:/x".into(), max_transfers: 4, max_connections: 6, accept_any_cert: true, jobs_one_by_one: true, name: "Kunde".into(), ..ftp("auto") };
        let site = site_from_session(&s, None);
        assert_eq!(site.transfer_mode, crate::ftp::model::TransferMode::Active);
        assert_eq!((site.remote_dir.as_str(), site.local_dir.as_str(), site.max_transfers, site.max_connections), ("/www", "C:/x", 4, 6));
        assert!(site.accept_any_cert && site.jobs_one_by_one);
        assert_eq!(site.name, "Kunde");
    }

    #[test]
    fn old_ftp_session_json_loads() {
        let s: Session = serde_json::from_str(r#"{"name":"alt","kind":"Ftp","host":"h","passive":false}"#).unwrap();
        assert_eq!(s.ftp_security, "auto");
        assert!(!s.passive);
        assert_eq!((s.max_transfers, s.max_connections, s.anonymous), (0, 0, false));
    }

    #[test]
    fn ftps_badge() {
        assert_eq!(ftp("explicit").badge().0, "FTPS");
        assert_eq!(ftp("implicit").badge().0, "FTPS");
        assert_eq!(ftp("auto").badge().0, "FTP");
    }

    #[test]
    fn core_settings_copies_values() {
        let st = crate::store::Settings { ftp_transfers_per_tab: 5, ftp_max_connections: 7, ftp_speed_down: 100, ftp_speed_up: 50, ftp_exists_download: "Overwrite".into(), ftp_exists_upload: "Skip".into(), ftp_show_hidden: false, ftp_clear_successful: true, ftp_timeout_secs: 33, ftp_reconnect_count: 4, ftp_reconnect_delay_secs: 9, ..Default::default() };
        let c = core_settings(&st);
        assert_eq!((c.transfers_per_tab, c.max_connections_per_server, c.speed_limit_down, c.speed_limit_up), (5, 7, 100, 50));
        assert_eq!((c.exists_download, c.exists_upload), (crate::ftp::model::ExistsAction::Overwrite, crate::ftp::model::ExistsAction::Skip));
        assert!(!c.show_hidden_local && c.clear_successful);
        assert_eq!((c.timeout_secs, c.reconnect_count, c.reconnect_delay_secs), (33, 4, 9));
        let d = core_settings(&crate::store::Settings::default());
        assert_eq!(d.exists_download, crate::ftp::model::ExistsAction::Ask);
        assert_eq!(d.transfers_per_tab, 2);
    }
}
