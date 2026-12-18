use super::server_change::ConnectionTest;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticLine {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticsInput {
    pub server: String,
    pub connection: Option<ConnectionTest>,
    pub has_group: bool,
    pub paired: bool,
    pub protocol_version: u16,
    pub app_version: String,
    pub outbox_len: usize,
    pub cache_bytes: u64,
}

pub fn diagnostic_lines(input: &DiagnosticsInput) -> Vec<DiagnosticLine> {
    let tunnel = match &input.connection {
        Some(test) if test.ok => "Connected".to_string(),
        Some(_) => "Cannot connect".to_string(),
        None => "Not tested".to_string(),
    };
    let latency = match &input.connection {
        Some(test) => match test.latency_ms {
            Some(ms) => format!("{} ms", ms),
            None => "—".to_string(),
        },
        None => "—".to_string(),
    };
    let group = if input.has_group {
        "2 devices · OpenMLS".to_string()
    } else if input.paired {
        "Waiting for partner".to_string()
    } else {
        "Not paired".to_string()
    };
    vec![
        DiagnosticLine {
            label: "Server".to_string(),
            value: input.server.clone(),
        },
        DiagnosticLine {
            label: "Tunnel".to_string(),
            value: tunnel,
        },
        DiagnosticLine {
            label: "Latency".to_string(),
            value: latency,
        },
        DiagnosticLine {
            label: "Encryption group".to_string(),
            value: group,
        },
        DiagnosticLine {
            label: "Protocol".to_string(),
            value: format!("v{}", input.protocol_version),
        },
        DiagnosticLine {
            label: "Build".to_string(),
            value: input.app_version.clone(),
        },
        DiagnosticLine {
            label: "Pending sync".to_string(),
            value: format!("{} item(s)", input.outbox_len),
        },
        DiagnosticLine {
            label: "Media cache".to_string(),
            value: super::format::format_bytes(input.cache_bytes),
        },
    ]
}

pub fn export_log_text(lines: &[String], input: &DiagnosticsInput) -> String {
    let mut out = String::new();
    out.push_str("Nana Imut diagnostics\n");
    for line in diagnostic_lines(input) {
        out.push_str(&format!("{}: {}\n", line.label, line.value));
    }
    out.push_str("\nLog\n");
    for line in lines {
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> DiagnosticsInput {
        DiagnosticsInput {
            server: "6gs819xgsurr3.ouralink.cloud".to_string(),
            connection: Some(ConnectionTest::success(42)),
            has_group: true,
            paired: true,
            protocol_version: 1,
            app_version: "1.0.0".to_string(),
            outbox_len: 0,
            cache_bytes: 1536,
        }
    }

    #[test]
    fn lines_match_preview_labels() {
        let lines = diagnostic_lines(&input());
        let labels: Vec<&str> = lines.iter().map(|line| line.label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "Server",
                "Tunnel",
                "Latency",
                "Encryption group",
                "Protocol",
                "Build",
                "Pending sync",
                "Media cache"
            ]
        );
        assert_eq!(lines[1].value, "Connected");
        assert_eq!(lines[3].value, "2 devices · OpenMLS");
    }

    #[test]
    fn unpaired_group_states() {
        let mut data = input();
        data.has_group = false;
        data.connection = None;
        let lines = diagnostic_lines(&data);
        assert_eq!(lines[1].value, "Not tested");
        assert_eq!(lines[3].value, "Waiting for partner");
        data.paired = false;
        assert_eq!(diagnostic_lines(&data)[3].value, "Not paired");
    }

    #[test]
    fn export_includes_header_and_log() {
        let text = export_log_text(&["boot ok".to_string()], &input());
        assert!(text.contains("Nana Imut diagnostics"));
        assert!(text.contains("boot ok"));
        assert!(text.contains("Protocol: v1"));
    }
}
