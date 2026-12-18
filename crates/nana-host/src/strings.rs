#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostStrings {
    pub app_title: &'static str,
    pub version_label: &'static str,
    pub server_start: &'static str,
    pub server_stop: &'static str,
    pub server_running: &'static str,
    pub server_stopped: &'static str,
    pub server_starting: &'static str,
    pub server_stopping: &'static str,
    pub start_failed: &'static str,
    pub status_server: &'static str,
    pub status_tunnel: &'static str,
    pub status_folder: &'static str,
    pub status_devices: &'static str,
    pub status_accounts: &'static str,
    pub status_session: &'static str,
    pub session_active: &'static str,
    pub session_inactive: &'static str,
    pub tunnel_token_label: &'static str,
    pub tunnel_token_hint: &'static str,
    pub tunnel_connect: &'static str,
    pub tunnel_connected: &'static str,
    pub tunnel_disconnected: &'static str,
    pub tunnel_not_configured: &'static str,
    pub tunnel_failed: &'static str,
    pub token_saved: &'static str,
    pub token_invalid: &'static str,
    pub pairing_code: &'static str,
    pub pairing_new: &'static str,
    pub pairing_valid_for: &'static str,
    pub pairing_none: &'static str,
    pub pairing_hint: &'static str,
    pub of_word: &'static str,
    pub password_reset: &'static str,
    pub password_reset_code: &'static str,
    pub password_reset_for: &'static str,
    pub account_online: &'static str,
    pub account_offline: &'static str,
    pub accounts_none: &'static str,
    pub video_add: &'static str,
    pub video_move: &'static str,
    pub video_copy: &'static str,
    pub video_choose_action: &'static str,
    pub video_list_empty: &'static str,
    pub video_added: &'static str,
    pub video_add_failed: &'static str,
    pub library_rescan: &'static str,
    pub library_videos: &'static str,
    pub thumbnail_missing: &'static str,
    pub settings: &'static str,
    pub youtube_key_label: &'static str,
    pub youtube_key_hint: &'static str,
    pub youtube_key_save: &'static str,
    pub youtube_configured: &'static str,
    pub youtube_missing: &'static str,
    pub firebase_label: &'static str,
    pub firebase_import: &'static str,
    pub firebase_configured: &'static str,
    pub firebase_missing: &'static str,
    pub firebase_remove: &'static str,
    pub firebase_invalid: &'static str,
    pub guard_warning: &'static str,
    pub guard_override: &'static str,
    pub guard_refused: &'static str,
    pub idle_note: &'static str,
    pub stop_reason_idle: &'static str,
    pub update_label: &'static str,
    pub update_none: &'static str,
    pub update_ready: &'static str,
    pub tray_open: &'static str,
    pub tray_quit: &'static str,
    pub battery_label: &'static str,
    pub battery_request: &'static str,
    pub battery_ok: &'static str,
    pub battery_missing: &'static str,
    pub folder_label: &'static str,
    pub folder_ok: &'static str,
    pub folder_missing: &'static str,
    pub devices_none: &'static str,
    pub devices_paired: &'static str,
    pub running_since: &'static str,
    pub last_activity: &'static str,
    pub error_generic: &'static str,
    pub saved: &'static str,
    pub cancel: &'static str,
    pub close: &'static str,
    pub refresh: &'static str,
    pub ok: &'static str,
    pub seconds_short: &'static str,
    pub minutes_short: &'static str,
    pub hours_short: &'static str,
}

