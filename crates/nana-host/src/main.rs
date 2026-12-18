use nana_core::{from_hex, media::LibraryAddRequest};
use nana_host::{build_router, HostConfig, HostState};
use std::{env, net::SocketAddr, process::ExitCode, sync::Arc};

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("pair") => pair_device(args.get(2)),
        Some("pairing-window") => pairing_window(),
        Some("reset-password") => reset_password(args.get(2)),
        Some("library-scan") => library_scan(),
        Some("library-status") => library_status(),
        Some("library-add") => library_add(args.get(2), args.get(3)),
        Some("youtube-key") => youtube_key(args.get(2)),
        Some("fcm-key") => fcm_key(args.get(2)),
        Some("tunnel-token") => tunnel_token(args.get(2)),
        Some("update-status") => update_status(),
        _ => serve().await,
    }
}

fn pair_device(encoded_key: Option<&String>) -> ExitCode {
    let encoded_key = match encoded_key {
        Some(value) => value,
        None => {
            eprintln!("usage: nana-host pair <device-public-key-hex>");
            return ExitCode::FAILURE;
        }
    };
    let public_key = match from_hex(encoded_key) {
        Some(bytes) => bytes,
        None => {
            eprintln!("invalid device public key");
            return ExitCode::FAILURE;
        }
    };
    let state = match open_state() {
        Ok(state) => state,
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::FAILURE;
        }
    };
    match state.add_paired_device(&public_key) {
        Ok(()) => {
            println!("paired device added");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}", error);
            ExitCode::FAILURE
        }
    }
}

fn pairing_window() -> ExitCode {
    let state = match open_state() {
        Ok(state) => state,
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::FAILURE;
        }
    };
    match state.open_pairing_window() {
        Ok(code) => {
            println!("{}", code);
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}", error);
            ExitCode::FAILURE
        }
    }
}

fn reset_password(username: Option<&String>) -> ExitCode {
    let username = match username {
        Some(value) => value,
        None => {
            eprintln!("usage: nana-host reset-password <username>");
            return ExitCode::FAILURE;
        }
    };
    let state = match open_state() {
        Ok(state) => state,
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::FAILURE;
        }
    };
    match state.issue_password_reset_code(username) {
        Some(code) => {
            println!("{}", code);
            ExitCode::SUCCESS
        }
        None => {
            eprintln!("account not found");
            ExitCode::FAILURE
        }
    }
}

fn library_scan() -> ExitCode {
    let state = match open_state() {
        Ok(state) => state,
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::FAILURE;
        }
    };
    let result = state.rescan_library();
    match serde_json::to_string(&result) {
        Ok(text) => {
            println!("{}", text);
            ExitCode::SUCCESS
        }
        Err(_) => ExitCode::FAILURE,
    }
}

fn library_status() -> ExitCode {
    let state = match open_state() {
        Ok(state) => state,
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::FAILURE;
        }
    };
    let status = state.library_status();
    match serde_json::to_string(&status) {
        Ok(text) => {
            println!("{}", text);
            ExitCode::SUCCESS
        }
        Err(_) => ExitCode::FAILURE,
    }
}

fn library_add(source: Option<&String>, mode: Option<&String>) -> ExitCode {
    let source = match source {
        Some(value) => value.clone(),
        None => {
            eprintln!("usage: nana-host library-add <path> [--move]");
            return ExitCode::FAILURE;
        }
    };
    let state = match open_state() {
        Ok(state) => state,
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::FAILURE;
        }
    };
    let request = LibraryAddRequest {
        source_path: source,
        move_file: mode.map(|value| value == "--move").unwrap_or(false),
    };
    match state.add_library_file(&request) {
        Some(file_id) => {
            println!("{}", file_id);
            ExitCode::SUCCESS
        }
        None => {
            eprintln!("library add failed");
            ExitCode::FAILURE
        }
    }
}

fn youtube_key(action: Option<&String>) -> ExitCode {
    let state = match open_state() {
        Ok(state) => state,
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::FAILURE;
        }
    };
    match action.map(String::as_str) {
        Some("set") => {
            let mut input = String::new();
            use std::io::Read;
            if std::io::stdin().read_to_string(&mut input).is_err() {
                eprintln!("could not read key from stdin");
                return ExitCode::FAILURE;
            }
            if state.set_youtube_api_key(input.trim()) {
                println!("youtube api key stored");
                ExitCode::SUCCESS
            } else {
                eprintln!("invalid youtube api key");
                ExitCode::FAILURE
            }
        }
        Some("status") => {
            if state.youtube_key_configured() {
                println!("configured");
            } else {
                println!("not configured");
            }
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("usage: nana-host youtube-key <set|status>");
            ExitCode::FAILURE
        }
    }
}

