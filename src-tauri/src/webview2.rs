//! WebView2 运行时检测与安装引导（仅 Windows）。
//!
//! 检测顺序（与微软文档「Detect if the WebView2 Runtime is installed」一致）：
//! 1. 环境变量 WEBVIEW2_BROWSER_EXECUTABLE_FOLDER 指向的固定版运行时目录
//! 2. 注册表 EdgeUpdate\Clients\{GUID} 的 pv（HKLM 32 位视图 / HKCU / 64 位视图）
//! 3. EdgeWebView\Application 下的版本目录（Program Files (x86) / Program Files / LOCALAPPDATA）
//!
//! 缺失时不静默崩溃，而是弹窗说明原因，并引导运行同目录安装器或打开官方下载页。

#[cfg(windows)]
mod imp {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;

    /// WebView2 Runtime 的 EdgeUpdate 客户端 GUID
    const GUID: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    /// 同目录下可选的离线安装器文件名
    const BOOTSTRAPPER: &str = "MicrosoftEdgeWebView2Setup.exe";
    /// Evergreen 在线安装器官方短链
    const DOWNLOAD_URL: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";

    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as isize;
    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as isize;
    const KEY_READ: u32 = 0x2_0019;
    const KEY_WOW64_32KEY: u32 = 0x0_0200;

