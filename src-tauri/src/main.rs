//! WebWrap-rust：单体双模式 exe。
//! - 无载荷 = 打包器（GUI / CLI）
//! - 末尾带载荷 = 渲染器（加载内嵌网页或在线网址）

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clipboard;
mod commands;
mod crypto;
mod filebridge;
mod icon;
mod pack;
mod payload;
mod serve;
mod version;
mod webview2;

use pack::{CliOutcome, PackParams};
use payload::SelfPayload;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

static CONSOLE_ATTACHED: AtomicBool = AtomicBool::new(false);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // 运行环境自检：输出 WebView2 检测结果后退出（供排查交付环境使用）
    if args.first().map(String::as_str) == Some("--check-webview2") {
        cli_message(&webview2::summary(), "WebWrap 运行环境自检", can_print());
        return;
    }

    match pack::parse_cli(&args) {
        Ok(CliOutcome::Pack(params)) => {
            run_cli(params);
            return;
        }
        Ok(CliOutcome::None) => {}
        Err(help_or_err) => {
            cli_message(&help_or_err, "WebWrap 命令行", can_print());
            std::process::exit(if help_or_err.starts_with("WebWrap —") { 0 } else { 1 });
        }
    }

    // 打包器 GUI 与渲染器都要建窗口，启动前统一确认 WebView2 可用；
    // 命令行打包（run_cli）不建窗口，不受此限制。
    webview2::ensure_or_exit();

    let self_bytes = std::fs::read(
        std::env::current_exe().unwrap_or_else(|e| panic!("定位自身失败: {e}")),
    )
    .unwrap_or_else(|e| panic!("读取自身失败: {e}"));

    match payload::extract_tail(&self_bytes) {
        None => run_packer_gui(),
        Some(p) => run_render(p),
    }
}

// ---------- 打包器 GUI ----------

fn run_packer_gui() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            commands::app_meta,
            commands::pick_folder,
            commands::pick_save_path,
            commands::pick_splash,
            commands::pick_html_file,
            commands::pick_icon,
            commands::file_preview,
            commands::path_info,
            commands::clipboard_paths,
            commands::scan_entries,
            commands::page_title,
            commands::desktop_dir,
            commands::pack_cmd
        ])
        .setup(|app| {
            WebviewWindowBuilder::new(app, "packer", WebviewUrl::App("index.html".into()))
                .title("WebWrap — 网页打包器")
                .inner_size(980.0, 660.0)
                .min_inner_size(880.0, 600.0)
                .center()
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("WebWrap 打包器启动失败");
}

// ---------- 渲染器（打包产物） ----------

fn run_render(p: SelfPayload) {
    let cfg = p.config;

    // WebView2 用户数据目录：%LOCALAPPDATA%\WebWrap\<exe名>，保证 cookies/localStorage 跨次启动保留
    if let Ok(exe) = std::env::current_exe() {
        if let Some(stem) = exe.file_stem().and_then(|s| s.to_str()) {
            let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
            let dir = std::path::Path::new(&base).join("WebWrap").join(stem);
            if std::fs::create_dir_all(&dir).is_ok() {
                std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &dir);
            }
        }
    }

    // 本地内容（目录 / 单文件）：解密 zip → 内存映射
    let mut map = std::collections::HashMap::new();
    if cfg.mode != "url" {
        match crypto::maybe_decrypt(&p.zip, &cfg).and_then(|z| serve::zip_to_map(&z)) {
            Ok(m) => map = m,
            Err(e) => eprintln!("[webwrap] 载荷解包失败: {e}"),
        }
    }

    let entry = cfg.entry.clone();
    let splash = cfg.splash.clone();
    let title = if cfg.title.is_empty() { "应用".to_string() } else { cfg.title.clone() };
    let width = cfg.width.max(200.0);
    let height = cfg.height.max(120.0);
    let fullscreen = cfg.fullscreen;
    // 全屏优先：两者同时开启时忽略最大化；最大化启动时即使禁止调整大小也保留最大化能力，便于还原后再最大化
    let maximized = cfg.maximized && !fullscreen;
    let resizable = cfg.resizable;
    let is_url_mode = cfg.mode == "url";
    let remote_url = cfg.url.trim().to_string();

    // 仅本地内容模式启用原生文件桥接；远程网址模式不注册文件系统命令。
    let local_bridge = !is_url_mode;
    let mut builder = tauri::Builder::default()
        .manage(serve::ServeState { map, entry: entry.clone() })
        .register_uri_scheme_protocol("wrap", |ctx, request| {
            let state = ctx.app_handle().state::<serve::ServeState>();
            serve::handle(&state, request)
        });
    if local_bridge {
        builder = builder
            .plugin(tauri_plugin_dialog::init())
            .invoke_handler(tauri::generate_handler![
                filebridge::ww_pick_file,
                filebridge::ww_pick_directory,
                filebridge::ww_scan_directory,
                filebridge::ww_read_file,
                filebridge::ww_write_file,
                filebridge::ww_clipboard_paths,
                filebridge::ww_confirm
            ]);
    }
    builder
        .setup(move |app| {
            let target = if is_url_mode {
                tauri::Url::parse(&remote_url).map_err(|e| format!("网址无效: {e}"))?
            } else {
                let entry_path = serve::norm_path(&entry);
                tauri::Url::parse(&format!("http://wrap.localhost/{}", encode_uri_path(&entry_path)))
                    .map_err(|e| format!("入口地址无效: {e}"))?
            };
            let mut b = WebviewWindowBuilder::new(app, "app", WebviewUrl::External(target))
                .title(&title)
                .inner_size(width, height)
                .center()
                .resizable(resizable)
                .maximizable(resizable || maximized);
            if fullscreen {
                b = b.fullscreen(true);
            } else if maximized {
                b = b.maximized(true);
            }
            let mut init = String::new();
            if local_bridge {
                init.push_str("window.__WEBWRAP_NATIVE_FS__ = true;\n");
            }
            if !splash.is_empty() {
                init.push_str(&serve::splash_script(&splash));
                init.push('\n');
            }
            if !init.is_empty() {
                b = b.initialization_script(&init);
            }
            b.build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("WebWrap 运行时启动失败");
}

/// 仅对路径中的非法字符做百分号编码，保留 / - _ . ~ 与字母数字
fn encode_uri_path(p: &str) -> String {
    let mut out = String::with_capacity(p.len());
    for c in p.chars() {
        match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '/' | '-' | '_' | '.' | '~' => out.push(c),
            _ => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).as_bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
        }
    }
    out
}

