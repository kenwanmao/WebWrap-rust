//! 渲染态原生文件桥接（仅本地内容模式启用）：为打包后的页面提供目录/文件选择与读写能力。
//! 远程网址模式不会注册这些命令，避免在线页面获得本地文件访问能力。

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

#[derive(Serialize)]
pub struct BridgeFile {
    pub name: String,
    pub rel: String,
    pub path: String,
    pub size: u64,
}

fn path_to_string(p: Option<tauri_plugin_dialog::FilePath>) -> Option<String> {
    p.and_then(|f| f.into_path().ok())
        .map(|b| b.to_string_lossy().into_owned())
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

fn is_bridge_office(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "docx" | "docm" | "dotx" | "dotm" | "xlsx" | "xlsm" | "xltx" | "xltm" | "pptx" | "pptm"
            | "potx" | "potm" | "ppsx" | "ppsm"
    )
}

/// 原生文件选择器：返回所选文件的绝对路径与大小。
#[tauri::command]
pub fn ww_pick_file(app: AppHandle) -> Option<BridgeFile> {
    let path = path_to_string(
        app.dialog()
            .file()
            .add_filter(
                "Office 文档 / 文本文件",
                &[
                    "docx", "docm", "dotx", "dotm", "xlsx", "xlsm", "xltx", "xltm", "pptx",
                    "pptm", "potx", "potm", "ppsx", "ppsm", "zip", "txt", "md", "csv", "log",
                    "json", "xml",
                ],
            )
            .blocking_pick_file(),
    )?;
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let name = file_name(&path);
    Some(BridgeFile {
        rel: name.clone(),
        path,
        name,
        size,
    })
}

/// 原生目录选择器：返回所选目录的绝对路径。
#[tauri::command]
pub fn ww_pick_directory(app: AppHandle) -> Option<String> {
    path_to_string(app.dialog().file().blocking_pick_folder())
}

/// 递归扫描目录内的 Office 文档（与页面规则一致：跳过隐藏与 ~$ 临时项，最多 500 个 / 20 层）。
#[tauri::command]
pub fn ww_scan_directory(dir: String) -> Result<Vec<BridgeFile>, String> {
    let root = PathBuf::from(&dir);
    if !root.is_dir() {
        return Err(format!("目录不存在或不是有效目录：{dir}"));
    }
    let mut out = Vec::new();
    walk(&root, &root, 0, &mut out)?;
    Ok(out)
}

fn walk(root: &Path, cur: &Path, depth: usize, out: &mut Vec<BridgeFile>) -> Result<(), String> {
    if depth > 20 {
        return Err("目录层级超过 20 层，已停止扫描。".into());
    }
    let rd = std::fs::read_dir(cur)
        .map_err(|e| format!("读取目录失败 {}：{e}", cur.display()))?;
    let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.starts_with("~$") {
            continue;
        }
        let path = entry.path();
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.is_dir() {
            walk(root, &path, depth + 1, out)?;
        } else if meta.is_file() && is_bridge_office(&name) {
            if out.len() >= 500 {
                return Err("Office 文档超过 500 个，已停止扫描，请缩小目录范围。".into());
            }
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push(BridgeFile {
                name,
                rel,
                path: path.to_string_lossy().into_owned(),
                size: meta.len(),
            });
        }
    }
    Ok(())
}

/// 读取文件内容（base64），供页面检测使用。
#[tauri::command]
pub fn ww_read_file(path: String) -> Result<String, String> {
    let data = std::fs::read(&path).map_err(|e| format!("读取失败 {path}：{e}"))?;
    Ok(B64.encode(data))
}

/// 原生确认对话框：WebView2 不会弹出 JS confirm（直接返回 false），写回前用原生弹窗让用户确认。
/// 声明为 async，确保在线程池等待主线程弹窗结果，不阻塞 UI 线程。
#[tauri::command]
pub async fn ww_confirm(app: AppHandle, message: String, title: Option<String>) -> bool {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    app.dialog()
        .message(message)
        .title(title.unwrap_or_else(|| "操作确认".to_string()))
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "确定".to_string(),
            "取消".to_string(),
        ))
        .blocking_show()
}

/// 读取 Windows 剪贴板里的文件 / 文件夹路径（资源管理器 Ctrl+C 复制的内容）：
/// CF_HDROP 优先，其次 CF_UNICODETEXT 文本路径。供页面粘贴时直接拿到绝对路径，原位读写。
#[tauri::command]
pub fn ww_clipboard_paths() -> Vec<String> {
    crate::clipboard::clipboard_paths()
}

/// 原位覆盖写回（base64），不生成副本或临时文件。
#[tauri::command]
pub fn ww_write_file(path: String, data_base64: String) -> Result<(), String> {
    let bytes = B64
        .decode(data_base64.as_bytes())
        .map_err(|e| format!("写回数据解码失败：{e}"))?;
    std::fs::write(&path, &bytes).map_err(|e| format!("写入失败 {path}：{e}"))
}
