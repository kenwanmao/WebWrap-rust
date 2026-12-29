//! 产物版本信息改写：通过 Win32 UpdateResourceW 将 ProductName / FileDescription /
//! OriginalFilename / InternalName 等替换为网页标题，使产物属性不再是打包器默认信息。

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

const RT_VERSION: *const u16 = 16 as *const u16;

fn utf16z(s: &str) -> Vec<u8> {
    let mut v: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    v.extend_from_slice(&[0, 0]);
    v
}

fn pad4(buf: &mut Vec<u8>) {
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

/// VERSIONINFO 字符串成员：[wLength][wValueLength][wType=1][szKey 填充][Value 填充]
/// ① 所有子字段相对元素起始 4 字节对齐（含 6 字节头偏移，与 Windows RC 编译器一致）；
/// ② wValueLength 单位是 16 位字（含 nul），实测原版："WebWrap\0" → 8；
/// ③ wLength 含尾部补零，保证下一个元素 4 对齐。
fn string_member(key: &str, value: &str) -> Vec<u8> {
    let words = value.encode_utf16().count() + 1;
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0]); // wLength 占位
    out.extend_from_slice(&(words as u16).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&utf16z(key));
    pad4(&mut out); // value 起点 4 对齐
    out.extend_from_slice(&utf16z(value));
    pad4(&mut out); // 下一个成员 4 对齐
    let total = out.len() as u16;
    out[0..2].copy_from_slice(&total.to_le_bytes());
    out
}

/// VERSIONINFO 块（StringFileInfo / StringTable）：[wLength][wValueLength=0][wType][szKey 填充][children]
fn block(sz_key: &str, children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&utf16z(sz_key));
    pad4(&mut out); // children 起点 4 对齐
    for ch in children {
        out.extend_from_slice(ch);
    }
    pad4(&mut out);
    let total = out.len() as u16;
    out[0..2].copy_from_slice(&total.to_le_bytes());
    out
}

fn fixed_info(ver: (u16, u16, u16, u16)) -> Vec<u8> {
    let mut b = Vec::with_capacity(52);
    let mut dw = |v: u32| b.extend_from_slice(&v.to_le_bytes());
    dw(0xFEEF_04BD); // dwSignature
    dw(0x0001_0000); // dwStrucVersion
    dw(((ver.0 as u32) << 16) | ver.1 as u32); // FileVersion MS/LS
    dw(((ver.2 as u32) << 16) | ver.3 as u32);
    dw(((ver.0 as u32) << 16) | ver.1 as u32); // ProductVersion MS/LS
    dw(((ver.2 as u32) << 16) | ver.3 as u32);
    dw(0x0000_003F); // dwFileFlagsMask
    dw(0); // dwFileFlags
    dw(0x0004_0004); // VOS_NT_WINDOWS32
    dw(0x0000_0001); // VFT_APP
    dw(0); // dwFileSubtype
    dw(0); // dwFileDateMS
    dw(0); // dwFileDateLS
    assert_eq!(b.len(), 52);
    b
}

fn parse_ver(ver: &str) -> (u16, u16, u16, u16) {
    let parts: Vec<u16> = ver
        .split('.')
        .map(|p| p.trim().parse().unwrap_or(0))
        .collect();
    (
        *parts.first().unwrap_or(&0),
        *parts.get(1).unwrap_or(&0),
        *parts.get(2).unwrap_or(&0),
        *parts.get(3).unwrap_or(&0),
    )
}

/// 构建完整 VS_VERSIONINFO 资源 blob
fn build_version_blob(title: &str, version: &str, table_lang_hex: &str) -> Vec<u8> {
    let safe_title = if title.trim().is_empty() { "应用" } else { title.trim() };
    let strings = vec![
        string_member("CompanyName", "WebWrap"),
        string_member("FileDescription", safe_title),
        string_member("FileVersion", version),
        string_member("InternalName", safe_title),
        string_member("LegalCopyright", "Copyright © 2026 WebWrap"),
        string_member("OriginalFilename", &format!("{}.exe", crate::pack::sanitize_name(safe_title))),
        string_member("ProductName", safe_title),
        string_member("ProductVersion", version),
    ];
    let table = block(table_lang_hex, &strings);
    let sfi = block("StringFileInfo", &[table]);

    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0]); // wLength 占位
    out.extend_from_slice(&52u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // wType = binary
    out.extend_from_slice(&utf16z("VS_VERSION_INFO"));
    pad4(&mut out); // fixed info 起点 4 对齐（原版实测：6+32 → 补至 40）
    out.extend_from_slice(&fixed_info(parse_ver(version)));
    out.extend_from_slice(&sfi);
    pad4(&mut out);
    let total = out.len() as u16;
    out[0..2].copy_from_slice(&total.to_le_bytes());
    out
}

unsafe extern "system" fn lang_cb(
    _module: isize,
    _type_: *const u16,
    _name: *const u16,
    lang: u16,
    lparam: isize,
) -> i32 {
    let p = lparam as *mut u16;
    if !p.is_null() {
        *p = lang;
    }
    0 // 找到第一个即停
}

/// 改写产物 exe 的版本信息资源；返回是否成功
pub fn patch_version_resource(path: &Path, title: &str, version: &str) -> Result<(), String> {
    let wide: Vec<u16> = OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        // 1) 枚举现有 RT_VERSION(ID=1) 的语言，保持一致以精确替换
        let module = LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0x2 | 0x20);
        if module == 0 {
            return Err("加载产物失败（文件被占用？）".into());
        }
        let mut lang: u16 = 0;
        EnumResourceLanguagesW(
            module,
            RT_VERSION,
            1 as *const u16,
            Some(lang_cb),
            &mut lang as *mut u16 as isize,
        );
        FreeLibrary(module);
        let lang = if lang == 0 { 0x0804 } else { lang };
        let table_hex = format!("{:04x}04b0", lang);
        let blob = build_version_blob(title, version, &table_hex);

        // 2) 改写版本资源
        let handle = BeginUpdateResourceW(wide.as_ptr(), 0);
        if handle == 0 {
            return Err("BeginUpdateResource 失败（文件被占用？）".into());
        }
        let ok = UpdateResourceW(handle, RT_VERSION, 1 as *const u16, lang, blob.as_ptr(), blob.len() as u32);
        if ok == 0 {
            EndUpdateResourceW(handle, 1);
            return Err("UpdateResource 失败".into());
        }
        if EndUpdateResourceW(handle, 0) == 0 {
            return Err("EndUpdateResource 失败".into());
        }
    }
    Ok(())
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(lpLibFileName: *const u16, hFile: *mut u8, dwFlags: u32) -> isize;
    fn FreeLibrary(hLibModule: isize) -> i32;
    fn EnumResourceLanguagesW(
        hModule: isize,
        lpType: *const u16,
        lpName: *const u16,
        lpEnumFunc: Option<unsafe extern "system" fn(isize, *const u16, *const u16, u16, isize) -> i32>,
        lParam: isize,
    ) -> i32;
    fn BeginUpdateResourceW(pFileName: *const u16, bDeleteExistingResources: i32) -> isize;
    fn UpdateResourceW(
        hUpdate: isize,
        lpType: *const u16,
        lpName: *const u16,
        wLanguage: u16,
        lpData: *const u8,
        cb: u32,
    ) -> i32;
    fn EndUpdateResourceW(hUpdate: isize, fDiscard: i32) -> i32;
}
