use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use std::io::Read;
use std::process::Command;
use std::time::Duration;

/// Build a `std::process::Command` that never flashes a console/terminal window on Windows.
pub fn no_window_command(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Pure-Rust HTTPS/HTTP agent (rustls + webpki-roots, zero external `curl`, zero console flash).
pub fn http_agent(connect_secs: u64, read_secs: u64) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(connect_secs))
        .timeout_read(Duration::from_secs(read_secs))
        .timeout_write(Duration::from_secs(read_secs))
        .user_agent(concat!("MiD/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// Pure-Rust HTTPS/HTTP agent with redirects disabled (e.g. zero-API-quota GitHub `releases/latest` check).
pub fn http_agent_no_redirects(connect_secs: u64, read_secs: u64) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(connect_secs))
        .timeout_read(Duration::from_secs(read_secs))
        .timeout_write(Duration::from_secs(read_secs))
        .redirects(0)
        .user_agent(concat!("MiD/", env!("CARGO_PKG_VERSION")))
        .build()
}

pub fn basic_auth_header(user: &str, pass: &str) -> String {
    let raw = format!("{}:{}", user, pass);
    format!("Basic {}", B64.encode(raw.as_bytes()))
}

pub fn read_response_bytes(resp: ureq::Response) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    resp.into_reader()
        .take(256 * 1024 * 1024)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Failed reading HTTP response body: {}", e))?;
    Ok(buf)
}

pub fn read_response_string(resp: ureq::Response) -> Result<String, String> {
    let bytes = read_response_bytes(resp)?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}
