//! 渲染态：wrap 自定义协议服务（内存中的解密 zip）+ 启动图注入脚本。

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{Cursor, Read};
use tauri::http::{Request, Response};
use zip::ZipArchive;

pub struct ServeState {
    pub map: HashMap<String, Vec<u8>>,
    pub entry: String,
}

pub fn zip_to_map(zip: &[u8]) -> Result<HashMap<String, Vec<u8>>, String> {
    let mut ar = ZipArchive::new(Cursor::new(zip)).map_err(|e| format!("归档损坏: {e}"))?;
    let mut map = HashMap::new();
    for i in 0..ar.len() {
        let mut f = ar.by_index(i).map_err(|e| format!("归档条目损坏: {e}"))?;
        if f.is_dir() {
            continue;
        }
        let name = norm_path(f.name());
        if name.is_empty() {
            continue;
        }
        let mut buf = Vec::with_capacity(f.size() as usize);
        f.read_to_end(&mut buf).map_err(|e| format!("读取条目失败 {name}: {e}"))?;
        map.insert(name, buf);
    }
    Ok(map)
}

/// 归一化路径：统一 /、去掉开头 ./ 与 /、去尾部 /
pub fn norm_path(p: &str) -> String {
    let mut s = p.replace('\\', "/");
    loop {
        if let Some(rest) = s.strip_prefix("./") {
            s = rest.to_string();
        } else if let Some(rest) = s.strip_prefix('/') {
            s = rest.to_string();
        } else {
            break;
        }
    }
    while s.ends_with('/') {
        s.pop();
    }
    s
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let hexv = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hexv(b[i + 1]), hexv(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn last_segment_has_ext(path: &str) -> bool {
    match path.rsplit('/').next() {
        Some(seg) => seg.contains('.') && !seg.ends_with('.'),
        None => false,
    }
}

pub fn mime_for(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "txt" | "md" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "eot" => "application/vnd.ms-fontobject",
        "wasm" => "application/wasm",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "xml" => "application/xml",
        _ => "application/octet-stream",
    }
}

enum Resolved {
    Found(Vec<u8>, &'static str),
    NotFound,
}

fn resolve(state: &ServeState, raw_path: &str) -> Resolved {
    let path = norm_path(&pct_decode(raw_path));
    // 入口
    if path.is_empty() || path == norm_path(&state.entry) {
        if let Some(b) = state.map.get(&norm_path(&state.entry)) {
            return Resolved::Found(b.clone(), mime_for(&state.entry));
        }
        return Resolved::NotFound;
    }
    if let Some(b) = state.map.get(&path) {
        return Resolved::Found(b.clone(), mime_for(&path));
    }
    // 目录式路径 / SPA 前端路由：无扩展名 → 回退入口页
    if !last_segment_has_ext(&path) {
        if let Some(b) = state.map.get(&norm_path(&state.entry)) {
            return Resolved::Found(b.clone(), mime_for(&state.entry));
        }
    }
    Resolved::NotFound
}

fn not_found_page(path: &str) -> String {
    format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><title>404</title>\
<style>body{{font:16px/1.6 system-ui,sans-serif;padding:48px;color:#334155;background:#f8fafc}}\
h1{{color:#0f172a;font-size:28px;margin:0 0 8px}}code{{background:#e2e8f0;padding:2px 8px;border-radius:4px}}</style></head>\
<body><h1>404</h1><p>WebWrap 未找到资源：<code>{path}</code></p>\
<p style=\"color:#64748b\">由 WebWrap-rust 内置服务返回</p></body></html>",
        path = html_escape(path)
    )
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn respond(status: u16, mime: &str, body: Vec<u8>) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(status)
        .header("Content-Type", mime)
        .header("Cache-Control", "no-cache")
        .header("Access-Control-Allow-Origin", "*")
        .body(Cow::Owned(body))
        .expect("构建 HTTP 响应失败")
}

pub fn handle(state: &ServeState, request: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let raw = request.uri().path().to_string();
    match resolve(state, &raw) {
        Resolved::Found(bytes, mime) => respond(200, mime, bytes),
        Resolved::NotFound => {
            let page = not_found_page(&raw);
            respond(404, "text/html; charset=utf-8", page.into_bytes())
        }
    }
}

/// 启动图注入脚本：页面加载完成前全屏遮罩，load 后淡出移除
pub fn splash_script(data_uri: &str) -> String {
    let js = r#"(function(){
  var uri = "@URI@";
  function show(){
    if(document.getElementById('__ww_splash')) return;
    var d = document.createElement('div');
    d.id = '__ww_splash';
    d.style.cssText = 'position:fixed;inset:0;z-index:2147483647;background:#0b1220;transition:opacity .4s;overflow:hidden';
    var i = document.createElement('img');
    i.src = uri;
    i.style.cssText = 'width:100%;height:100%;object-fit:cover;display:block';
    i.onerror = function(){ d.remove(); };
    d.appendChild(i);
    (document.body || document.documentElement).appendChild(d);
  }
  show();
  document.addEventListener('DOMContentLoaded', show);
  window.addEventListener('load', function(){
    var d = document.getElementById('__ww_splash');
    if(d){ d.style.opacity = '0'; setTimeout(function(){ d.remove(); }, 500); }
    else { setTimeout(function(){ var e=document.getElementById('__ww_splash'); if(e) e.remove(); }, 3000); }
  });
})();"#;
    js.replacen("@URI@", data_uri, 1)
}