// ---------- CLI ----------

fn run_cli(params: PackParams) {
    let can = can_print();
    let result = pack::pack(&params, &|msg, done, total| {
        if can {
            println!("[{done}/{total}] {msg}");
        }
    });
    match result {
        Ok(o) => {
            let text = format!(
                "打包完成：{}\n大小 {} 字节 · {} 个文件 · {} ms{}",
                o.out_path,
                o.size_bytes,
                o.file_count,
                o.elapsed_ms,
                if o.encrypted { " · ChaCha20 已加密" } else { "" }
            );
            let text = if o.icon_patched { format!("{text} · 图标已替换") } else { text };
            let text = match &o.icon_note {
                Some(n) => format!("{text} · {n}"),
                None => text,
            };
            cli_message(&text, "WebWrap", can);
            std::process::exit(0);
        }
        Err(e) => {
            cli_message(&format!("打包失败：{e}"), "WebWrap", can);
            std::process::exit(1);
        }
    }
}

fn cli_message(text: &str, caption: &str, can_print_out: bool) {
    if can_print_out {
        println!("{text}");
    } else {
        msgbox(text, caption);
    }
}

/// 会话级一次性控制台附加（重复调用 AttachConsole 会失败，需缓存结果）
#[cfg(windows)]
fn ensure_console() -> bool {
    if CONSOLE_ATTACHED.load(Ordering::Relaxed) {
        return true;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(dwProcessId: u32) -> i32;
    }
    let ok = unsafe { AttachConsole(u32::MAX) != 0 };
    if ok {
        CONSOLE_ATTACHED.store(true, Ordering::Relaxed);
    }
    ok
}

#[cfg(not(windows))]
fn ensure_console() -> bool {
    false
}

/// stdout 被重定向（管道/文件）时 println 直接可用
#[cfg(windows)]
fn has_valid_stdout() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(nStdHandle: u32) -> isize;
    }
    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5; // (DWORD)-11
    let h = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    h != 0 && h != -1
}

#[cfg(not(windows))]
fn has_valid_stdout() -> bool {
    true
}

fn can_print() -> bool {
    ensure_console() || has_valid_stdout()
}

#[cfg(windows)]
fn msgbox(text: &str, caption: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hWnd: isize, lpText: *const u16, lpCaption: *const u16, uType: u32) -> i32;
    }
    let wide = |s: &str| -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    };
    let t = wide(text);
    let c = wide(caption);
    unsafe {
        MessageBoxW(0, t.as_ptr(), c.as_ptr(), 0x40);
    }
}

#[cfg(not(windows))]
fn msgbox(_text: &str, _caption: &str) {}
