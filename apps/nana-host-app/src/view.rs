use nana_host::{
    runtime::{AccountSummary, HostStatusSnapshot, RuntimeStatus, TunnelState},
    strings::STRINGS_DE,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusLines {
    pub server: String,
    pub tunnel: String,
    pub folder: String,
    pub devices: String,
    pub accounts: String,
    pub session: String,
    pub updates: String,
}

pub fn status_lines(host: &HostStatusSnapshot, runtime: &RuntimeStatus) -> StatusLines {
    let server = if runtime.running {
        STRINGS_DE.server_running.to_string()
    } else if runtime.stopped_by_idle {
        STRINGS_DE.stop_reason_idle.to_string()
    } else {
        STRINGS_DE.server_stopped.to_string()
    };
    let tunnel = match runtime.tunnel {
        TunnelState::Running => STRINGS_DE.tunnel_connected.to_string(),
        TunnelState::NotConfigured => STRINGS_DE.tunnel_not_configured.to_string(),
        TunnelState::Failed | TunnelState::Exited => match &runtime.tunnel_error {
            Some(detail) if !detail.is_empty() => {
                format!("{}: {}", STRINGS_DE.tunnel_failed, detail)
            }
            _ => STRINGS_DE.tunnel_failed.to_string(),
        },
        TunnelState::NotStarted => STRINGS_DE.tunnel_disconnected.to_string(),
    };
    let folder = if host.folder_ok {
        format!(
            "{} · {} {}",
            STRINGS_DE.folder_ok, host.video_count, STRINGS_DE.library_videos
        )
    } else {
        STRINGS_DE.folder_missing.to_string()
    };
    let devices = if host.device_count == 0 {
        STRINGS_DE.devices_none.to_string()
    } else {
        format!(
            "{} {}",
            STRINGS_DE.count_of(host.device_count, host.max_devices),
            STRINGS_DE.devices_paired
        )
    };
    let accounts = STRINGS_DE.count_of(host.account_count, host.max_accounts);
    let session = if host.session_active {
        STRINGS_DE.session_active.to_string()
    } else {
        STRINGS_DE.session_inactive.to_string()
    };
    let updates = if host.update_apps.is_empty() {
        STRINGS_DE.update_none.to_string()
    } else {
        format!(
            "{}: {}",
            STRINGS_DE.update_ready,
            host.update_apps.join(", ")
        )
    };
    StatusLines {
        server,
        tunnel,
        folder,
        devices,
        accounts,
        session,
        updates,
    }
}

pub fn pairing_line(host: &HostStatusSnapshot) -> String {
    match host.pairing_remaining_secs {
        Some(remaining) => format!(
            "{} {}",
            STRINGS_DE.pairing_valid_for,
            STRINGS_DE.duration_text(remaining)
        ),
        None => STRINGS_DE.pairing_none.to_string(),
    }
}

pub fn account_line(summary: &AccountSummary) -> String {
    let presence = if summary.online {
        STRINGS_DE.account_online
    } else {
        STRINGS_DE.account_offline
    };
    format!(
        "{} ({}) · {}",
        summary.display_name, summary.username, presence
    )
}

pub fn duration_line(duration_ms: Option<i64>) -> String {
    match duration_ms {
        Some(value) if value > 0 => STRINGS_DE.duration_text((value / 1000) as u64),
        _ => STRINGS_DE.thumbnail_missing.to_string(),
    }
}

pub fn version_line(host: &HostStatusSnapshot) -> String {
    format!("{} {}", STRINGS_DE.version_label, host.version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nana_host::runtime::TunnelState;

    fn snapshot() -> HostStatusSnapshot {
        HostStatusSnapshot {
            version: "1.0.0".to_string(),
            started_at_ms: 0,
            last_activity_ms: 0,
            account_count: 2,
            max_accounts: 2,
            device_count: 2,
            max_devices: 2,
            accounts: vec![AccountSummary {
                account_id: 1,
                username: "mochi".to_string(),
                display_name: "Mochi".to_string(),
                device_active: true,
                last_seen_ms: 0,
                online: true,
            }],
            session_active: true,
            media_session_active: false,
            folder_ok: true,
            video_count: 3,
            video_dir: "/nanaimut".to_string(),
            ffmpeg_available: true,
            ffprobe_available: true,
            youtube_configured: true,
            fcm_configured: false,
            tunnel_configured: true,
            pairing_remaining_secs: Some(125),
            update_apps: vec!["nana".to_string()],
            update_dir: "updates".to_string(),
        }
    }

    fn runtime_status() -> RuntimeStatus {
        RuntimeStatus {
            running: true,
            tunnel: TunnelState::Running,
            started_at_ms: Some(0),
            stopped_by_idle: false,
            guard_warning: false,
            tunnel_error: None,
        }
    }

    #[test]
    fn status_lines_are_german() {
        let lines = status_lines(&snapshot(), &runtime_status());
        assert_eq!(lines.server, "Server läuft");
        assert_eq!(lines.tunnel, "Tunnel verbunden");
        assert_eq!(lines.accounts, "2 von 2");
        assert_eq!(lines.session, "Sitzung aktiv");
        assert!(lines.folder.contains("Ordner bereit"));
        assert!(lines.devices.contains("Geräte gekoppelt"));
        assert!(lines.updates.contains("Aktualisierung bereit"));
    }

    #[test]
    fn pairing_and_account_lines() {
        assert_eq!(pairing_line(&snapshot()), "Gültig für 2 Min. 5 s");
        let mut empty = snapshot();
        empty.pairing_remaining_secs = None;
        assert_eq!(pairing_line(&empty), "Kein aktiver Code");
        assert_eq!(
            account_line(&snapshot().accounts[0]),
            "Mochi (mochi) · Online"
        );
        assert_eq!(version_line(&snapshot()), "Version 1.0.0");
        assert_eq!(duration_line(Some(65_000)), "1 Min. 5 s");
    }
}
