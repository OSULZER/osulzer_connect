//! Update-Texte (Deutsch). Aus der Release-Tabelle von OSULZER FTP übernommen.

pub(crate) static T: &[(&str, &str)] = &[
    ("update.setting", "Updates"),
    ("update.setting_check", "Nach Updates suchen"),
    ("update.setting_hint", "Fragt einmal am Tag bei GitHub nach einer neuen Version. Dabei werden keine Daten über dich übertragen."),
    ("update.menu_check", "Nach Updates suchen"),
    ("update.available", "Version {version} ist verfügbar."),
    ("update.changes", "Änderungen ansehen"),
    ("update.now", "Jetzt aktualisieren"),
    ("update.download", "Download-Seite"),
    ("update.later", "Später"),
    ("update.no_key", "Diese Version kann Updates nicht selbst installieren; bitte die neue Version herunterladen."),
    ("update.missing_file", "Das Release enthält {name} nicht."),
    ("update.bad_signature", "Die Signatur von {name} ist ungültig. Es wurde nichts verändert."),
    ("update.busy_text", "Bitte erneut versuchen, wenn die laufenden Dateiübertragungen fertig sind."),
    ("update.failed_text", "Das Update konnte nicht installiert werden; die aktuelle Version bleibt.\n\n{err}"),
    ("update.loading", "Wird geladen und geprüft…"),
    ("update.check_failed", "GitHub konnte nicht nach der neuesten Version gefragt werden. Bitte später erneut versuchen."),
    ("update.checking", "Suche nach Updates…"),
    ("update.latest", "Du hast die neueste Version ({version})."),
    ("update.ready", "Die neue Version ist installiert."),
    ("update.restart", "Neu starten"),
];
