use crate::i18n::LanguagePref;
use crate::theme::ThemePref;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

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
}

fn default_true() -> bool {
    true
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
            if let Ok(cfg) = serde_json::from_str(&content) {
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
        self.save();
    }
}
