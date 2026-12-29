//! 打包核心：收集文件 → zip → 加密 → 生成 config → 自复制 + 追加载荷。

use crate::crypto;
use crate::payload::{build_blob, WrapConfig};
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PackParams {
    pub mode: String,
    #[serde(default)]
    pub dir: String,
    /// 单文件模式：单个 HTML 文件路径
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub entry: String,
    #[serde(default)]
    pub title: String,
    #[serde(default = "df_width")]
    pub width: f64,
    #[serde(default = "df_height")]
    pub height: f64,
    /// 启动时最大化窗口（默认关闭；与全屏同时开启时全屏优先）
    #[serde(default)]
    pub maximized: bool,
    #[serde(default)]
    pub fullscreen: bool,
    /// 允许用户拖拽调整窗口大小（默认开启）
    #[serde(default = "df_true")]
    pub resizable: bool,
    #[serde(default)]
    pub splash_path: String,
    /// 产物程序图标（可选，.ico / .png）
    #[serde(default)]
    pub icon_path: String,
    #[serde(default = "df_true")]
    pub protect: bool,
    #[serde(default)]
    pub out_path: String,
}

fn df_width() -> f64 {
    1200.0
}
fn df_height() -> f64 {
    800.0
}
fn df_true() -> bool {
    true
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PackOutcome {
    pub out_path: String,
    pub size_bytes: u64,
    pub file_count: usize,
    pub encrypted: bool,
    pub icon_patched: bool,
    /// 图标处理说明（超大图标自动缩放、补齐小尺寸等）
    pub icon_note: Option<String>,
    pub version_patched: bool,
    pub elapsed_ms: u128,
}

pub enum CliOutcome {
    Pack(PackParams),
    None,
}

/// 解析 CLI：pack-local <dir> [opts] / pack-url <url> [opts] / --help
pub fn parse_cli(args: &[String]) -> Result<CliOutcome, String> {
    if args.is_empty() {
        return Ok(CliOutcome::None);
    }
    match args[0].as_str() {
        "pack-local" | "pack-url" | "pack-file" => {
            let mut p = PackParams {
                mode: match args[0].as_str() {
                    "pack-local" => "local",
                    "pack-file" => "file",
                    _ => "url",
                }
                .into(),
                dir: String::new(),
                file: String::new(),
                url: String::new(),
                entry: String::new(),
                title: String::new(),
                width: df_width(),
                height: df_height(),
                maximized: false,
                fullscreen: false,
                resizable: true,
                splash_path: String::new(),
                icon_path: String::new(),
                protect: true,
                out_path: String::new(),
            };
            if args.len() < 2 {
                return Err(format!("用法: webwrap-rust {} <{}> --out <app.exe> [选项]", args[0], if p.mode == "local" { "网页目录" } else if p.mode == "file" { "HTML 文件" } else { "网址" }));
            }
            match p.mode.as_str() {
                "local" => p.dir = args[1].clone(),
                "file" => p.file = args[1].clone(),
                _ => p.url = args[1].clone(),
            }
            let mut i = 2;
            while i < args.len() {
                let a = args[i].as_str();
                let need = |i: &mut usize, name: &str| -> Result<String, String> {
                    *i += 1;
                    args.get(*i).cloned().ok_or_else(|| format!("{name} 缺少参数值"))
                };
                match a {
                    "--out" => p.out_path = need(&mut i, "--out")?,
                    "--entry" => p.entry = need(&mut i, "--entry")?,
                    "--title" => p.title = need(&mut i, "--title")?,
                    "--splash" => p.splash_path = need(&mut i, "--splash")?,
                    "--icon" => p.icon_path = need(&mut i, "--icon")?,
                    "--width" => p.width = need(&mut i, "--width")?.parse::<f64>().map_err(|_| "--width 需要数字".to_string())?,
                    "--height" => p.height = need(&mut i, "--height")?.parse::<f64>().map_err(|_| "--height 需要数字".to_string())?,
                    "--maximized" => p.maximized = true,
                    "--fullscreen" => p.fullscreen = true,
                    "--no-resizable" => p.resizable = false,
                    "--no-protect" => p.protect = false,
                    other => return Err(format!("未知参数: {other}")),
                }
                i += 1;
            }
            if p.out_path.is_empty() {
                return Err("缺少 --out <app.exe>".into());
            }
            Ok(CliOutcome::Pack(p))
        }
        "--help" | "-h" | "help" => Err(CLI_HELP.to_string()),
        _ => Ok(CliOutcome::None), // 未知参数 → 进入图形界面
    }
}

pub const CLI_HELP: &str = "WebWrap — 网页打包器（Rust + Tauri）

命令行:
  webwrap-rust pack-local <网页目录>   --out <app.exe> [选项]
  webwrap-rust pack-file  <单个.html> --out <app.exe> [选项]
  webwrap-rust pack-url   <网址>      --out <app.exe> [选项]
  （不带参数启动 = 图形界面，支持拖拽文件夹 / Ctrl+V 粘贴路径导入）

选项:
  --entry <index.html>   入口页（默认自动识别 index.html，没有则按排序取首个 HTML）
  --title <应用名>       窗口标题（默认取网页 <title>）
  --width <n>            窗口宽（默认 1200）
  --height <n>           窗口高（默认 800）
  --maximized            启动时最大化窗口（保留标题栏，默认关闭）
  --fullscreen           全屏启动（与 --maximized 同时给出时全屏优先）
  --no-resizable         禁止调整窗口大小（默认允许）
  --splash <图片>        启动图 PNG/JPG（可选）
  --icon <文件>          产物程序图标 .ico / .png（超 256×256 自动缩放）
  --no-protect           关闭源码保护（默认 ChaCha20-Poly1305 加密内嵌）

自检:
  --check-webview2       输出本机 WebView2 运行时检测结果后退出
  （产物依赖系统 WebView2，缺失时启动会弹窗引导安装）";

pub fn pack(p: &PackParams, progress: &dyn Fn(&str, usize, usize)) -> Result<PackOutcome, String> {
    let t0 = Instant::now();
    let self_path = std::env::current_exe().map_err(|e| format!("定位自身失败: {e}"))?;
    let out = PathBuf::from(&p.out_path);
    if !out.is_absolute() {
        return Err("输出路径必须为绝对路径（请在输出区选择保存位置）".into());
    }
    if out
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("exe"))
        != Some(true)
    {
        return Err("输出文件必须为 .exe".into());
    }
    if out == self_path {
        return Err("输出路径不能与打包器自身相同".into());
    }

    let mut entry = p.entry.trim().replace('\\', "/");
    let mut title = p.title.trim().to_string();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();

    match p.mode.as_str() {
        "local" => {
            if p.dir.trim().is_empty() {
                return Err("请选择本地网页目录".into());
            }
            let dir = PathBuf::from(p.dir.trim());
            if !dir.is_dir() {
                return Err(format!("来源目录不存在: {}", p.dir));
            }
            let dir_abs = dir.canonicalize().map_err(|e| format!("目录解析失败: {e}"))?;
            if let Some(par) = out.parent() {
                if par.exists() {
                    if let Ok(par_abs) = par.canonicalize() {
                        if par_abs.starts_with(&dir_abs) {
                            return Err("输出路径不能位于来源目录内".into());
                        }
                    }
                }
            }
            if entry.is_empty() {
                entry = detect_entry(&dir).ok_or("未找到网页入口（目录中无 index.html 等 HTML 文件）")?;
            }
            let entry_path = dir.join(&entry);
            if !entry_path.is_file() {
                return Err(format!("入口文件不存在: {entry}"));
            }
            if title.is_empty() {
                title = extract_title(&entry_path).unwrap_or_default();
            }
            if title.is_empty() {
                title = "应用".to_string();
            }
            progress("收集网页文件", 0, 1);
            files = collect_files(&dir)?;
            if files.is_empty() {
                return Err("来源目录为空".into());
            }
            progress("收集网页文件", 1, 1);
        }
        "url" => {
            let u = p.url.trim();
            if !(u.starts_with("http://") || u.starts_with("https://")) {
                return Err("网址必须以 http:// 或 https:// 开头".into());
            }
            if title.is_empty() {
                title = "应用".to_string();
            }
            entry = String::new();
        }
        "file" => {
            if p.file.trim().is_empty() {
                return Err("请选择要打包的 HTML 文件".into());
            }
            let fp = PathBuf::from(p.file.trim());
            if !fp.is_file() {
                return Err(format!("HTML 文件不存在: {}", p.file));
            }
            let ext = fp
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if ext != "html" && ext != "htm" {
                return Err("单文件模式仅支持 .html / .htm 文件".into());
            }
            entry = fp
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("无法读取文件名")?
                .to_string();
            if title.is_empty() {
                title = extract_title(&fp).unwrap_or_default();
            }
            if title.is_empty() {
                title = "应用".to_string();
            }
            progress("收集网页文件", 0, 1);
            let data = std::fs::read(&fp).map_err(|e| format!("读取 HTML 失败: {e}"))?;
            files = vec![(entry.clone(), data)];
            progress("收集网页文件", 1, 1);
        }
        other => return Err(format!("未知模式: {other}")),
    }

    // splash
    let splash = if p.splash_path.trim().is_empty() {
        String::new()
    } else {
        splash_data_uri(Path::new(p.splash_path.trim()))?
    };

    // 图标预解析：放在写产物之前，选错图标时不会留下半成品 exe
    // 超过 256×256 的图标在这里自动缩放并补齐小尺寸，不会因为尺寸超标报错
    let mut icon_note: Option<String> = None;
    let icon_images = if p.icon_path.trim().is_empty() {
        None
    } else {
        let loaded = crate::icon::load_icon(Path::new(p.icon_path.trim()))?;
        icon_note = loaded.note;
        Some(loaded.images)
    };

    progress("构建 zip 归档", 0, 1);
    let zip = build_zip(&files)?;
    progress("构建 zip 归档", 1, 1);

    let enc = p.protect && (p.mode == "local" || p.mode == "file");
    let (salt, nonce) = random_salt_nonce();
    let zip_blob = if enc {
        let key = crypto::derive_key(&salt);
        progress("ChaCha20 加密载荷", 0, 1);
        let ct = crypto::encrypt(&zip, &key, &nonce)?;
        progress("ChaCha20 加密载荷", 1, 1);
        ct
    } else {
        zip
    };

    let cfg = WrapConfig {
        v: 1,
        mode: p.mode.clone(),
        url: p.url.trim().to_string(),
        entry,
        title: title.clone(),
        width: p.width.max(200.0),
        height: p.height.max(120.0),
        maximized: p.maximized,
        fullscreen: p.fullscreen,
        resizable: p.resizable,
        splash,
        enc,
        salt: crypto::b64_encode(&salt),
        nonce: crypto::b64_encode(&nonce),
    };
    let cfg_json = serde_json::to_vec(&cfg).map_err(|e| format!("配置序列化失败: {e}"))?;
    let blob = build_blob(&cfg_json, &zip_blob)?;

    progress("写入产物", 0, 1);
    if let Some(par) = out.parent() {
        std::fs::create_dir_all(par).map_err(|e| format!("创建输出目录失败: {e}"))?;
    }
    std::fs::copy(&self_path, &out).map_err(|e| format!("写入产物失败（文件被占用？）: {e}"))?;

    // 图标改写（必须在版本改写、追加载荷之前完成，二者都会重写文件）
    let mut icon_patched = false;
    if let Some(images) = &icon_images {
        for attempt in 0..2u8 {
            match crate::icon::embed_icon(&out, images) {
                Ok(()) => {
                    icon_patched = true;
                    break;
                }
                Err(e) => {
                    if attempt == 1 {
                        return Err(format!("图标写入失败：{e}"));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
            }
        }
    }

    // 版本信息改写（产品名称/文件说明等 = 网页标题），失败重试一次后降级为警告
    let mut version_patched = false;
    for attempt in 0..2u8 {
        match crate::version::patch_version_resource(&out, &title, env!("CARGO_PKG_VERSION")) {
            Ok(()) => {
                version_patched = true;
                break;
            }
            Err(e) => {
                if attempt == 1 {
                    progress(&format!("版本信息改写失败（不影响使用）：{e}"), 0, 1);
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
            }
        }
    }

    // 追加加密载荷（版本改写会重写文件，必须先改写后追加）
    {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&out)
            .map_err(|e| format!("追加载荷失败: {e}"))?;
        f.write_all(&blob).map_err(|e| format!("追加载荷失败: {e}"))?;
    }

    // 自校验：重新读尾部 trailer，确认 magic 与长度一致
    let written = std::fs::read(&out).map_err(|e| format!("回读产物失败: {e}"))?;
    let re = crate::payload::extract_tail(&written).ok_or("自校验失败：trailer 不合法")?;
    if re.zip.len() != zip_blob.len() {
        return Err("自校验失败：载荷长度不一致".into());
    }
    progress("写入产物", 1, 1);

    let size = std::fs::metadata(&out).map_err(|e| e.to_string())?.len();
    Ok(PackOutcome {
        out_path: out.to_string_lossy().into_owned(),
        size_bytes: size,
        file_count: files.len(),
        encrypted: enc,
        icon_patched,
        icon_note,
        version_patched,
        elapsed_ms: t0.elapsed().as_millis(),
    })
}

fn random_salt_nonce() -> ([u8; 16], [u8; 12]) {
    use rand::RngCore;
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    let mut rng = rand::rng();
    rng.fill_bytes(&mut salt);
    rng.fill_bytes(&mut nonce);
    (salt, nonce)
}

fn collect_files(dir: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let rd = std::fs::read_dir(&cur).map_err(|e| format!("读取目录失败 {}: {e}", cur.display()))?;
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.is_file() {
                let rel_full = match p.strip_prefix(dir) {
                    Ok(r) => r,
                    Err(_) => continue,
                };
                let name = rel_full
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                if name.is_empty() {
                    continue;
                }
                let data = std::fs::read(&p).map_err(|e| format!("读取文件失败 {}: {e}", p.display()))?;
                out.push((name, data));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// 标准入口文件名（按优先级）
const ENTRY_NAMES: [&str; 4] = ["index.html", "index.htm", "default.html", "default.htm"];

/// 递归收集目录下的 HTML 相对路径（"/" 分隔），跳过 node_modules / 版本库目录；
/// 排序键 = (目录层级, 路径小写)，保证“浅层优先、同层按名称排序”。
fn collect_html_rel(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let rd = match std::fs::read_dir(&cur) {
            Ok(r) => r,
            Err(_) => continue,
        };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                let name = ent.file_name().to_string_lossy().to_ascii_lowercase();
                if name == "node_modules" || name == ".git" || name == ".svn" || name == ".hg" {
                    continue;
                }
                stack.push(p);
            } else if p.is_file() {
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                if ext == "html" || ext == "htm" {
                    if let Ok(rel) = p.strip_prefix(dir) {
                        let rel = rel
                            .components()
                            .map(|c| c.as_os_str().to_string_lossy().into_owned())
                            .collect::<Vec<_>>()
                            .join("/");
                        if !rel.is_empty() {
                            out.push(rel);
                        }
                    }
                }
            }
        }
    }
    out.sort_by_key(|r| (r.matches('/').count(), r.to_ascii_lowercase()));
    out
}

fn base_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// 自动识别入口页：顶层标准入口（index.html 等）优先；否则取层级最浅的标准入口；
/// 再否则按排序取第一个 HTML 文件。
pub fn detect_entry(dir: &Path) -> Option<String> {
    for cand in ENTRY_NAMES {
        if dir.join(cand).is_file() {
            return Some(cand.to_string());
        }
    }
    let all = collect_html_rel(dir);
    if all.is_empty() {
        return None;
    }
    if let Some(hit) = all
        .iter()
        .find(|r| ENTRY_NAMES.iter().any(|c| base_name(r).eq_ignore_ascii_case(c)))
    {
        return Some(hit.clone());
    }
    all.into_iter().next()
}

/// 列出目录下所有 HTML 入口候选（供 GUI 下拉），首选入口固定排在第一位
pub fn list_html_candidates(dir: &str) -> Vec<String> {
    let d = Path::new(dir);
    if !d.is_dir() {
        return Vec::new();
    }
    let mut v = collect_html_rel(d);
    if let Some(e) = detect_entry(d) {
        if let Some(pos) = v.iter().position(|x| x == &e) {
            v.remove(pos);
        }
        v.insert(0, e);
    }
    v
}

/// 产物文件名清洗：剔除非法字符，压缩空白，限长 60
pub fn sanitize_name(s: &str) -> String {
    let replaced: String = s
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || (c as u32) < 0x20 {
                ' '
            } else {
                c
            }
        })
        .collect();
    let collapsed = replaced.split_whitespace().collect::<Vec<&str>>().join(" ");
    let trimmed: String = collapsed.trim().chars().take(60).collect();
    let trimmed = trimmed.trim();
    if trimmed.is_empty() {
        "app".to_string()
    } else {
        trimmed.to_string()
    }
}

