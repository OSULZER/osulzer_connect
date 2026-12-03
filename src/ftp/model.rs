//! What the FTP core needs to know about a server and the transfer settings.
//! Taken over from OSULZER FTP (its server list lives in OSULZER Connect's sessions).

use crate::i18n::t;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Protocol {
    /// FTP that uses explicit TLS when the server offers it (the usual default).
    #[default]
    Ftp,
    /// FTP without any encryption.
    FtpPlain,
    /// FTP with explicit TLS (AUTH TLS) – TLS is required.
    FtpsExplicit,
    /// FTP over implicit TLS (usually port 990).
    FtpsImplicit,
    Sftp,
}

impl Protocol {
    pub fn label(self) -> &'static str {
        match self {
            Protocol::Ftp => t("ftp.proto.ftp"),
            Protocol::FtpPlain => t("ftp.proto.ftp_plain"),
            Protocol::FtpsExplicit => t("ftp.proto.ftps_explicit"),
            Protocol::FtpsImplicit => t("ftp.proto.ftps_implicit"),
            Protocol::Sftp => t("ftp.proto.sftp"),
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            Protocol::Ftp | Protocol::FtpPlain => "ftp",
            Protocol::FtpsExplicit => "ftpes",
            Protocol::FtpsImplicit => "ftps",
            Protocol::Sftp => "sftp",
        }
    }
    /// What an idle connection is filed under for reuse.
    pub fn pool_kind(self) -> &'static str {
        match self {
            Protocol::FtpPlain => "ftp-plain",
            p => p.short(),
        }
    }
    pub fn default_port(self) -> u16 {
        match self {
            Protocol::Ftp | Protocol::FtpPlain | Protocol::FtpsExplicit => 21,
            Protocol::FtpsImplicit => 990,
            Protocol::Sftp => 22,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Logon {
    Anonymous,
    #[default]
    Normal,
    /// Ask for the password when connecting (never stored).
    AskPassword,
    /// SFTP key file.
    KeyFile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TransferMode {
    #[default]
    Passive,
    Active,
}

// Printed for a log, a site shows where and who, never the password.
impl std::fmt::Debug for Site {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Site").field("name", &self.name).field("protocol", &self.protocol).field("host", &self.host).field("port", &self.port).field("user", &self.user).finish_non_exhaustive()
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Site {
    pub id: u64,
    pub name: String,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub logon: Logon,
    pub user: String,
    pub password: String,
    pub key_file: String,
    pub remote_dir: String,
    pub local_dir: String,
    pub transfer_mode: TransferMode,
    /// Simultaneous transfers for this server (0 = use the setting).
    pub max_transfers: u32,
    /// All connections to this server together – browsing, transfers, deleting, all tabs
    /// (0 = use the setting). All connections to this server together.
    pub max_connections: u32,
    /// Accept TLS certificates that are not trusted by Windows (self signed).
    pub accept_any_cert: bool,
    /// Jobs strictly one after another (a deletion, then the next transfer …). Off (the
    /// default): deleting and transferring run at the same time.
    pub jobs_one_by_one: bool,
}

impl Default for Site {
    fn default() -> Self {
        Site {
            id: 0,
            name: String::new(),
            protocol: Protocol::Ftp,
            host: String::new(),
            port: 0,
            logon: Logon::Normal,
            user: String::new(),
            password: String::new(),
            key_file: String::new(),
            remote_dir: String::new(),
            local_dir: String::new(),
            transfer_mode: TransferMode::Passive,
            max_transfers: 0,
            max_connections: 0,
            accept_any_cert: false,
            jobs_one_by_one: false,
        }
    }
}

impl Site {
    pub fn effective_port(&self) -> u16 {
        if self.port == 0 {
            self.protocol.default_port()
        } else {
            self.port
        }
    }
    /// The server as the connection pool and the learned profile know it: user@host:port.
    pub fn pool_key(&self) -> String {
        format!("{}@{}:{}", self.effective_user(), self.host.trim().to_lowercase(), self.effective_port())
    }
    pub fn effective_user(&self) -> String {
        if self.logon == Logon::Anonymous || (self.user.is_empty() && self.protocol != Protocol::Sftp) {
            "anonymous".into()
        } else {
            self.user.clone()
        }
    }
    pub fn effective_password(&self) -> String {
        if self.logon == Logon::Anonymous {
            "anonymous@example.com".into()
        } else {
            self.password.clone()
        }
    }
    /// Text shown in tabs and the queue.
    pub fn display(&self) -> String {
        if self.name.is_empty() { format!("{}@{}", self.effective_user(), self.host) } else { self.name.clone() }
    }
    pub fn url(&self) -> String {
        format!("{}://{}:{}", self.protocol.short(), self.host, self.effective_port())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ExistsAction {
    #[default]
    Ask,
    Overwrite,
    OverwriteNewer,
    OverwriteSize,
    OverwriteSizeOrNewer,
    Resume,
    Rename,
    Skip,
}

impl ExistsAction {
    pub const ALL: [ExistsAction; 8] = [
        ExistsAction::Ask,
        ExistsAction::Overwrite,
        ExistsAction::OverwriteNewer,
        ExistsAction::OverwriteSize,
        ExistsAction::OverwriteSizeOrNewer,
        ExistsAction::Resume,
        ExistsAction::Rename,
        ExistsAction::Skip,
    ];
    /// The word this choice is saved under in the settings.
    pub fn setting(self) -> &'static str {
        match self {
            ExistsAction::Ask => "Ask",
            ExistsAction::Overwrite => "Overwrite",
            ExistsAction::OverwriteNewer => "OverwriteNewer",
            ExistsAction::OverwriteSize => "OverwriteSize",
            ExistsAction::OverwriteSizeOrNewer => "OverwriteSizeOrNewer",
            ExistsAction::Resume => "Resume",
            ExistsAction::Rename => "Rename",
            ExistsAction::Skip => "Skip",
        }
    }
    /// The choice saved under this word; anything unknown asks.
    pub fn from_setting(name: &str) -> ExistsAction {
        ExistsAction::ALL.into_iter().find(|a| a.setting() == name).unwrap_or_default()
    }
    pub fn label(self) -> &'static str {
        match self {
            ExistsAction::Ask => t("ftp.exists.ask"),
            ExistsAction::Overwrite => t("ftp.exists.overwrite"),
            ExistsAction::OverwriteNewer => t("ftp.exists.overwrite_newer"),
            ExistsAction::OverwriteSize => t("ftp.exists.overwrite_size"),
            ExistsAction::OverwriteSizeOrNewer => t("ftp.exists.overwrite_size_or_newer"),
            ExistsAction::Resume => t("ftp.exists.resume"),
            ExistsAction::Rename => t("ftp.exists.rename"),
            ExistsAction::Skip => t("ftp.exists.skip"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Simultaneous transfers per tab (default 2).
    pub transfers_per_tab: u32,
    /// Extra caps per tab (0 = none).
    pub download_limit: u32,
    pub upload_limit: u32,
    /// Cap over all tabs (0 = unlimited).
    pub global_limit: u32,
    pub timeout_secs: u64,
    pub reconnect_count: u32,
    pub reconnect_delay_secs: u64,
    pub exists_download: ExistsAction,
    pub exists_upload: ExistsAction,
    /// KiB/s, 0 = unlimited (whole program).
    pub speed_limit_down: u32,
    pub speed_limit_up: u32,
    pub show_hidden_local: bool,
    pub clear_successful: bool,
    /// Least pause between the commands of a deletion (ms); it slows down further by itself
    /// when a server drops the connection.
    pub delete_pause_ms: u32,
    /// Connections to one server at most, all tabs together (0 = no limit).
    pub max_connections_per_server: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            transfers_per_tab: 2,
            download_limit: 0,
            upload_limit: 0,
            global_limit: 0,
            timeout_secs: 20,
            reconnect_count: 2,
            reconnect_delay_secs: 5,
            exists_download: ExistsAction::Ask,
            exists_upload: ExistsAction::Ask,
            speed_limit_down: 0,
            speed_limit_up: 0,
            show_hidden_local: true,
            clear_successful: false,
            delete_pause_ms: 0,
            max_connections_per_server: 0,
        }
    }
}

/// The speed profile learned for one server.
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct Learned {
    /// Connections it took without dropping (None = the configured limit is fine).
    pub limit: Option<u32>,
    /// Pause between files of a transfer, and the pace it is known to drop us at.
    pub transfer_pause_ms: u64,
    pub transfer_learned_ms: u64,
    /// Pause between delete commands, and the pace it is known to drop us at.
    pub delete_pause_ms: u64,
    pub delete_learned_ms: u64,
    /// Connections the server dropped or refused, in all sessions together.
    pub drops: u64,
    /// Measured: bytes, seconds per connection and files, downloads and uploads.
    pub down_bytes: u64,
    pub down_secs: f64,
    pub down_files: u64,
    pub up_bytes: u64,
    pub up_secs: f64,
    pub up_files: u64,
    /// Most bytes per second over all connections together, measured over a few seconds.
    pub best_bps: f64,
    /// Unix time of the last change.
    pub updated: i64,
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_for_existing_files_keeps_its_name_in_the_settings() {
        // these words are in people's settings files; renaming a variant must not change them
        let names: Vec<&str> = ExistsAction::ALL.iter().map(|a| a.setting()).collect();
        assert_eq!(names, ["Ask", "Overwrite", "OverwriteNewer", "OverwriteSize", "OverwriteSizeOrNewer", "Resume", "Rename", "Skip"]);
        for a in ExistsAction::ALL {
            assert_eq!(ExistsAction::from_setting(a.setting()), a);
        }
        assert_eq!(ExistsAction::from_setting(""), ExistsAction::Ask);
        assert_eq!(ExistsAction::from_setting("something else"), ExistsAction::Ask);
    }

    #[test]
    fn an_idle_connection_is_reused_only_for_its_own_protocol() {
        let all = [Protocol::Ftp, Protocol::FtpPlain, Protocol::FtpsExplicit, Protocol::FtpsImplicit, Protocol::Sftp];
        let kinds: std::collections::HashSet<_> = all.iter().map(|p| p.pool_kind()).collect();
        // "FTP, encrypted when the server offers it" never gets a connection opened as plain FTP
        assert_eq!(kinds.len(), all.len());
    }

    #[test]
    fn printing_a_site_for_a_log_leaves_the_password_out() {
        let s = Site { name: "web".into(), host: "srv".into(), user: "root".into(), password: "hunter2".into(), ..Default::default() };
        let text = format!("{s:?}");
        assert!(!text.contains("hunter2"), "{text}");
        assert!(text.contains("web") && text.contains("srv") && text.contains("root"));
    }

    #[test]
    fn protocol_default_ports() {
        assert_eq!(Protocol::Ftp.default_port(), 21);
        assert_eq!(Protocol::FtpPlain.default_port(), 21);
        assert_eq!(Protocol::FtpsExplicit.default_port(), 21);
        assert_eq!(Protocol::FtpsImplicit.default_port(), 990);
        assert_eq!(Protocol::Sftp.default_port(), 22);
    }

    #[test]
    fn settings_defaults_match_osu_ftp() {
        let s = Settings::default();
        assert_eq!((s.transfers_per_tab, s.timeout_secs, s.reconnect_count, s.reconnect_delay_secs), (2, 20, 2, 5));
        assert_eq!((s.exists_download, s.exists_upload), (ExistsAction::Ask, ExistsAction::Ask));
        assert!(s.show_hidden_local && !s.clear_successful);
        assert_eq!((s.download_limit, s.upload_limit, s.global_limit, s.speed_limit_down, s.speed_limit_up, s.delete_pause_ms, s.max_connections_per_server), (0, 0, 0, 0, 0, 0, 0));
    }

    #[test]
    fn old_settings_json_loads() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.transfers_per_tab, 2);
    }
}
