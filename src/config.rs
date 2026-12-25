use obfstr::obfstr;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AccountConfig {
    pub email: String,
    pub password: String,
}

impl AccountConfig {
    pub fn is_valid(&self) -> bool {
        !self.email.trim().is_empty() && !self.password.is_empty()
    }
}

pub fn config_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
        .join("config.json")
}

pub fn load_account() -> Option<AccountConfig> {
    let raw = std::fs::read_to_string(config_path()).ok()?;
    let acc: AccountConfig = serde_json::from_str(&raw).ok()?;
    if acc.is_valid() {
        Some(acc)
    } else {
        None
    }
}

pub fn save_account(acc: &AccountConfig) -> Result<(), String> {
    let data = serde_json::to_string_pretty(acc).map_err(|e| e.to_string())?;
    std::fs::write(config_path(), data).map_err(|e| format!("Khong luu duoc config.json: {e}"))
}

pub fn base_url() -> String {
    obfstr!("https://yurigarden.moe").to_string()
}

pub fn api_url() -> String {
    obfstr!("https://api.yurigarden.moe/api").to_string()
}

pub fn cdn_url_prefix() -> String {
    obfstr!("https://cdn.yurigarden.moe/storage/v1/object/public/yuri-garden-store/").to_string()
}

pub fn discord_client_id() -> String {
    obfstr!("1535680216335384576").to_string()
}

pub fn default_user_agent() -> String {
    obfstr!(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, Gecko) Chrome/125.0.0.0 Safari/537.36"
    )
    .to_string()
}

pub fn base58_alphabet() -> String {
    obfstr!("123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz").to_string()
}

pub fn app_origin_header() -> String {
    obfstr!("https://yurigarden.com").to_string()
}

pub fn hook_js() -> String {
    obfstr!(
        r#"
window.capturedDecryptedPages = null;
function checkAndStorePages(obj) {
    if (!obj) return;
    if (obj.pages && Array.isArray(obj.pages)) {
        const realPages = obj.pages.filter(p => p && p.url && (p.url.includes("chapters/") || p.key));
        if (realPages.length > 0) {
            if (!window.capturedDecryptedPages || realPages.length > window.capturedDecryptedPages.length) {
                window.capturedDecryptedPages = obj.pages;
            }
        }
    }
}
try {
    const origParse = JSON.parse;
    JSON.parse = function(text, reviver) {
        const res = origParse.call(this, text, reviver);
        checkAndStorePages(res);
        return res;
    };
} catch(e) {}
try {
    const origResJson = Response.prototype.json;
    Response.prototype.json = async function() {
        const res = await origResJson.call(this);
        checkAndStorePages(res);
        return res;
    };
} catch(e) {}
"#
    )
    .to_string()
}