pub const STRINGS_DE: HostStrings = HostStrings {
    app_title: "Nana Host",
    version_label: "Version",
    server_start: "Server starten",
    server_stop: "Server stoppen",
    server_running: "Server läuft",
    server_stopped: "Server gestoppt",
    server_starting: "Server startet …",
    server_stopping: "Server stoppt …",
    start_failed: "Start fehlgeschlagen",
    status_server: "Server",
    status_tunnel: "Tunnel",
    status_folder: "Ordner",
    status_devices: "Geräte",
    status_accounts: "Konten",
    status_session: "Sitzung",
    session_active: "Sitzung aktiv",
    session_inactive: "Keine Sitzung",
    tunnel_token_label: "Tunnel-Token",
    tunnel_token_hint: "Token eingeben",
    tunnel_connect: "Verbinden",
    tunnel_connected: "Tunnel verbunden",
    tunnel_disconnected: "Tunnel getrennt",
    tunnel_not_configured: "Kein Token gespeichert",
    tunnel_failed: "Tunnel fehlgeschlagen",
    token_saved: "Token gespeichert",
    token_invalid: "Token ungültig",
    pairing_code: "Kopplungscode",
    pairing_new: "Neuen Code anzeigen",
    pairing_valid_for: "Gültig für",
    pairing_none: "Kein aktiver Code",
    pairing_hint: "Code am Handy eingeben und die vier Wörter im Anruf vergleichen.",
    of_word: "von",
    password_reset: "Passwort zurücksetzen",
    password_reset_code: "Code zum Zurücksetzen",
    password_reset_for: "Für Konto",
    account_online: "Online",
    account_offline: "Offline",
    accounts_none: "Noch keine Konten",
    video_add: "Video hinzufügen",
    video_move: "Nach /nanaimut verschieben",
    video_copy: "Nach /nanaimut kopieren",
    video_choose_action: "Was soll mit dem Video passieren?",
    video_list_empty: "Noch keine Videos",
    video_added: "Video hinzugefügt",
    video_add_failed: "Video konnte nicht hinzugefügt werden",
    library_rescan: "Ordner neu einlesen",
    library_videos: "Videos",
    thumbnail_missing: "Kein Vorschaubild",
    settings: "Einstellungen",
    youtube_key_label: "YouTube API-Schlüssel",
    youtube_key_hint: "Schlüssel eingeben",
    youtube_key_save: "Schlüssel speichern",
    youtube_configured: "YouTube ist eingerichtet",
    youtube_missing: "YouTube ist nicht eingerichtet",
    firebase_label: "Firebase-Dienstkonto",
    firebase_import: "Dienstkonto importieren",
    firebase_configured: "Firebase ist eingerichtet",
    firebase_missing: "Firebase ist nicht eingerichtet",
    firebase_remove: "Dienstkonto entfernen",
    firebase_invalid: "Dienstkonto ungültig",
    guard_warning: "Ein anderer Nana Host läuft bereits.",
    guard_override: "Trotzdem starten",
    guard_refused: "Start verweigert: Ein anderer Nana Host läuft bereits.",
    idle_note: "Der Server stoppt automatisch, wenn niemand verbunden ist.",
    stop_reason_idle: "Automatisch gestoppt (keine Aktivität)",
    update_label: "Aktualisierungen",
    update_none: "Keine Aktualisierung bereit",
    update_ready: "Aktualisierung bereit",
    tray_open: "Öffnen",
    tray_quit: "Beenden",
    battery_label: "Akku-Optimierung",
    battery_request: "Ausnahme anfordern",
    battery_ok: "Ausnahme aktiv",
    battery_missing: "Ausnahme fehlt",
    folder_label: "Videoordner",
    folder_ok: "Ordner bereit",
    folder_missing: "Ordner fehlt",
    devices_none: "Keine Geräte gekoppelt",
    devices_paired: "Geräte gekoppelt",
    running_since: "Läuft seit",
    last_activity: "Letzte Aktivität",
    error_generic: "Etwas ist schiefgelaufen. Bitte erneut versuchen.",
    saved: "Gespeichert",
    cancel: "Abbrechen",
    close: "Schließen",
    refresh: "Aktualisieren",
    ok: "OK",
    seconds_short: "s",
    minutes_short: "Min.",
    hours_short: "Std.",
};

