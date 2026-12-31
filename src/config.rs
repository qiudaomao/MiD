use crate::i18n::LanguagePref;
use crate::theme::ThemePref;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SyncMode {
    #[default]
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "webdav")]
    WebDav,
    #[serde(rename = "git")]
    Git,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SyncConfig {
    #[serde(default)]
    pub mode: SyncMode,
    #[serde(default)]
    pub webdav_url: String,
    #[serde(default)]
    pub webdav_user: String,
    /// Stored strictly on the local machine — never written to `<vault>/.mid/config.json`.
    #[serde(default)]
    pub webdav_password: String,
    /// Optional end-to-end encryption (content + filename) for WebDAV sync.
    #[serde(default)]
    pub webdav_e2ee: bool,
    /// End-to-end encryption passphrase stored strictly on the local machine (never synced to `.mid/`).
    #[serde(default)]
    pub webdav_e2ee_passphrase: String,
    #[serde(default)]
    pub git_remote: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AiConfig {
    #[serde(default = "default_ai_base_url")]
    pub base_url: String,
    /// Stored strictly on the local machine — never written to `<vault>/.mid/config.json`.
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_ai_model")]
    pub model: String,
}

fn default_ai_base_url() -> String {
    "https://api.openai.com/v1".to_string()
}

fn default_ai_model() -> String {
    "gpt-4o-mini".to_string()
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            base_url: default_ai_base_url(),
            api_key: String::new(),
            model: default_ai_model(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HttpConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_http_bind")]
    pub bind: String,
    /// Optional API Bearer token stored strictly on this machine (never synced to `.mid/`).
    #[serde(default)]
    pub token: String,
    /// Enable the built-in browser WebUI served at `/` on the same HTTP port.
    #[serde(default = "default_true")]
    pub webui_enabled: bool,
    /// Optional login username for WebUI (stored strictly on this machine, never synced to `.mid/`).
    #[serde(default)]
    pub webui_username: String,
    /// Login password for WebUI (stored strictly on this machine, never synced to `.mid/`).
    #[serde(default)]
    pub webui_password: String,
}

fn default_http_bind() -> String {
    "127.0.0.1:3927".to_string()
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            bind: default_http_bind(),
            token: String::new(),
            webui_enabled: true,
            webui_username: String::new(),
            webui_password: String::new(),
        }
    }
}

/// Machine-local secrets per vault (persisted ONLY in OS local app config, never synced into `.mid/`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LocalVaultSecrets {
    #[serde(default)]
    pub webdav_password: String,
    #[serde(default)]
    pub webdav_e2ee_passphrase: String,
    #[serde(default)]
    pub ai_api_key: String,
}

/// Shareable vault-level configuration stored inside `<vault>/.mid/config.json`.
/// Intentionally contains ZERO secrets (no `api_key`, no `webdav_password`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VaultMidConfig {
    #[serde(default = "default_assets_folder")]
    pub assets_folder: String,
    #[serde(default)]
    pub hidden_patterns: Vec<String>,
    #[serde(default)]
    pub sync_mode: SyncMode,
    #[serde(default)]
    pub webdav_url: String,
    #[serde(default)]
    pub webdav_user: String,
    #[serde(default)]
    pub webdav_e2ee: bool,
    #[serde(default)]
    pub git_remote: String,
    #[serde(default = "default_ai_base_url")]
    pub ai_base_url: String,
    #[serde(default = "default_ai_model")]
    pub ai_model: String,
}

fn default_assets_folder() -> String {
    "assets".to_string()
}

impl Default for VaultMidConfig {
    fn default() -> Self {
        Self {
            assets_folder: default_assets_folder(),
            hidden_patterns: Vec::new(),
            sync_mode: SyncMode::Off,
            webdav_url: String::new(),
            webdav_user: String::new(),
            webdav_e2ee: false,
            git_remote: String::new(),
            ai_base_url: default_ai_base_url(),
            ai_model: default_ai_model(),
        }
    }
}

/// Detect a friendly default name for this computer (macOS ComputerName / hostname / Windows COMPUTERNAME).
pub fn default_device_name() -> String {
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = crate::http_client::no_window_command("scutil")
            .args(["--get", "ComputerName"])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return s;
                }
            }
        }
    }
    if let Ok(name) = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(out) = crate::http_client::no_window_command("hostname").arg("-s").output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return s;
            }
        }
    }
    "MiD-Device".to_string()
}

/// Convert a device name into a safe filename slug (e.g. `"My MacBook Pro"` -> `"my-macbook-pro"`).
pub fn sanitize_device_slug(name: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    let clean = slug.trim_matches('-').to_string();
    if clean.is_empty() {
        "local".to_string()
    } else {
        clean
    }
}

