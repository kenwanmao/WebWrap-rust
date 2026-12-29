//! 打包器 GUI 的 Tauri 命令。

use crate::pack::{self, PackOutcome, PackParams};
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_dialog::DialogExt;

#[derive(Serialize)]
pub struct Meta {
    pub version: String,
    pub product: String,
}

#[tauri::command]
pub fn app_meta() -> Meta {
    Meta {
        version: env!("CARGO_PKG_VERSION").to_string(),
        product: "WebWrap".to_string(),
    }
}

fn path_to_string(p: Option<tauri_plugin_dialog::FilePath>) -> Option<String> {
    p.and_then(|f| f.into_path().ok()).map(|b| b.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn pick_folder(app: AppHandle) -> Option<String> {
    path_to_string(app.dialog().file().blocking_pick_folder())
}

#[tauri::command]
pub fn pick_save_path(app: AppHandle, default_name: String) -> Option<String> {
    path_to_string(
        app.dialog()
            .file()
            .add_filter("可执行文件", &["exe"])
            .set_file_name(&default_name)
            .blocking_save_file(),
    )
}

#[tauri::command]
pub fn pick_splash(app: AppHandle) -> Option<String> {
    path_to_string(
        app.dialog()
            .file()
            .add_filter("图片（PNG/JPG）", &["png", "jpg", "jpeg"])
            .blocking_pick_file(),
    )
}

#[tauri::command]
pub fn pick_html_file(app: AppHandle) -> Option<String> {
    path_to_string(
        app.dialog()
            .file()
            .add_filter("HTML 网页", &["html", "htm"])
            .blocking_pick_file(),
    )
}

#[tauri::command]
pub fn pick_icon(app: AppHandle) -> Option<String> {
    path_to_string(
        app.dialog()
            .file()
            .add_filter("程序图标（ICO/PNG）", &["ico", "png"])
            .blocking_pick_file(),
    )
}

/// 本地图片预览（图标 / 启动图）：返回 data URI；无法解码时返回 None
#[tauri::command]
pub fn file_preview(path: String) -> Option<String> {
    let p = std::path::Path::new(&path);
    let ext = p.extension()?.to_str()?.to_ascii_lowercase();
    let data = std::fs::read(p).ok()?;
    if data.len() > 8_000_000 {
        return None;
    }
    let (mime, bytes) = match ext.as_str() {
        // 预览也做尺寸上限：大图先缩到 512 内再转 data URI，避免界面被几千万像素拖慢
        "png" => ("image/png", crate::icon::png_preview(&data, 512).unwrap_or(data)),
        "jpg" | "jpeg" => ("image/jpeg", data),
        // ico 只有 PNG 压缩图像能直接预览，其他取不到就显示占位图标
        "ico" => ("image/png", crate::icon::ico_best_png(&data)?),
        _ => return None,
    };
    Some(format!(
        "data:{mime};base64,{}",
        crate::crypto::b64_encode(&bytes)
    ))
}

#[derive(Serialize)]
pub struct PathInfo {
    pub kind: String,
}

/// 路径探测：供拖拽 / 粘贴导入分流（dir / html / file / missing）
#[tauri::command]
pub fn path_info(path: String) -> PathInfo {
    let p = std::path::Path::new(&path);
    let kind = if p.is_dir() {
        "dir"
    } else if p.is_file() {
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "html" || ext == "htm" {
            "html"
        } else {
            "file"
        }
    } else {
        "missing"
    };
    PathInfo { kind: kind.into() }
}

/// 原生剪贴板读取：资源管理器复制的文件夹路径（CF_HDROP 优先）或路径文本
#[tauri::command]
pub fn clipboard_paths() -> Vec<String> {
    crate::clipboard::clipboard_paths()
}

#[tauri::command]
pub fn scan_entries(dir: String) -> Vec<String> {
    pack::list_html_candidates(&dir)
}

#[tauri::command]
pub fn page_title(dir: String, entry: String) -> Option<String> {
    let p = std::path::Path::new(&dir).join(&entry);
    if !p.is_file() {
        return None;
    }
    pack::extract_title(&p)
}

#[tauri::command]
pub fn desktop_dir() -> Option<String> {
    dirs::desktop_dir().map(|p| p.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn pack_cmd(app: AppHandle, params: PackParams) -> Result<PackOutcome, String> {
    let emitter = app.clone();
    let progress = move |msg: &str, done: usize, total: usize| {
        let _ = emitter.emit(
            "pack-progress",
            serde_json::json!({ "message": msg, "done": done, "total": total }),
        );
    };
    pack::pack(&params, &progress)
}
