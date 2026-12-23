use crate::http_client::{http_agent, http_agent_no_redirects, no_window_command};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const GITHUB_REPO: &str = "qiudaomao/MiD";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheck {
    UpToDate { current: String },
    Available { current: String, latest: String, download_url: String },
}

#[derive(Clone, Debug)]
pub struct InstallResult {
    pub version: String,
    pub target_path: PathBuf,
    pub restart_required: bool,
}

/// Parse a semantic version string like `"v0.3.1"` or `"0.3.1"` into `(major, minor, patch)`.
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw
        .trim()
        .trim_start_matches('v')
        .trim_start_matches('V')
        .split('-')
        .next()?
        .split('+')
        .next()?;
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

/// Returns `true` if `latest` is strictly newer than `current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => false,
    }
}

/// Extract the release tag from GitHub's HTTP `302 Found` redirect headers for
/// `https://github.com/{owner}/{repo}/releases/latest` (ZERO `api.github.com` quota used!).
pub fn parse_release_tag_from_headers(headers: &str) -> Option<String> {
    for line in headers.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("location:") {
            let orig_val = line[line.len() - rest.len()..].trim();
            if let Some(after_tag) = orig_val.split("/releases/tag/").nth(1) {
                let tag = after_tag
                    .split(['?', '#', '/'])
                    .next()
                    .unwrap_or("")
                    .trim();
                if !tag.is_empty() {
                    return Some(tag.to_string());
                }
            }
        }
    }
    None
}

/// Deterministic platform release archive filename (downloaded directly from github.com, zero API quota).
pub fn release_asset_name() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "MiD-macos-arm64.tar.gz"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "MiD-macos-x86_64.tar.gz"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "mid-cli-linux-x86_64.tar.gz"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "mid-cli-linux-aarch64.tar.gz"
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "MiD-windows-x86_64.zip"
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "windows", target_arch = "x86_64"),
    )))]
    {
        "mid-cli-linux-x86_64.tar.gz"
    }
}

pub fn release_download_url(repo: &str, tag: &str, asset: &str) -> String {
    format!("https://github.com/{}/releases/download/{}/{}", repo, tag, asset)
}

/// Check for the latest MiD release using a single lightweight `HEAD` request to
/// `https://github.com/{repo}/releases/latest` — **zero GitHub REST API rate-limit usage**!
pub fn check_for_update() -> Result<UpdateCheck, String> {
    check_for_update_repo(GITHUB_REPO, CURRENT_VERSION)
}

pub fn check_for_update_repo(repo: &str, current_version: &str) -> Result<UpdateCheck, String> {
    let url = format!("https://github.com/{}/releases/latest", repo);
    let agent = http_agent_no_redirects(8, 15);
    let resp = match agent.head(&url).call() {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(ureq::Error::Transport(t)) => return Err(format!("Update check failed: {}", t)),
    };

    let location_hdr = resp
        .header("location")
        .or_else(|| resp.header("Location"))
        .map(|v| format!("location: {}\r\n", v))
        .unwrap_or_default();
    let Some(latest_tag) = parse_release_tag_from_headers(&location_hdr) else {
        // No releases published yet -> treat as up to date cleanly
        return Ok(UpdateCheck::UpToDate {
            current: current_version.to_string(),
        });
    };

    if is_newer_version(current_version, &latest_tag) {
        let download_url = release_download_url(repo, &latest_tag, release_asset_name());
        Ok(UpdateCheck::Available {
            current: current_version.to_string(),
            latest: latest_tag,
            download_url,
        })
    } else {
        Ok(UpdateCheck::UpToDate {
            current: current_version.to_string(),
        })
    }
}

