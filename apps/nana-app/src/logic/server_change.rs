pub const DEFAULT_SERVER: &str = "6gs819xgsurr3.ouralink.cloud";

pub fn normalize_server(input: &str) -> Option<String> {
    let mut text = input.trim().to_lowercase();
    if text.is_empty() {
        return None;
    }
    for scheme in ["https://", "http://"] {
        if let Some(rest) = text.strip_prefix(scheme) {
            text = rest.to_string();
            break;
        }
    }
    let host = text.split('/').next()?.trim().trim_end_matches('.');
    if host.is_empty() || host.len() > 253 {
        return None;
    }
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) => {
            let parsed: u32 = port.parse().ok()?;
            if parsed == 0 || parsed > 65535 {
                return None;
            }
            (name, Some(parsed))
        }
        None => (host, None),
    };
    if name.is_empty() || !valid_host_name(name) {
        return None;
    }
    match port {
        Some(port) => Some(format!("{}:{}", name, port)),
        None => Some(name.to_string()),
    }
}

fn valid_host_name(name: &str) -> bool {
    if name == "localhost" {
        return true;
    }
    if name.starts_with('.') || name.ends_with('.') || name.contains("..") {
        return false;
    }
    name.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn is_local_host(host: &str) -> bool {
    let name = host.split(':').next().unwrap_or(host);
    if name == "localhost" {
        return true;
    }
    let parts: Vec<&str> = name.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    let octets: Option<Vec<u32>> = parts.iter().map(|part| part.parse().ok()).collect();
    match octets {
        Some(values) => {
            values[0] == 127
                || values[0] == 10
                || (values[0] == 172 && (16..=31).contains(&values[1]))
                || (values[0] == 192 && values[1] == 168)
        }
        None => false,
    }
}

pub fn server_base_url(host: &str) -> String {
    if is_local_host(host) {
        format!("http://{}", host)
    } else {
        format!("https://{}", host)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerChangeError {
    InvalidAddress,
    SameAsCurrent,
    EmptyPassword,
    WrongPassword,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerChangeState {
    Idle,
    AwaitingPassword { pending: String },
    AwaitingRepairConfirm { pending: String },
    Applied { server: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerChangeEffect {
    VerifyPassword {
        password: String,
    },
    ApplyServer {
        server: String,
        requires_repair: bool,
    },
    Rejected(ServerChangeError),
}

#[derive(Debug, Clone)]
pub struct ServerChangeFlow {
    current: String,
    state: ServerChangeState,
}

impl ServerChangeFlow {
    pub fn new(current: &str) -> Self {
        Self {
            current: normalize_server(current).unwrap_or_else(|| DEFAULT_SERVER.to_string()),
            state: ServerChangeState::Idle,
        }
    }

    pub fn current(&self) -> &str {
        &self.current
    }

    pub fn state(&self) -> &ServerChangeState {
        &self.state
    }

    pub fn begin(&mut self, input: &str) -> Option<ServerChangeEffect> {
        let pending = match normalize_server(input) {
            Some(server) => server,
            None => {
                return Some(ServerChangeEffect::Rejected(
                    ServerChangeError::InvalidAddress,
                ))
            }
        };
        if pending == self.current {
            return Some(ServerChangeEffect::Rejected(
                ServerChangeError::SameAsCurrent,
            ));
        }
        self.state = ServerChangeState::AwaitingPassword { pending };
        None
    }

    pub fn begin_reset_to_default(&mut self) -> Option<ServerChangeEffect> {
        self.begin(DEFAULT_SERVER)
    }

    pub fn submit_password(&mut self, password: &str) -> ServerChangeEffect {
        match &self.state {
            ServerChangeState::AwaitingPassword { .. } => {
                if password.is_empty() {
                    ServerChangeEffect::Rejected(ServerChangeError::EmptyPassword)
                } else {
                    ServerChangeEffect::VerifyPassword {
                        password: password.to_string(),
                    }
                }
            }
            _ => ServerChangeEffect::Rejected(ServerChangeError::InvalidAddress),
        }
    }

    pub fn password_result(&mut self, ok: bool) -> Option<ServerChangeEffect> {
        let pending = match &self.state {
            ServerChangeState::AwaitingPassword { pending } => pending.clone(),
            _ => return None,
        };
        if ok {
            self.state = ServerChangeState::AwaitingRepairConfirm { pending };
            None
        } else {
            Some(ServerChangeEffect::Rejected(
                ServerChangeError::WrongPassword,
            ))
        }
    }

    pub fn confirm_repair(&mut self) -> Option<ServerChangeEffect> {
        let pending = match &self.state {
            ServerChangeState::AwaitingRepairConfirm { pending } => pending.clone(),
            _ => return None,
        };
        self.current = pending.clone();
        self.state = ServerChangeState::Applied {
            server: pending.clone(),
        };
        Some(ServerChangeEffect::ApplyServer {
            server: pending,
            requires_repair: true,
        })
    }

    pub fn cancel(&mut self) {
        if !matches!(self.state, ServerChangeState::Applied { .. }) {
            self.state = ServerChangeState::Idle;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionTest {
    pub ok: bool,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}

impl ConnectionTest {
    pub fn success(latency_ms: u64) -> Self {
        Self {
            ok: true,
            latency_ms: Some(latency_ms),
            error: None,
        }
    }

    pub fn failure(error: &str) -> Self {
        Self {
            ok: false,
            latency_ms: None,
            error: Some(error.to_string()),
        }
    }

    pub fn summary(&self) -> String {
        if self.ok {
            match self.latency_ms {
                Some(latency) => format!("Connected · {} ms", latency),
                None => "Connected".to_string(),
            }
        } else {
            match &self.error {
                Some(error) => format!("Cannot connect · {}", error),
                None => "Cannot connect".to_string(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_strips_scheme_path_and_case() {
        assert_eq!(
            normalize_server("  HTTPS://Example.COM/some/path  "),
            Some("example.com".to_string())
        );
        assert_eq!(
            normalize_server("6gs819xgsurr3.ouralink.cloud"),
            Some(DEFAULT_SERVER.to_string())
        );
        assert_eq!(
            normalize_server("192.168.1.20:8080"),
            Some("192.168.1.20:8080".to_string())
        );
        assert_eq!(
            normalize_server("localhost:3000"),
            Some("localhost:3000".to_string())
        );
    }

    #[test]
    fn normalize_rejects_invalid_addresses() {
        assert_eq!(normalize_server(""), None);
        assert_eq!(normalize_server("   "), None);
        assert_eq!(normalize_server("not a host"), None);
        assert_eq!(normalize_server("-bad.example.com"), None);
        assert_eq!(normalize_server("bad..example.com"), None);
        assert_eq!(normalize_server("example.com:99999"), None);
        assert_eq!(normalize_server("example.com:0"), None);
        assert_eq!(normalize_server("https://"), None);
    }

    #[test]
    fn base_url_uses_https_except_local_hosts() {
        assert_eq!(
            server_base_url(DEFAULT_SERVER),
            "https://6gs819xgsurr3.ouralink.cloud"
        );
        assert_eq!(
            server_base_url("192.168.1.20:8080"),
            "http://192.168.1.20:8080"
        );
        assert_eq!(server_base_url("localhost:3000"), "http://localhost:3000");
        assert_eq!(server_base_url("example.com"), "https://example.com");
    }

    #[test]
    fn begin_rejects_same_server() {
        let mut flow = ServerChangeFlow::new(DEFAULT_SERVER);
        assert_eq!(
            flow.begin("https://6gs819xgsurr3.ouralink.cloud/"),
            Some(ServerChangeEffect::Rejected(
                ServerChangeError::SameAsCurrent
            ))
        );
        assert_eq!(flow.state(), &ServerChangeState::Idle);
    }

    #[test]
    fn begin_rejects_invalid_server() {
        let mut flow = ServerChangeFlow::new(DEFAULT_SERVER);
        assert_eq!(
            flow.begin("not a host"),
            Some(ServerChangeEffect::Rejected(
                ServerChangeError::InvalidAddress
            ))
        );
        assert_eq!(flow.state(), &ServerChangeState::Idle);
    }

    #[test]
    fn password_gate_blocks_apply_until_verified() {
        let mut flow = ServerChangeFlow::new(DEFAULT_SERVER);
        flow.begin("other.example.com");
        assert_eq!(
            flow.state(),
            &ServerChangeState::AwaitingPassword {
                pending: "other.example.com".to_string()
            }
        );
        assert_eq!(flow.confirm_repair(), None);
        assert_eq!(
            flow.submit_password(""),
            ServerChangeEffect::Rejected(ServerChangeError::EmptyPassword)
        );
        assert_eq!(
            flow.submit_password("secret123"),
            ServerChangeEffect::VerifyPassword {
                password: "secret123".to_string()
            }
        );
        assert_eq!(
            flow.password_result(false),
            Some(ServerChangeEffect::Rejected(
                ServerChangeError::WrongPassword
            ))
        );
        assert_eq!(
            flow.state(),
            &ServerChangeState::AwaitingPassword {
                pending: "other.example.com".to_string()
            }
        );
        assert_eq!(flow.confirm_repair(), None);
        assert_eq!(flow.password_result(true), None);
        assert_eq!(
            flow.state(),
            &ServerChangeState::AwaitingRepairConfirm {
                pending: "other.example.com".to_string()
            }
        );
    }

    #[test]
    fn confirm_applies_server_and_sets_repair_flag() {
        let mut flow = ServerChangeFlow::new(DEFAULT_SERVER);
        flow.begin("other.example.com");
        flow.submit_password("secret123");
        flow.password_result(true);
        assert_eq!(
            flow.confirm_repair(),
            Some(ServerChangeEffect::ApplyServer {
                server: "other.example.com".to_string(),
                requires_repair: true
            })
        );
        assert_eq!(flow.current(), "other.example.com");
        assert_eq!(
            flow.state(),
            &ServerChangeState::Applied {
                server: "other.example.com".to_string()
            }
        );
    }

    #[test]
    fn cancel_returns_to_idle_without_applying() {
        let mut flow = ServerChangeFlow::new(DEFAULT_SERVER);
        flow.begin("other.example.com");
        flow.submit_password("secret123");
        flow.password_result(true);
        flow.cancel();
        assert_eq!(flow.state(), &ServerChangeState::Idle);
        assert_eq!(flow.current(), DEFAULT_SERVER);
        assert_eq!(flow.confirm_repair(), None);
    }

    #[test]
    fn reset_to_default_goes_through_same_gate() {
        let mut flow = ServerChangeFlow::new("other.example.com");
        flow.begin_reset_to_default();
        assert_eq!(
            flow.state(),
            &ServerChangeState::AwaitingPassword {
                pending: DEFAULT_SERVER.to_string()
            }
        );
        flow.submit_password("secret123");
        flow.password_result(true);
        assert_eq!(
            flow.confirm_repair(),
            Some(ServerChangeEffect::ApplyServer {
                server: DEFAULT_SERVER.to_string(),
                requires_repair: true
            })
        );
    }

    #[test]
    fn password_result_outside_flow_is_ignored() {
        let mut flow = ServerChangeFlow::new(DEFAULT_SERVER);
        assert_eq!(flow.password_result(true), None);
        assert_eq!(flow.state(), &ServerChangeState::Idle);
    }

    #[test]
    fn connection_test_summaries() {
        assert_eq!(ConnectionTest::success(42).summary(), "Connected · 42 ms");
        assert_eq!(
            ConnectionTest::failure("timed out").summary(),
            "Cannot connect · timed out"
        );
    }
}
