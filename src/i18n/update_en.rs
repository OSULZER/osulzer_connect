//! Update texts (English). Taken from OSULZER FTP's release table.

pub(crate) static T: &[(&str, &str)] = &[
    ("update.setting", "Updates"),
    ("update.setting_check", "Check for updates"),
    ("update.setting_hint", "Asks GitHub once a day for a new version. No data about you is sent."),
    ("update.menu_check", "Check for updates"),
    ("update.available", "Version {version} is available."),
    ("update.changes", "See changes"),
    ("update.now", "Update now"),
    ("update.download", "Download page"),
    ("update.later", "Later"),
    ("update.no_key", "This version cannot install updates itself; please download the new version."),
    ("update.missing_file", "The release does not contain {name}."),
    ("update.bad_signature", "The signature of {name} is not valid. Nothing was changed."),
    ("update.busy_text", "Please try again once the running file transfers are done."),
    ("update.failed_text", "The update could not be installed; the current version stays.\n\n{err}"),
    ("update.loading", "Downloading and checking…"),
    ("update.check_failed", "GitHub could not be asked for the latest version. Please try again later."),
    ("update.checking", "Checking for updates…"),
    ("update.latest", "You have the latest version ({version})."),
    ("update.ready", "The new version is installed."),
    ("update.restart", "Restart"),
];