/// ASCII 大小写不敏感查找（保留原文大小写，不受 Unicode 小写化影响）
fn find_ci(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    'outer: for i in 0..=hay.len() - needle.len() {
        for j in 0..needle.len() {
            if hay[i + j].to_ascii_lowercase() != needle[j].to_ascii_lowercase() {
                continue 'outer;
            }
        }
        return Some(i);
    }
    None
}

pub fn extract_title(html_path: &Path) -> Option<String> {
    let mut buf = Vec::new();
    std::fs::File::open(html_path).ok()?.read_to_end(&mut buf).ok()?;
    let s = String::from_utf8_lossy(&buf);
    let bytes = s.as_bytes();
    let a = find_ci(bytes, b"<title")?;
    let gt = bytes[a..].iter().position(|&b| b == b'>')? + a + 1;
    let end = find_ci(&bytes[gt..], b"</title>")? + gt;
    if end <= gt {
        return None;
    }
    let raw = s[gt..end].trim().to_string();
    if raw.is_empty() {
        None
    } else {
        Some(raw.chars().take(80).collect())
    }
}

fn splash_data_uri(p: &Path) -> Result<String, String> {
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        _ => return Err("启动图仅支持 PNG / JPG".into()),
    };
    let data = std::fs::read(p).map_err(|e| format!("读取启动图失败: {e}"))?;
    if data.len() > 6_000_000 {
        return Err("启动图过大（>6MB），请压缩后再试".into());
    }
    Ok(format!("data:{mime};base64,{}", crypto::b64_encode(&data)))
}

fn build_zip(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    let mut w = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, data) in files {
        w.start_file(name.as_str(), opts).map_err(|e| format!("zip 写入失败 {name}: {e}"))?;
        w.write_all(data).map_err(|e| format!("zip 写入失败 {name}: {e}"))?;
    }
    let cur = w.finish().map_err(|e| format!("zip 收尾失败: {e}"))?;
    Ok(cur.into_inner())
}