/// Download the release asset for `tag` directly from `github.com/releases/download/...`
/// (zero API quota) and atomically install over the current GUI app bundle or CLI binary.
pub fn download_and_install_update(tag: &str, is_gui_binary: bool) -> Result<InstallResult, String> {
    let asset = release_asset_name();
    let url = release_download_url(GITHUB_REPO, tag, asset);
    let work_dir = std::env::temp_dir().join(format!("mid_update_{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&work_dir).map_err(|e| e.to_string())?;
    let archive_path = work_dir.join(asset);

    let agent = http_agent(15, 180);
    let resp = agent.get(&url).call().map_err(|e| {
        let _ = fs::remove_dir_all(&work_dir);
        format!("Failed downloading {}: {}", url, e)
    })?;
    let mut reader = resp.into_reader();
    let mut out_file = fs::File::create(&archive_path).map_err(|e| {
        let _ = fs::remove_dir_all(&work_dir);
        e.to_string()
    })?;
    io::copy(&mut reader, &mut out_file).map_err(|e| {
        let _ = fs::remove_dir_all(&work_dir);
        format!("Failed saving update archive: {}", e)
    })?;
    drop(out_file);

    let extract_dir = work_dir.join("extracted");
    fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;

    let extract_res = if asset.ends_with(".tar.gz") {
        no_window_command("tar")
            .args([
                "-xzf",
                &archive_path.to_string_lossy(),
                "-C",
                &extract_dir.to_string_lossy(),
            ])
            .output()
            .map_err(|e| format!("Failed invoking tar: {}", e))
    } else {
        #[cfg(target_os = "windows")]
        {
            no_window_command("powershell")
                .args([
                    "-NoProfile",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    &format!(
                        "Expand-Archive -Path '{}' -DestinationPath '{}' -Force",
                        archive_path.display(),
                        extract_dir.display()
                    ),
                ])
                .output()
                .map_err(|e| format!("Failed invoking powershell: {}", e))
        }
        #[cfg(not(target_os = "windows"))]
        {
            no_window_command("unzip")
                .args([
                    "-o",
                    &archive_path.to_string_lossy(),
                    "-d",
                    &extract_dir.to_string_lossy(),
                ])
                .output()
                .map_err(|e| format!("Failed invoking unzip: {}", e))
        }
    }?;

    if !extract_res.status.success() {
        let _ = fs::remove_dir_all(&work_dir);
        return Err(format!(
            "Failed extracting release archive: {}",
            String::from_utf8_lossy(&extract_res.stderr).trim()
        ));
    }

    let exe_path = std::env::current_exe()
        .and_then(|p| fs::canonicalize(&p).or(Ok(p)))
        .map_err(|e| format!("Cannot locate current executable: {}", e))?;

    let install_res = install_extracted(&extract_dir, &exe_path, tag, is_gui_binary);
    let _ = fs::remove_dir_all(&work_dir);
    install_res
}

fn find_file_recursive(root: &Path, target_name: &str) -> Option<PathBuf> {
    for entry in walkdir::WalkDir::new(root).into_iter().flatten() {
        if entry.file_name().to_string_lossy() == target_name {
            return Some(entry.path().to_path_buf());
        }
    }
    None
}

fn install_extracted(
    extract_dir: &Path,
    exe_path: &Path,
    tag: &str,
    is_gui_binary: bool,
) -> Result<InstallResult, String> {
    #[cfg(target_os = "macos")]
    {
        // If running inside a `.app` bundle (e.g. `/Applications/MiD.app/Contents/MacOS/mid`),
        // replace the whole `.app` bundle atomically so both `mid` and `mid-cli` update together!
        if let Some(app_bundle) = exe_path
            .ancestors()
            .find(|p| p.extension().and_then(|s| s.to_str()) == Some("app"))
        {
            if let Some(new_app) = find_file_recursive(extract_dir, "MiD.app") {
                let backup = app_bundle.with_extension("app.old");
                let _ = fs::remove_dir_all(&backup);
                fs::rename(app_bundle, &backup)
                    .map_err(|e| format!("Failed backing up {}: {}", app_bundle.display(), e))?;
                let mv = no_window_command("mv")
                    .arg(&new_app)
                    .arg(app_bundle)
                    .output()
                    .map_err(|e| e.to_string())?;
                if !mv.status.success() {
                    let _ = fs::rename(&backup, app_bundle);
                    return Err(format!(
                        "Failed installing MiD.app: {}",
                        String::from_utf8_lossy(&mv.stderr).trim()
                    ));
                }
                let _ = fs::remove_dir_all(&backup);
                let _ = no_window_command("xattr").args(["-cr"]).arg(app_bundle).output();
                let _ = no_window_command("codesign")
                    .args(["--force", "--deep", "--sign", "-"])
                    .arg(app_bundle)
                    .output();
                return Ok(InstallResult {
                    version: tag.to_string(),
                    target_path: app_bundle.to_path_buf(),
                    restart_required: true,
                });
            }
        }
    }

    // Standalone binary update (`mid-cli`, `mid`, `mid.exe`, `mid-cli.exe`)
    let bin_name = if cfg!(target_os = "windows") {
        if is_gui_binary {
            "mid.exe"
        } else {
            "mid-cli.exe"
        }
    } else if is_gui_binary {
        "mid"
    } else {
        "mid-cli"
    };

    let new_bin = find_file_recursive(extract_dir, bin_name)
        .ok_or_else(|| format!("Binary '{}' not found inside release archive", bin_name))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&new_bin, fs::Permissions::from_mode(0o755));
        let staged = exe_path.with_extension("mid_new");
        fs::copy(&new_bin, &staged)
            .map_err(|e| format!("Failed staging update at {}: {}", staged.display(), e))?;
        let _ = fs::set_permissions(&staged, fs::Permissions::from_mode(0o755));
        fs::rename(&staged, exe_path)
            .map_err(|e| format!("Failed replacing {}: {}", exe_path.display(), e))?;
    }

    #[cfg(target_os = "windows")]
    {
        let backup = exe_path.with_extension("exe.old");
        let _ = fs::remove_file(&backup);
        fs::rename(exe_path, &backup)
            .map_err(|e| format!("Failed renaming running exe: {}", e))?;
        if let Err(e) = fs::copy(&new_bin, exe_path) {
            let _ = fs::rename(&backup, exe_path);
            return Err(format!("Failed writing updated exe: {}", e));
        }
    }

    Ok(InstallResult {
        version: tag.to_string(),
        target_path: exe_path.to_path_buf(),
        restart_required: is_gui_binary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_redirect_tag_without_api_calls_and_compares_semver() {
        let headers = "HTTP/2 302 \r\nlocation: https://github.com/qiudaomao/MiD/releases/tag/v0.3.2\r\ncontent-type: text/html\r\n";
        let tag = parse_release_tag_from_headers(headers).unwrap();
        assert_eq!(tag, "v0.3.2");

        assert!(is_newer_version("0.3.0", "v0.3.1"));
        assert!(is_newer_version("0.3.9", "v0.10.0"));
        assert!(is_newer_version("0.3.0", "v1.0.0"));
        assert!(!is_newer_version("0.3.0", "v0.3.0"));
        assert!(!is_newer_version("0.4.0", "v0.3.9"));

        let dl = release_download_url("qiudaomao/MiD", "v0.3.2", "MiD-macos-arm64.tar.gz");
        assert_eq!(
            dl,
            "https://github.com/qiudaomao/MiD/releases/download/v0.3.2/MiD-macos-arm64.tar.gz"
        );
    }
}
