//! 原生剪贴板读取：资源管理器复制的文件夹/文件在 WebView 粘贴事件里通常拿不到
//! 路径文本（只能拿到无路径的 File 对象），这里直接读 Windows 剪贴板：
//! CF_HDROP 优先（复制文件/文件夹），其次 CF_UNICODETEXT（复制路径文本）。

pub fn clipboard_paths() -> Vec<String> {
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Vec::new();
        }
        let mut out: Vec<String> = Vec::new();
        // CF_HDROP = 15
        let hdrop = GetClipboardData(15);
        if !hdrop.is_null() {
            let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, std::ptr::null_mut(), 0);
                if len == 0 {
                    continue;
                }
                let mut buf = vec![0u16; (len + 1) as usize];
                DragQueryFileW(hdrop, i, buf.as_mut_ptr(), len + 1);
                out.push(String::from_utf16_lossy(&buf[..len as usize]));
            }
        }
        if out.is_empty() {
            // CF_UNICODETEXT = 13
            let htext = GetClipboardData(13);
            if !htext.is_null() {
                let p = GlobalLock(htext) as *const u16;
                if !p.is_null() {
                    let mut len = 0usize;
                    while *p.add(len) != 0 {
                        len += 1;
                    }
                    if len > 0 {
                        out.push(String::from_utf16_lossy(std::slice::from_raw_parts(p, len)));
                    }
                    GlobalUnlock(htext);
                }
            }
        }
        CloseClipboard();
        out
    }
}

#[link(name = "user32")]
unsafe extern "system" {
    fn OpenClipboard(hWndNewOwner: *mut u8) -> i32;
    fn GetClipboardData(uFormat: u32) -> *mut u8;
    fn CloseClipboard() -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn DragQueryFileW(hDrop: *mut u8, iFile: u32, lpszFile: *mut u16, cchFile: u32) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalLock(hMem: *mut u8) -> *mut u8;
    fn GlobalUnlock(hMem: *mut u8) -> i32;
}