fn fcm_key(action: Option<&String>) -> ExitCode {
    let state = match open_state() {
        Ok(state) => state,
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::FAILURE;
        }
    };
    match action.map(String::as_str) {
        Some("set") => {
            let mut input = String::new();
            use std::io::Read;
            if std::io::stdin().read_to_string(&mut input).is_err() {
                eprintln!("could not read service account from stdin");
                return ExitCode::FAILURE;
            }
            if state.set_fcm_service_account(&input) {
                println!("fcm service account stored");
                ExitCode::SUCCESS
            } else {
                eprintln!("invalid fcm service account");
                ExitCode::FAILURE
            }
        }
        Some("status") => {
            if state.fcm_configured() {
                println!("configured");
            } else {
                println!("not configured");
            }
            ExitCode::SUCCESS
        }
        Some("clear") => {
            if state.clear_fcm_service_account() {
                println!("fcm service account removed");
                ExitCode::SUCCESS
            } else {
                eprintln!("fcm service account removal failed");
                ExitCode::FAILURE
            }
        }
        _ => {
            eprintln!("usage: nana-host fcm-key <set|status|clear>");
            ExitCode::FAILURE
        }
    }
}

fn tunnel_token(action: Option<&String>) -> ExitCode {
    let state = match open_state() {
        Ok(state) => state,
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::FAILURE;
        }
    };
    match action.map(String::as_str) {
        Some("set") => {
            let mut input = String::new();
            use std::io::Read;
            if std::io::stdin().read_to_string(&mut input).is_err() {
                eprintln!("could not read token from stdin");
                return ExitCode::FAILURE;
            }
            if state.set_tunnel_token(input.trim()) {
                println!("tunnel token stored");
                ExitCode::SUCCESS
            } else {
                eprintln!("invalid tunnel token");
                ExitCode::FAILURE
            }
        }
        Some("status") => {
            if state.tunnel_token_configured() {
                println!("configured");
            } else {
                println!("not configured");
            }
            ExitCode::SUCCESS
        }
        Some("clear") => {
            if state.clear_tunnel_token() {
                println!("tunnel token removed");
                ExitCode::SUCCESS
            } else {
                eprintln!("tunnel token removal failed");
                ExitCode::FAILURE
            }
        }
        _ => {
            eprintln!("usage: nana-host tunnel-token <set|status|clear>");
            ExitCode::FAILURE
        }
    }
}

fn update_status() -> ExitCode {
    let state = match open_state() {
        Ok(state) => state,
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::FAILURE;
        }
    };
    match serde_json::to_string(&state.update_manifest()) {
        Ok(text) => {
            println!("{}", text);
            ExitCode::SUCCESS
        }
        Err(_) => ExitCode::FAILURE,
    }
}

async fn serve() -> ExitCode {
    let state = match open_state() {
        Ok(state) => Arc::new(state),
        Err(message) => {
            eprintln!("{}", message);
            return ExitCode::FAILURE;
        }
    };
    let bind = env::var("NANA_BIND").unwrap_or_else(|_| "127.0.0.1:8788".to_string());
    let addr: SocketAddr = match bind.parse() {
        Ok(addr) => addr,
        Err(_) => {
            eprintln!("invalid NANA_BIND value");
            return ExitCode::FAILURE;
        }
    };
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("bind failed: {}", error);
            return ExitCode::FAILURE;
        }
    };
    println!("nana-host listening on {}", addr);
    let app = build_router(state).into_make_service_with_connect_info::<SocketAddr>();
    match axum::serve(listener, app).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("server failed: {}", error);
            ExitCode::FAILURE
        }
    }
}

fn open_state() -> Result<HostState, String> {
    let db_path = env::var("NANA_DB").unwrap_or_else(|_| "nana-host.db".to_string());
    HostState::open(&db_path, HostConfig::default()).map_err(|error| error.to_string())
}