/// Ensure `<vault>/.mid/` exists along with `.mid/.gitignore` excluding machine-local sync states & secrets.
pub fn ensure_mid_dir(vault_root: &Path) -> PathBuf {
    let mid_dir = vault_root.join(".mid");
    let _ = fs::create_dir_all(&mid_dir);
    let gitignore = mid_dir.join(".gitignore");
    if !gitignore.exists() {
        let _ = fs::write(
            &gitignore,
            "# Machine-local MiD files (never committed)\nconfig.json\nsync-state*.json\n*.local.json\n",
        );
    }
    mid_dir
}

impl VaultMidConfig {
    pub fn path_for_vault(vault_root: &Path) -> PathBuf {
        vault_root.join(".mid").join("config.json")
    }

    pub fn load(vault_root: &Path) -> Option<Self> {
        let raw = fs::read_to_string(Self::path_for_vault(vault_root)).ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub fn save(&self, vault_root: &Path) {
        let mid_dir = ensure_mid_dir(vault_root);
        let path = mid_dir.join("config.json");
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppConfig {
    pub last_vault: Option<PathBuf>,
    #[serde(default)]
    pub recent_vaults: Vec<PathBuf>,
    #[serde(default)]
    pub assets_folders: HashMap<String, String>,
    #[serde(default)]
    pub theme_pref: ThemePref,
    #[serde(default = "default_true")]
    pub dark_mode: bool,
    #[serde(default = "default_true")]
    pub vim_enabled: bool,
    #[serde(default)]
    pub language_pref: LanguagePref,
    #[serde(default = "default_left_sidebar_width")]
    pub left_sidebar_width: f32,
    #[serde(default = "default_right_sidebar_width")]
    pub right_sidebar_width: f32,
    /// Friendly name of this machine (shown in Git commit messages, WebDAV device heartbeats, and conflict modals).
    #[serde(default = "default_device_name")]
    pub device_name: String,
    /// Wildcard patterns hidden from the sidebar tree (synced via `<vault>/.mid/config.json`).
    #[serde(default)]
    pub hidden_patterns: Vec<String>,
    #[serde(default)]
    pub sync: SyncConfig,
    #[serde(default)]
    pub ai: AiConfig,
    /// Local HTTP + Streamable MCP API server configuration (stored strictly on this machine).
    #[serde(default)]
    pub http: HttpConfig,
    /// Per-vault local secrets (`api_key`, `webdav_password`) stored ONLY on this machine.
    #[serde(default)]
    pub vault_secrets: HashMap<String, LocalVaultSecrets>,
}

fn default_true() -> bool {
    true
}

fn default_left_sidebar_width() -> f32 {
    272.0
}

fn default_right_sidebar_width() -> f32 {
    268.0
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            last_vault: None,
            recent_vaults: Vec::new(),
            assets_folders: HashMap::new(),
            theme_pref: ThemePref::System,
            dark_mode: true,
            vim_enabled: true,
            language_pref: LanguagePref::System,
            left_sidebar_width: default_left_sidebar_width(),
            right_sidebar_width: default_right_sidebar_width(),
            device_name: default_device_name(),
            hidden_patterns: Vec::new(),
            sync: SyncConfig::default(),
            ai: AiConfig::default(),
            http: HttpConfig::default(),
            vault_secrets: HashMap::new(),
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        base.join("MiD").join("config.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = serde_json::from_str::<Self>(&content) {
                if cfg.device_name.trim().is_empty() {
                    cfg.device_name = default_device_name();
                }
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }

    pub fn effective_device_name(&self) -> String {
        let trimmed = self.device_name.trim();
        if trimmed.is_empty() {
            default_device_name()
        } else {
            trimmed.to_string()
        }
    }

    /// Load shareable vault settings from `<vault>/.mid/config.json` and combine them with
    /// machine-local secrets (`webdav_password`, `ai_api_key`) stored only on this computer.
    pub fn load_vault_settings(&mut self, vault_root: &Path) {
        let key = vault_root.to_string_lossy().to_string();
        if let Some(vc) = VaultMidConfig::load(vault_root) {
            self.assets_folders
                .insert(key.clone(), vc.assets_folder.clone());
            self.hidden_patterns = vc.hidden_patterns;
            self.sync.mode = vc.sync_mode;
            self.sync.webdav_url = vc.webdav_url;
            self.sync.webdav_user = vc.webdav_user;
            self.sync.webdav_e2ee = vc.webdav_e2ee;
            self.sync.git_remote = vc.git_remote;
            self.ai.base_url = vc.ai_base_url;
            self.ai.model = vc.ai_model;
        }
        if let Some(sec) = self.vault_secrets.get(&key) {
            if !sec.webdav_password.is_empty() {
                self.sync.webdav_password = sec.webdav_password.clone();
            }
            if !sec.webdav_e2ee_passphrase.is_empty() {
                self.sync.webdav_e2ee_passphrase = sec.webdav_e2ee_passphrase.clone();
            }
            if !sec.ai_api_key.is_empty() {
                self.ai.api_key = sec.ai_api_key.clone();
            }
        }
    }

    /// Persist shareable non-secret vault settings into `<vault>/.mid/config.json`, while keeping
    /// `webdav_password`, `ai_api_key`, and `device_name` strictly in local machine config.
    pub fn save_vault_settings(&mut self, vault_root: &Path) {
        let key = vault_root.to_string_lossy().to_string();
        let assets_folder = self.assets_folder_for(&vault_root.to_path_buf());
        let vc = VaultMidConfig {
            assets_folder,
            hidden_patterns: self.hidden_patterns.clone(),
            sync_mode: self.sync.mode,
            webdav_url: self.sync.webdav_url.clone(),
            webdav_user: self.sync.webdav_user.clone(),
            webdav_e2ee: self.sync.webdav_e2ee,
            git_remote: self.sync.git_remote.clone(),
            ai_base_url: self.ai.base_url.clone(),
            ai_model: self.ai.model.clone(),
        };
        vc.save(vault_root);

        self.vault_secrets.insert(
            key,
            LocalVaultSecrets {
                webdav_password: self.sync.webdav_password.clone(),
                webdav_e2ee_passphrase: self.sync.webdav_e2ee_passphrase.clone(),
                ai_api_key: self.ai.api_key.clone(),
            },
        );
        self.save();
    }

    pub fn set_last_vault(&mut self, vault: PathBuf) {
        self.recent_vaults.retain(|p| p != &vault);
        self.recent_vaults.insert(0, vault.clone());
        self.recent_vaults.truncate(10);
        self.last_vault = Some(vault);
        self.save();
    }

    pub fn assets_folder_for(&self, vault: &PathBuf) -> String {
        let key = vault.to_string_lossy().to_string();
        self.assets_folders
            .get(&key)
            .cloned()
            .unwrap_or_else(|| "assets".to_string())
    }

    pub fn set_assets_folder_for(&mut self, vault: &PathBuf, rel_or_abs: String) {
        let key = vault.to_string_lossy().to_string();
        self.assets_folders.insert(key, rel_or_abs);
        self.save_vault_settings(vault);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_mid_config_never_writes_local_secrets() {
        let tmp = std::env::temp_dir().join(format!("mid_cfg_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();

        let mut cfg = AppConfig::default();
        cfg.device_name = "My MacBook Pro".to_string();
        cfg.hidden_patterns = vec!["*.tmp".to_string(), "_*".to_string()];
        cfg.sync.mode = SyncMode::WebDav;
        cfg.sync.webdav_url = "https://dav.example.com/notes".to_string();
        cfg.sync.webdav_user = "alice".to_string();
        cfg.sync.webdav_password = "SUPER_SECRET_DAV_PASS".to_string();
        cfg.sync.webdav_e2ee = true;
        cfg.sync.webdav_e2ee_passphrase = "SUPER_SECRET_E2EE_PASS".to_string();
        cfg.ai.base_url = "https://api.openai.com/v1".to_string();
        cfg.ai.api_key = "sk-SUPER_SECRET_API_KEY".to_string();
        cfg.ai.model = "gpt-4o".to_string();

        // Save vault settings -> .mid/config.json must NOT contain any secret
        let vc = VaultMidConfig {
            assets_folder: "assets".to_string(),
            hidden_patterns: cfg.hidden_patterns.clone(),
            sync_mode: cfg.sync.mode,
            webdav_url: cfg.sync.webdav_url.clone(),
            webdav_user: cfg.sync.webdav_user.clone(),
            webdav_e2ee: cfg.sync.webdav_e2ee,
            git_remote: cfg.sync.git_remote.clone(),
            ai_base_url: cfg.ai.base_url.clone(),
            ai_model: cfg.ai.model.clone(),
        };
        vc.save(&tmp);

        let raw = fs::read_to_string(tmp.join(".mid/config.json")).unwrap();
        assert!(raw.contains("https://dav.example.com/notes"));
        assert!(raw.contains("gpt-4o"));
        assert!(!raw.contains("SUPER_SECRET_DAV_PASS"));
        assert!(!raw.contains("SUPER_SECRET_E2EE_PASS"));
        assert!(!raw.contains("sk-SUPER_SECRET_API_KEY"));
        assert!(tmp.join(".mid/.gitignore").exists());
        assert_eq!(sanitize_device_slug(&cfg.device_name), "my-macbook-pro");

        let _ = fs::remove_dir_all(&tmp);
    }
}