    const MB_YESNO: u32 = 0x0000_0004;
    const MB_OK: u32 = 0x0000_0000;
    const MB_ICONWARNING: u32 = 0x0000_0030;
    const MB_TOPMOST: u32 = 0x0004_0000;
    const MB_SETFOREGROUND: u32 = 0x0001_0000;
    const IDYES: i32 = 6;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: isize,
            lp_sub_key: *const u16,
            ul_options: u32,
            sam_desired: u32,
            phk_result: *mut isize,
        ) -> i32;
        fn RegQueryValueExW(
            hkey: isize,
            lp_value_name: *const u16,
            lp_reserved: *mut u32,
            lp_type: *mut u32,
            lp_data: *mut u8,
            lpcb_data: *mut u32,
        ) -> i32;
        fn RegCloseKey(hkey: isize) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, utype: u32) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            op: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }

    pub struct Found {
        pub version: String,
        pub source: String,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn os_wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn read_value(root: isize, sub_key: &str, flags: u32) -> Option<String> {
        let sub = wide(sub_key);
        let mut key: isize = 0;
        let rc = unsafe {
            RegOpenKeyExW(root, sub.as_ptr(), 0, KEY_READ | flags, &mut key)
        };
        if rc != 0 {
            return None;
        }
        let name = wide("pv");
        let mut typ = 0u32;
        let mut len = 0u32;
        let rc = unsafe {
            RegQueryValueExW(key, name.as_ptr(), std::ptr::null_mut(), &mut typ, std::ptr::null_mut(), &mut len)
        };
        if rc != 0 || len == 0 || len > 8192 {
            unsafe { RegCloseKey(key) };
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let rc = unsafe {
            RegQueryValueExW(key, name.as_ptr(), std::ptr::null_mut(), &mut typ, buf.as_mut_ptr(), &mut len)
        };
        unsafe { RegCloseKey(key) };
        if rc != 0 {
            return None;
        }
        let mut units: Vec<u16> = buf
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        while units.last() == Some(&0) {
            units.pop();
        }
        let text = String::from_utf16_lossy(&units).trim().to_string();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    fn pv_from_registry(root: isize, sub_key: &str, flags: u32, label: &str) -> Option<Found> {
        let pv = read_value(root, sub_key, flags)?;
        if pv == "0.0.0.0" {
            return None;
        }
        Some(Found { version: pv, source: label.to_string() })
    }

    fn ver_key(v: &str) -> Vec<u64> {
        v.split('.')
            .map(|p| p.trim().parse::<u64>().unwrap_or(0))
            .collect()
    }

    fn scan_application_dirs() -> Option<Found> {
        let bases = [
            ("ProgramFiles(x86)", "Program Files (x86)"),
            ("ProgramFiles", "Program Files"),
            ("LOCALAPPDATA", "用户目录"),
        ];
        let mut best: Option<(Vec<u64>, Found)> = None;
        for (env_key, label) in bases {
            let Some(base) = std::env::var_os(env_key) else {
                continue;
            };
            let root = PathBuf::from(base)
                .join("Microsoft")
                .join("EdgeWebView")
                .join("Application");
            let Ok(entries) = std::fs::read_dir(&root) else {
                continue;
            };
            for ent in entries.flatten() {
                let dir = ent.path();
                if !dir.is_dir() {
                    continue;
                }
                if !dir.join("msedgewebview2.exe").is_file() {
                    continue;
                }
                let version = ent.file_name().to_string_lossy().into_owned();
                let key = ver_key(&version);
                let is_newer = best.as_ref().map(|(k, _)| key > *k).unwrap_or(true);
                if is_newer {
                    best = Some((
                        key,
                        Found {
                            version,
                            source: format!("{label}\\Microsoft\\EdgeWebView\\Application"),
                        },
                    ));
                }
            }
        }
        best.map(|(_, f)| f)
    }

    pub fn find() -> Option<Found> {
        // 1. 固定版运行时（分发目录由环境变量指定）
        if let Some(dir) = std::env::var_os("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER") {
            let dir = PathBuf::from(dir);
            if dir.join("msedgewebview2.exe").is_file() {
                let version = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "未知".to_string());
                return Some(Found {
                    version,
                    source: "固定版运行时（WEBVIEW2_BROWSER_EXECUTABLE_FOLDER）".to_string(),
                });
            }
        }
        // 2. 注册表
        let candidates = [
            (
                HKEY_LOCAL_MACHINE,
                format!("SOFTWARE\\WOW6432Node\\Microsoft\\EdgeUpdate\\Clients\\{GUID}"),
                0,
                "注册表 HKLM（32 位视图）",
            ),
            (
                HKEY_CURRENT_USER,
                format!("SOFTWARE\\Microsoft\\EdgeUpdate\\Clients\\{GUID}"),
                KEY_WOW64_32KEY,
                "注册表 HKCU（当前用户安装）",
            ),
            (
                HKEY_LOCAL_MACHINE,
                format!("SOFTWARE\\Microsoft\\EdgeUpdate\\Clients\\{GUID}"),
                0,
                "注册表 HKLM（64 位视图）",
            ),
        ];
        for (root, sub, wow64, label) in candidates {
            if let Some(found) = pv_from_registry(root, &sub, wow64, label) {
                return Some(found);
            }
        }
        // 3. 安装目录
        scan_application_dirs()
    }

    fn message_box(text: &str, caption: &str, flags: u32) -> i32 {
        let t = wide(text);
        let c = wide(caption);
        unsafe { MessageBoxW(0, t.as_ptr(), c.as_ptr(), flags | MB_TOPMOST | MB_SETFOREGROUND) }
    }

    fn ask(text: &str, caption: &str) -> bool {
        message_box(text, caption, MB_YESNO | MB_ICONWARNING) == IDYES
    }

    fn info(text: &str, caption: &str) {
        message_box(text, caption, MB_OK | MB_ICONWARNING);
    }

    fn shell_open(target: &OsStr) -> bool {
        let op = wide("open");
        let file = os_wide(target);
        let rc = unsafe {
            ShellExecuteW(
                0,
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        rc > 32
    }

    fn local_bootstrapper() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let path = exe.parent()?.join(BOOTSTRAPPER);
        path.is_file().then_some(path)
    }

    fn guide() -> ! {
        let caption = "WebWrap · 缺少运行环境";
        let head = "WebWrap 依赖系统自带的 Microsoft Edge WebView2 运行时（Edge 内核）\
来显示网页。当前电脑未检测到该组件，程序无法启动。";

        if let Some(installer) = local_bootstrapper() {
            let text = format!(
                "{head}\n\n已在本程序同目录找到安装器：\n{}\n\n是否立即运行安装？安装完成后请重新打开本程序。",
                installer.display()
            );
            if ask(&text, caption) && shell_open(installer.as_os_str()) {
                std::process::exit(2);
            }
        }

        let text = format!(
            "{head}\n\n是否现在打开官方下载页面？\n\n\
下载后双击运行安装器（约 2MB，需联网），完成后重新打开本程序。\n\n\
下载地址：{DOWNLOAD_URL}"
        );
        if ask(&text, caption) {
            if shell_open(OsStr::new(DOWNLOAD_URL)) {
                std::process::exit(2);
            }
            info(
                &format!(
                    "无法自动打开浏览器，请手动复制下面的地址到浏览器下载：\n\n{DOWNLOAD_URL}"
                ),
                caption,
            );
        }
        std::process::exit(2);
    }

    pub fn ensure_or_exit() {
        if find().is_some() {
            return;
        }
        guide();
    }

    pub fn summary() -> String {
        match find() {
            Some(f) => format!(
                "WebView2 运行时：已安装\n版本：{}\n来源：{}\n\nWebWrap 可以正常启动。",
                f.version, f.source
            ),
            None => format!(
                "WebView2 运行时：未安装\n\nWebWrap 需要 Microsoft Edge WebView2 运行时才能打开窗口。\n\
安装方式一：把 MicrosoftEdgeWebView2Setup.exe 放在本程序同目录，启动时会自动提示安装。\n\
安装方式二：访问 {DOWNLOAD_URL} 下载安装器，双击安装。\n\n\
安装完成后重新打开本程序。"
            ),
        }
    }
}

#[cfg(windows)]
pub fn ensure_or_exit() {
    imp::ensure_or_exit()
}

#[cfg(windows)]
pub fn summary() -> String {
    imp::summary()
}

#[cfg(not(windows))]
pub fn ensure_or_exit() {}

#[cfg(not(windows))]
pub fn summary() -> String {
    "非 Windows 平台，WebView2 检测不适用。".to_string()
}