impl HostStrings {
    pub fn all(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("app_title", self.app_title),
            ("version_label", self.version_label),
            ("server_start", self.server_start),
            ("server_stop", self.server_stop),
            ("server_running", self.server_running),
            ("server_stopped", self.server_stopped),
            ("server_starting", self.server_starting),
            ("server_stopping", self.server_stopping),
            ("start_failed", self.start_failed),
            ("status_server", self.status_server),
            ("status_tunnel", self.status_tunnel),
            ("status_folder", self.status_folder),
            ("status_devices", self.status_devices),
            ("status_accounts", self.status_accounts),
            ("status_session", self.status_session),
            ("session_active", self.session_active),
            ("session_inactive", self.session_inactive),
            ("tunnel_token_label", self.tunnel_token_label),
            ("tunnel_token_hint", self.tunnel_token_hint),
            ("tunnel_connect", self.tunnel_connect),
            ("tunnel_connected", self.tunnel_connected),
            ("tunnel_disconnected", self.tunnel_disconnected),
            ("tunnel_not_configured", self.tunnel_not_configured),
            ("tunnel_failed", self.tunnel_failed),
            ("token_saved", self.token_saved),
            ("token_invalid", self.token_invalid),
            ("pairing_code", self.pairing_code),
            ("pairing_new", self.pairing_new),
            ("pairing_valid_for", self.pairing_valid_for),
            ("pairing_none", self.pairing_none),
            ("pairing_hint", self.pairing_hint),
            ("of_word", self.of_word),
            ("password_reset", self.password_reset),
            ("password_reset_code", self.password_reset_code),
            ("password_reset_for", self.password_reset_for),
            ("account_online", self.account_online),
            ("account_offline", self.account_offline),
            ("accounts_none", self.accounts_none),
            ("video_add", self.video_add),
            ("video_move", self.video_move),
            ("video_copy", self.video_copy),
            ("video_choose_action", self.video_choose_action),
            ("video_list_empty", self.video_list_empty),
            ("video_added", self.video_added),
            ("video_add_failed", self.video_add_failed),
            ("library_rescan", self.library_rescan),
            ("library_videos", self.library_videos),
            ("thumbnail_missing", self.thumbnail_missing),
            ("settings", self.settings),
            ("youtube_key_label", self.youtube_key_label),
            ("youtube_key_hint", self.youtube_key_hint),
            ("youtube_key_save", self.youtube_key_save),
            ("youtube_configured", self.youtube_configured),
            ("youtube_missing", self.youtube_missing),
            ("firebase_label", self.firebase_label),
            ("firebase_import", self.firebase_import),
            ("firebase_configured", self.firebase_configured),
            ("firebase_missing", self.firebase_missing),
            ("firebase_remove", self.firebase_remove),
            ("firebase_invalid", self.firebase_invalid),
            ("guard_warning", self.guard_warning),
            ("guard_override", self.guard_override),
            ("guard_refused", self.guard_refused),
            ("idle_note", self.idle_note),
            ("stop_reason_idle", self.stop_reason_idle),
            ("update_label", self.update_label),
            ("update_none", self.update_none),
            ("update_ready", self.update_ready),
            ("tray_open", self.tray_open),
            ("tray_quit", self.tray_quit),
            ("battery_label", self.battery_label),
            ("battery_request", self.battery_request),
            ("battery_ok", self.battery_ok),
            ("battery_missing", self.battery_missing),
            ("folder_label", self.folder_label),
            ("folder_ok", self.folder_ok),
            ("folder_missing", self.folder_missing),
            ("devices_none", self.devices_none),
            ("devices_paired", self.devices_paired),
            ("running_since", self.running_since),
            ("last_activity", self.last_activity),
            ("error_generic", self.error_generic),
            ("saved", self.saved),
            ("cancel", self.cancel),
            ("close", self.close),
            ("refresh", self.refresh),
            ("ok", self.ok),
            ("seconds_short", self.seconds_short),
            ("minutes_short", self.minutes_short),
            ("hours_short", self.hours_short),
        ]
    }

    pub fn count_of(&self, count: u64, max: u64) -> String {
        format!("{} {} {}", count, self.of_word, max)
    }

    pub fn duration_text(&self, total_secs: u64) -> String {
        let hours = total_secs / 3600;
        let minutes = (total_secs % 3600) / 60;
        let seconds = total_secs % 60;
        if hours > 0 {
            format!("{} {} {} {}", hours, self.hours_short, minutes, self.minutes_short)
        } else if minutes > 0 {
            format!("{} {} {} {}", minutes, self.minutes_short, seconds, self.seconds_short)
        } else {
            format!("{} {}", seconds, self.seconds_short)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn german_table_is_complete_and_non_empty() {
        let all = STRINGS_DE.all();
        assert_eq!(all.len(), 90);
        for (name, value) in &all {
            assert!(!value.trim().is_empty(), "empty string {}", name);
        }
        let mut names: Vec<&str> = all.iter().map(|(name, _)| *name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), all.len());
    }

    #[test]
    fn german_table_has_no_english_leakage() {
        let banned_words = [
            "settings", "password", "accounts", "account", "connect", "pairing", "folder",
            "devices", "device", "session", "reset", "enter", "move", "copy", "add", "video add",
            "start server", "stop server", "add video", "pairing code",
        ];
        for (name, value) in STRINGS_DE.all() {
            let lowered = value.to_lowercase();
            let words: Vec<&str> = lowered
                .split(|c: char| !c.is_alphanumeric())
                .filter(|word| !word.is_empty())
                .collect();
            for banned in banned_words {
                if banned.contains(' ') {
                    assert!(
                        !lowered.contains(banned),
                        "string {} leaks {:?}: {:?}",
                        name,
                        banned,
                        value
                    );
                } else {
                    assert!(
                        !words.contains(&banned),
                        "string {} leaks {:?}: {:?}",
                        name,
                        banned,
                        value
                    );
                }
            }
        }
    }

    #[test]
    fn german_table_key_phrases() {
        assert_eq!(STRINGS_DE.server_start, "Server starten");
        assert_eq!(STRINGS_DE.server_stop, "Server stoppen");
        assert_eq!(STRINGS_DE.tunnel_connect, "Verbinden");
        assert_eq!(STRINGS_DE.tunnel_token_hint, "Token eingeben");
        assert_eq!(STRINGS_DE.pairing_code, "Kopplungscode");
        assert_eq!(STRINGS_DE.status_accounts, "Konten");
        assert_eq!(STRINGS_DE.password_reset, "Passwort zurücksetzen");
        assert_eq!(STRINGS_DE.video_add, "Video hinzufügen");
        assert_eq!(STRINGS_DE.video_move, "Nach /nanaimut verschieben");
        assert_eq!(STRINGS_DE.video_copy, "Nach /nanaimut kopieren");
        assert_eq!(STRINGS_DE.settings, "Einstellungen");
        assert_eq!(STRINGS_DE.count_of(2, 2), "2 von 2");
    }

    #[test]
    fn duration_text_uses_german_units() {
        assert_eq!(STRINGS_DE.duration_text(45), "45 s");
        assert_eq!(STRINGS_DE.duration_text(125), "2 Min. 5 s");
        assert_eq!(STRINGS_DE.duration_text(3725), "1 Std. 2 Min.");
    }
}
