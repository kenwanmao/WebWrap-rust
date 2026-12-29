//! 追加到产物 exe 末尾的载荷格式：
//! [原 exe 字节][zip 载荷（可选加密）][config JSON][trailer]
//! trailer = magic(4) + zip_len u32le + config_len u32le + version u32le + reserved u32le，共 20 字节

use serde::{Deserialize, Serialize};

pub const TRAILER_MAGIC: &[u8; 4] = b"WWR1";
pub const FORMAT_VERSION: u32 = 1;
pub const TRAILER_SIZE: usize = 20;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct WrapConfig {
    pub v: u32,
    /// "local" | "url"
    pub mode: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub entry: String,
    #[serde(default)]
    pub title: String,
    #[serde(default = "default_width")]
    pub width: f64,
    #[serde(default = "default_height")]
    pub height: f64,
    #[serde(default)]
    pub fullscreen: bool,
    /// 启动时最大化窗口（旧产物缺省为不最大化；与 fullscreen 同时为 true 时全屏优先）
    #[serde(default)]
    pub maximized: bool,
    /// 是否允许用户拖拽调整窗口大小（旧产物缺省为允许）
    #[serde(default = "default_true")]
    pub resizable: bool,
    /// 启动图 data URI（image/png 或 image/jpeg），空字符串表示无
    #[serde(default)]
    pub splash: String,
    /// zip 载荷是否加密
    #[serde(default)]
    pub enc: bool,
    #[serde(default)]
    pub salt: String,
    #[serde(default)]
    pub nonce: String,
}

fn default_width() -> f64 {
    1200.0
}
fn default_height() -> f64 {
    800.0
}
fn default_true() -> bool {
    true
}

pub struct SelfPayload {
    pub config: WrapConfig,
    pub zip: Vec<u8>,
}

pub fn build_blob(config_json: &[u8], zip: &[u8]) -> Result<Vec<u8>, String> {
    let total = zip.len() + config_json.len() + TRAILER_SIZE;
    if zip.len() > u32::MAX as usize
        || config_json.len() > u32::MAX as usize
        || total > u32::MAX as usize
    {
        return Err("载荷超过 4GB 上限".into());
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(zip);
    out.extend_from_slice(config_json);
    out.extend_from_slice(TRAILER_MAGIC);
    out.extend_from_slice(&(zip.len() as u32).to_le_bytes());
    out.extend_from_slice(&(config_json.len() as u32).to_le_bytes());
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    Ok(out)
}

/// 从完整文件字节尾部提取载荷
pub fn extract_tail(file_bytes: &[u8]) -> Option<SelfPayload> {
    let end = file_bytes.len();
    if end < TRAILER_SIZE + 16 {
        return None;
    }
    let t = &file_bytes[end - TRAILER_SIZE..];
    if &t[0..4] != TRAILER_MAGIC {
        return None;
    }
    let zip_len = u32::from_le_bytes(t[4..8].try_into().ok()?) as usize;
    let cfg_len = u32::from_le_bytes(t[8..12].try_into().ok()?) as usize;
    let zip_total = zip_len
        .checked_add(cfg_len)
        .and_then(|v| v.checked_add(TRAILER_SIZE));
    match zip_total {
        Some(n) if n <= end => {}
        _ => return None,
    }
    let zip_start = end - TRAILER_SIZE - cfg_len - zip_len;
    let cfg_start = end - TRAILER_SIZE - cfg_len;
    let zip = file_bytes[zip_start..cfg_start].to_vec();
    let config: WrapConfig = serde_json::from_slice(&file_bytes[cfg_start..end - TRAILER_SIZE]).ok()?;
    if config.v != FORMAT_VERSION {
        return None;
    }
    Some(SelfPayload { config, zip })
}
