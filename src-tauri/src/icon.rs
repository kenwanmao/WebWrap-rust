//! 产物图标改写：解析 .ico / .png，必要时自动缩放到 Windows 图标尺寸，
//! 再通过 Win32 UpdateResourceW 替换 exe 的 RT_ICON(3) 与 RT_GROUP_ICON(14)
//! 资源，使产物在资源管理器/任务栏显示自选图标。
//!
//! 约定：
//! ① 用户给的 PNG 超过 256×256（Windows 图标上限）或不是正方形时，后台自动按比例
//!    缩放、居中放进 256×256 透明画布，不再因为尺寸超标报错；
//! ② 主图之外自动补齐 128/64/48/32/24/16 小尺寸（小尺寸用 32bpp DIB，兼容性最好），
//!    避免系统把 256 直接硬缩到 16 像素导致边缘发糊；
//! ③ .ico 原样沿用其内部各尺寸，尺寸字段按实际图像内容校正；若夹带超过 256 的
//!    图像（少见），同样自动缩放后写回；
//! ④ 改写前先删除旧图标资源（按语言逐个删除），再写入新 ID 1..n 与图标组。
//!
//! 缩放走预乘 alpha 的面积平均（box/area）重采样，透明边缘不会出现黑边。

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

const RT_ICON: *const u16 = 3 as *const u16;
const RT_GROUP_ICON: *const u16 = 14 as *const u16;

/// Windows 图标上限
const MAX_ICON: u32 = 256;
/// 主图之外补齐的标准小尺寸（降序）
const EXTRA_SIZES: [u32; 6] = [128, 64, 48, 32, 24, 16];
/// 解码前的像素数上限，挡住超大图把内存吃满
const MAX_PIXELS: u64 = 16_000_000;

#[derive(Clone)]
pub struct IconImage {
    /// 0 表示 256
    pub width: u8,
    pub height: u8,
    pub planes: u16,
    pub bit_count: u16,
    pub data: Vec<u8>,
}

/// 解析结果：待写入的多尺寸图像 + 给用户的处理说明（无特殊处理时为 None）
pub struct IconLoad {
    pub images: Vec<IconImage>,
    pub note: Option<String>,
}

fn u16le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn u32le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn i32le(b: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn ext_of(p: &Path) -> String {
    p.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn is_png(b: &[u8]) -> bool {
    b.len() > 16 && &b[0..8] == b"\x89PNG\r\n\x1a\n"
}

/// 从 PNG 头部取尺寸（不解码像素）
fn png_size(b: &[u8]) -> Option<(u32, u32)> {
    if !is_png(b) || b.len() < 24 || &b[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([b[16], b[17], b[18], b[19]]);
    let h = u32::from_be_bytes([b[20], b[21], b[22], b[23]]);
    if w == 0 || h == 0 {
        None
    } else {
        Some((w, h))
    }
}

fn dim_byte(size: u32) -> u8 {
    if size >= 256 {
        0
    } else {
        size as u8
    }
}

fn dim_value(v: u8) -> u32 {
    if v == 0 {
        256
    } else {
        v as u32
    }
}

// ---------- PNG 解码 ----------

/// 解码 PNG 为 RGBA8（调色板/灰阶/16 位由解码器统一展开为 8 位）
fn decode_png(bytes: &[u8], name: &str) -> Result<(u32, u32, Vec<u8>), String> {
    let mut limits = png::Limits::default();
    limits.bytes = 512 * 1024 * 1024;
    let mut dec = png::Decoder::new_with_limits(std::io::Cursor::new(bytes), limits);
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec
        .read_info()
        .map_err(|e| format!("{name} 解析失败：{e}"))?;
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| format!("{name} 尺寸过大，无法解码"))?;
    let mut buf = vec![0u8; buf_size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("{name} 解码失败：{e}"))?;
    let (w, h) = (info.width as usize, info.height as usize);
    let line = info.line_size;
    if w == 0 || h == 0 || line < w {
        return Err(format!("{name} 图像数据不完整"));
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = &buf[y * line..y * line + line];
        match info.color_type {
            png::ColorType::Rgba => rgba.extend_from_slice(&row[..w * 4]),
            png::ColorType::Rgb => {
                for px in row[..w * 3].chunks_exact(3) {
                    rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
            png::ColorType::Grayscale => {
                for v in &row[..w] {
                    rgba.extend_from_slice(&[*v, *v, *v, 255]);
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for px in row[..w * 2].chunks_exact(2) {
                    rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
                }
            }
            // normalize_to_color8 已展开调色板，理论上不会走到这里
            png::ColorType::Indexed => return Err(format!("{name} 调色板数据未展开")),
        }
    }
    Ok((info.width, info.height, rgba))
}

// ---------- 缩放 / 画布 / 编码 ----------

/// 每个目标像素对应的源像素区间与权重（面积重合比例，已归一化）
fn axis_weights(src: usize, dst: usize) -> Vec<Vec<(usize, f32)>> {
    let scale = src as f32 / dst as f32;
    let mut out = Vec::with_capacity(dst);
    for t in 0..dst {
        let start = t as f32 * scale;
        let end = (t + 1) as f32 * scale;
        let mut list: Vec<(usize, f32)> = Vec::new();
        let mut total = 0.0f32;
        let mut i = start.floor().max(0.0) as usize;
        while (i as f32) < end && i < src {
            let lo = (i as f32).max(start);
            let hi = ((i + 1) as f32).min(end);
            let ov = hi - lo;
            if ov > 0.0 {
                list.push((i, ov));
                total += ov;
            }
            i += 1;
        }
        if total > 0.0 {
            for p in list.iter_mut() {
                p.1 /= total;
            }
        }
        out.push(list);
    }
    out
}

/// 面积平均缩放（预乘 alpha，先横向后纵向）
fn resample(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    if dw == 0 || dh == 0 || sw == 0 || sh == 0 {
        return Vec::new();
    }
    if dw == sw && dh == sh {
        return src.to_vec();
    }
    let wx = axis_weights(sw, dw);
    let wy = axis_weights(sh, dh);

    // 横向：源像素转预乘 alpha 的 f32
    let mut mid = vec![0f32; dw * sh * 4];
    for y in 0..sh {
        let srow = &src[y * sw * 4..(y + 1) * sw * 4];
        let dbase = y * dw * 4;
        for (x, list) in wx.iter().enumerate() {
            let mut acc = [0f32; 4];
            for &(sx, wt) in list {
                let p = &srow[sx * 4..sx * 4 + 4];
                let a = p[3] as f32;
                acc[0] += p[0] as f32 * a / 255.0 * wt;
                acc[1] += p[1] as f32 * a / 255.0 * wt;
                acc[2] += p[2] as f32 * a / 255.0 * wt;
                acc[3] += a * wt;
            }
            let o = dbase + x * 4;
            mid[o..o + 4].copy_from_slice(&acc);
        }
    }

    // 纵向：累加后还原为非预乘 RGBA
    let mut out = vec![0u8; dw * dh * 4];
    for (y, list) in wy.iter().enumerate() {
        for x in 0..dw {
            let mut acc = [0f32; 4];
            for &(sy, wt) in list {
                let o = (sy * dw + x) * 4;
                acc[0] += mid[o] * wt;
                acc[1] += mid[o + 1] * wt;
                acc[2] += mid[o + 2] * wt;
                acc[3] += mid[o + 3] * wt;
            }
            let a = acc[3].clamp(0.0, 255.0);
            let o = (y * dw + x) * 4;
            if a <= 0.5 {
                out[o..o + 4].copy_from_slice(&[0, 0, 0, 0]);
            } else {
                let k = 255.0 / a;
                out[o] = (acc[0] * k).clamp(0.0, 255.0).round() as u8;
                out[o + 1] = (acc[1] * k).clamp(0.0, 255.0).round() as u8;
                out[o + 2] = (acc[2] * k).clamp(0.0, 255.0).round() as u8;
                out[o + 3] = a.round() as u8;
            }
        }
    }
    out
}

/// 等比缩放到 size×size 透明画布内并居中（非正方形图标不拉伸）
fn square_canvas(rgba: &[u8], w: u32, h: u32, size: u32) -> Vec<u8> {
    let su = size as usize;
    let scale = size as f32 / w.max(h) as f32;
    let tw = ((w as f32 * scale).round() as usize).clamp(1, su);
    let th = ((h as f32 * scale).round() as usize).clamp(1, su);
    let scaled = resample(rgba, w as usize, h as usize, tw, th);
    let mut canvas = vec![0u8; su * su * 4];
    let ox = (su - tw) / 2;
    let oy = (su - th) / 2;
    for y in 0..th {
        let src = &scaled[y * tw * 4..(y + 1) * tw * 4];
        let off = ((y + oy) * su + ox) * 4;
        canvas[off..off + tw * 4].copy_from_slice(src);
    }
    canvas
}

fn encode_png(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc
            .write_header()
            .map_err(|e| format!("图标编码失败：{e}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| format!("图标编码失败：{e}"))?;
        writer.finish().map_err(|e| format!("图标编码失败：{e}"))?;
    }
    Ok(out)
}

/// 32bpp DIB 图标数据（BITMAPINFOHEADER + 自下而上 BGRA + AND 掩码）
fn dib_image(rgba: &[u8], size: u32) -> IconImage {
    let s = size as usize;
    let mask_row = s.div_ceil(32) * 4;
    let mut hdr = [0u8; 40];
    hdr[0..4].copy_from_slice(&40u32.to_le_bytes());
    hdr[4..8].copy_from_slice(&(size as i32).to_le_bytes());
    hdr[8..12].copy_from_slice(&((size * 2) as i32).to_le_bytes());
    hdr[12..14].copy_from_slice(&1u16.to_le_bytes());
    hdr[14..16].copy_from_slice(&32u16.to_le_bytes());
    hdr[20..24].copy_from_slice(&((s * s * 4) as u32).to_le_bytes());

    let mut data = Vec::with_capacity(40 + s * s * 4 + mask_row * s);
    data.extend_from_slice(&hdr);
    for y in (0..s).rev() {
        for x in 0..s {
            let o = (y * s + x) * 4;
            data.extend_from_slice(&[rgba[o + 2], rgba[o + 1], rgba[o], rgba[o + 3]]);
        }
    }
    for y in (0..s).rev() {
        let mut row = vec![0u8; mask_row];
        for x in 0..s {
            if rgba[(y * s + x) * 4 + 3] == 0 {
                row[x / 8] |= 1 << (7 - (x % 8));
            }
        }
        data.extend_from_slice(&row);
    }
    IconImage {
        width: dim_byte(size),
        height: dim_byte(size),
        planes: 1,
        bit_count: 32,
        data,
    }
}

fn png_entry(png: Vec<u8>, size: u32) -> IconImage {
    IconImage {
        width: dim_byte(size),
        height: dim_byte(size),
        planes: 1,
        bit_count: 32,
        data: png,
    }
}

// ---------- 输入解析 ----------

fn ico_images(bytes: &[u8], name: &str) -> Result<Vec<IconImage>, String> {
    if bytes.len() < 6 || u16le(bytes, 0) != 0 || u16le(bytes, 2) != 1 {
        return Err(format!("{name} 不是有效的 ICO 文件"));
    }
    let count = u16le(bytes, 4) as usize;
    if count == 0 {
        return Err(format!("{name} 中没有图标图像"));
    }
    let need = 6 + count * 16;
    if bytes.len() < need {
        return Err(format!("{name} 文件不完整"));
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let e = 6 + i * 16;
        let w = bytes[e];
        let h = bytes[e + 1];
        let planes = u16le(bytes, e + 4);
        let bit_count = u16le(bytes, e + 6);
        let len = u32le(bytes, e + 8) as usize;
        let off = u32le(bytes, e + 12) as usize;
        if len == 0 || off.checked_add(len).map(|end| end > bytes.len()) == Some(true) {
            return Err(format!("{name} 中第 {} 个图标数据越界", i + 1));
        }
        out.push(IconImage {
            width: w,
            height: h,
            planes: if planes == 0 { 1 } else { planes },
            bit_count: if bit_count == 0 { 32 } else { bit_count },
            data: bytes[off..off + len].to_vec(),
        });
    }
    Ok(out)
}

/// 单张图标图像的真实尺寸：内嵌 PNG 看 IHDR，DIB 看 BITMAPINFOHEADER
fn entry_size(img: &IconImage) -> Option<(u32, u32)> {
    if is_png(&img.data) {
        return png_size(&img.data);
    }
    let d = &img.data;
    if d.len() >= 40 && u32le(d, 0) == 40 {
        let w = i32le(d, 4);
        let h = i32le(d, 8) / 2;
        if w > 0 && h > 0 {
            return Some((w as u32, h as u32));
        }
    }
    None
}

/// 把单张图标图像解成 RGBA（支持内嵌 PNG 与 32bpp DIB）
fn entry_rgba(img: &IconImage, name: &str) -> Result<(u32, u32, Vec<u8>), String> {
    if is_png(&img.data) {
        return decode_png(&img.data, name);
    }
    let d = &img.data;
    if d.len() >= 40 && u32le(d, 0) == 40 && u16le(d, 14) == 32 && u32le(d, 16) == 0 {
        let w = i32le(d, 4);
        let h = i32le(d, 8) / 2;
        if w > 0 && h > 0 {
            let (wu, hu) = (w as usize, h as usize);
            if d.len() >= 40 + wu * hu * 4 {
                let mut rgba = vec![0u8; wu * hu * 4];
                for y in 0..hu {
                    let srow = 40 + (hu - 1 - y) * wu * 4;
                    for x in 0..wu {
                        let s = srow + x * 4;
                        let o = (y * wu + x) * 4;
                        rgba[o] = d[s + 2];
                        rgba[o + 1] = d[s + 1];
                        rgba[o + 2] = d[s];
                        rgba[o + 3] = d[s + 3];
                    }
                }
                return Ok((w as u32, h as u32, rgba));
            }
        }
    }
    Err(format!("{name} 中该尺寸图像无法解码"))
}

/// 用一张源图生成标准尺寸集合（主尺寸 PNG + 更小的 DIB）
fn build_set(rgba: &[u8], w: u32, h: u32, master: u32) -> Result<(Vec<IconImage>, Vec<u32>), String> {
    let canvas = square_canvas(rgba, w, h, master);
    let mut images = vec![png_entry(encode_png(&canvas, master, master)?, master)];
    let mut extras = Vec::new();
    for s in EXTRA_SIZES {
        if s < master {
            let small = resample(&canvas, master as usize, master as usize, s as usize, s as usize);
            images.push(dib_image(&small, s));
            extras.push(s);
        }
    }
    images.sort_by_key(|i| dim_value(i.width));
    Ok((images, extras))
}

fn build_from_png(bytes: &[u8], name: &str) -> Result<IconLoad, String> {
    let (w, h) = png_size(bytes).ok_or_else(|| format!("{name} 不是有效的 PNG 文件"))?;
    if w as u64 * h as u64 > MAX_PIXELS {
        return Err(format!(
            "{name} 尺寸 {w}×{h} 过大（像素数超过 1600 万），请先缩小到 1024×1024 左右"
        ));
    }
    let (w, h, rgba) = decode_png(bytes, name)?;
    let master = w.max(h).min(MAX_ICON).max(1);
    let (images, extras) = build_set(&rgba, w, h, master)?;

    let mut note = if w > MAX_ICON || h > MAX_ICON {
        Some(format!("图标 {w}×{h} 已自动缩放为 {master}×{master}"))
    } else if w != h {
        Some(format!("图标 {w}×{h} 非正方形，已居中放入 {master}×{master} 画布"))
    } else {
        None
    };
    if note.is_some() && !extras.is_empty() {
        let list = extras
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .join("/");
        note = note.map(|n| format!("{n}，并补齐 {list} 小尺寸"));
    }
    Ok(IconLoad { images, note })
}

fn build_from_ico(bytes: &[u8], name: &str) -> Result<IconLoad, String> {
    let raw = ico_images(bytes, name)?;
    let mut images: Vec<IconImage> = Vec::new();
    let mut note: Option<String> = None;

    for img in raw {
        let size = entry_size(&img);
        match size {
            Some((w, h)) if w > MAX_ICON || h > MAX_ICON => {
                // 少见：ICO 里夹带了超限图像（部分导出工具会这么干），就地缩放后写回
                let (dw, dh, rgba) = entry_rgba(&img, name)?;
                let master = dw.max(dh).min(MAX_ICON).max(1);
                let (set, _) = build_set(&rgba, dw, dh, master)?;
                images.extend(set);
                note = Some(format!(".ico 内含 {dw}×{dh} 超限图像，已自动缩放为 {master}×{master}"));
            }
            Some((w, h)) => {
                let mut e = img;
                e.width = dim_byte(w);
                e.height = dim_byte(h);
                images.push(e);
            }
            None => images.push(img),
        }
    }

    // 同尺寸去重
    let mut seen: Vec<(u8, u8)> = Vec::new();
    images.retain(|i| {
        let k = (i.width, i.height);
        if seen.contains(&k) {
            false
        } else {
            seen.push(k);
            true
        }
    });
    if images.is_empty() {
        return Err(format!("{name} 中没有可用的图标图像"));
    }

    // 只有 256 大图、缺小尺寸的 .ico：从最大一张补出 128/64/48/32/24/16
    let max_size = images
        .iter()
        .map(|i| dim_value(i.width).max(dim_value(i.height)))
        .max()
        .unwrap_or(0);
    if max_size >= 64 {
        let missing: Vec<u32> = EXTRA_SIZES
            .iter()
            .copied()
            .filter(|s| *s < max_size && !images.iter().any(|i| dim_value(i.width) == *s))
            .collect();
        if !missing.is_empty() {
            let biggest = images
                .iter()
                .max_by_key(|i| dim_value(i.width).max(dim_value(i.height)))
                .cloned();
            if let Some(src) = biggest {
                if let Ok((w, h, rgba)) = entry_rgba(&src, name) {
                    let master = w.max(h).max(max_size).min(MAX_ICON).max(1);
                    let canvas = square_canvas(&rgba, w, h, master);
                    let mut added = 0;
                    for s in &missing {
                        let small = resample(
                            &canvas,
                            master as usize,
                            master as usize,
                            *s as usize,
                            *s as usize,
                        );
                        images.push(dib_image(&small, *s));
                        added += 1;
                    }
                    if added > 0 && note.is_none() {
                        note = Some(format!("已补齐 {added} 个缺失的小尺寸图标"));
                    }
                }
            }
        }
    }

    images.sort_by_key(|i| dim_value(i.width));
    Ok(IconLoad { images, note })
}

/// 读取图标文件，并做尺寸归一化（.ico 多尺寸 / .png 超大自动缩放）
pub fn load_icon(path: &Path) -> Result<IconLoad, String> {
    let data = std::fs::read(path).map_err(|e| format!("读取图标失败: {e}"))?;
    if data.is_empty() {
        return Err("图标文件为空".into());
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("图标文件")
        .to_string();
    match ext_of(path).as_str() {
        "png" => build_from_png(&data, &name),
        "ico" => build_from_ico(&data, &name),
        _ => Err("程序图标仅支持 .ico / .png 文件".into()),
    }
}

/// 供前端预览：超过 max 的 PNG 等比缩小后重新编码，避免把大图塞进 data URI
pub fn png_preview(bytes: &[u8], max: u32) -> Option<Vec<u8>> {
    let (w, h) = png_size(bytes)?;
    if w <= max && h <= max {
        return Some(bytes.to_vec());
    }
    let (w, h, rgba) = decode_png(bytes, "图片").ok()?;
    let scale = max as f32 / w.max(h) as f32;
    let tw = ((w as f32 * scale).round() as u32).max(1);
    let th = ((h as f32 * scale).round() as u32).max(1);
    let small = resample(&rgba, w as usize, h as usize, tw as usize, th as usize);
    encode_png(&small, tw, th).ok()
}

/// 从 ico 字节中挑出最大的 PNG 压缩图像（供前端预览；无则返回 None）
pub fn ico_best_png(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 6 || u16le(bytes, 0) != 0 || u16le(bytes, 2) != 1 {
        return None;
    }
    let count = u16le(bytes, 4) as usize;
    let mut best: Option<(usize, Vec<u8>)> = None;
    for i in 0..count {
        let e = 6 + i * 16;
        if e + 16 > bytes.len() {
            break;
        }
        let size = (bytes[e] as usize).max(if bytes[e] == 0 { 256 } else { 0 });
        let len = u32le(bytes, e + 8) as usize;
        let off = u32le(bytes, e + 12) as usize;
        if len == 0 || off.checked_add(len).map(|end| end > bytes.len()) != Some(false) {
            continue;
        }
        let chunk = &bytes[off..off + len];
        if chunk.len() > 8 && &chunk[0..8] == b"\x89PNG\r\n\x1a\n" {
            if best.as_ref().map(|(w, _)| size > *w).unwrap_or(true) {
                best = Some((size, chunk.to_vec()));
            }
        }
    }
    best.map(|(_, v)| v)
}

// ---------- Win32 资源枚举与改写 ----------

fn int_id(id: u16) -> *const u16 {
    id as usize as *const u16
}

unsafe extern "system" fn name_cb(
    _module: isize,
    _type_: *const u16,
    name: *const u16,
    lparam: isize,
) -> i32 {
    // 只接受整数型 ID（字符串型名称跳过）
    if !name.is_null() {
        let raw = name as usize;
        if raw >> 16 == 0 {
            let v = (raw & 0xFFFF) as u16;
            let list = &mut *(lparam as *mut Vec<u16>);
            list.push(v);
        }
    }
    1 // 继续枚举
}

unsafe extern "system" fn lang_cb(
    _module: isize,
    _type_: *const u16,
    _name: *const u16,
    lang: u16,
    lparam: isize,
) -> i32 {
    let list = &mut *(lparam as *mut Vec<u16>);
    list.push(lang);
    1 // 继续枚举
}

struct ResRef {
    id: u16,
    lang: u16,
}

unsafe fn collect_refs(module: isize, rt: *const u16) -> Vec<ResRef> {
    let mut ids: Vec<u16> = Vec::new();
    EnumResourceNamesW(module, rt, Some(name_cb), &mut ids as *mut _ as isize);
    let mut out = Vec::new();
    for id in ids {
        let mut langs: Vec<u16> = Vec::new();
        EnumResourceLanguagesW(module, rt, int_id(id), Some(lang_cb), &mut langs as *mut _ as isize);
        if langs.is_empty() {
            out.push(ResRef { id, lang: 0x0409 });
        } else {
            for lang in langs {
                out.push(ResRef { id, lang });
            }
        }
    }
    out
}

/// GRPICONDIR：reserved(2) type(2) count(2) + count × GRPICONDIRENTRY(14)
fn group_blob(images: &[IconImage]) -> Vec<u8> {
    let n = images.len();
    let mut out = Vec::with_capacity(6 + n * 14);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(n as u16).to_le_bytes());
    for (i, img) in images.iter().enumerate() {
        out.push(img.width);
        out.push(img.height);
        out.push(0); // bColorCount
        out.push(0); // bReserved
        out.extend_from_slice(&img.planes.to_le_bytes());
        out.extend_from_slice(&img.bit_count.to_le_bytes());
        out.extend_from_slice(&(img.data.len() as u32).to_le_bytes());
        out.extend_from_slice(&((i + 1) as u16).to_le_bytes());
    }
    out
}

fn wide_path(path: &Path) -> Vec<u16> {
    OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// 用给定图标图像替换 exe 的图标资源
pub fn embed_icon(exe: &Path, images: &[IconImage]) -> Result<(), String> {
    if images.is_empty() {
        return Err("图标文件中没有可用图像".into());
    }
    let wide = wide_path(exe);

    unsafe {
        // 1) 枚举旧图标资源，记录 (ID, 语言) 与首个图标组 ID/语言
        let module = LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0x2 | 0x20);
        if module == 0 {
            return Err("加载产物失败（文件被占用？）".into());
        }
        let icons = collect_refs(module, RT_ICON);
        let groups = collect_refs(module, RT_GROUP_ICON);
        FreeLibrary(module);

        let group_id = groups.first().map(|g| g.id).unwrap_or(1);
        let lang = groups.first().map(|g| g.lang).unwrap_or(0x0409);
        let group_data = group_blob(images);

        // 2) 删除旧资源并写入新资源（同一事务内完成）
        let handle = BeginUpdateResourceW(wide.as_ptr(), 0);
        if handle == 0 {
            return Err("图标改写失败：BeginUpdateResource（文件被占用？）".into());
        }
        let fail = |h: isize, msg: &str| -> String {
            EndUpdateResourceW(h, 1);
            msg.to_string()
        };

        for r in &icons {
            if UpdateResourceW(handle, RT_ICON, int_id(r.id), r.lang, std::ptr::null(), 0) == 0 {
                return Err(fail(handle, "图标改写失败：删除旧图标资源出错"));
            }
        }
        for r in &groups {
            if UpdateResourceW(handle, RT_GROUP_ICON, int_id(r.id), r.lang, std::ptr::null(), 0) == 0 {
                return Err(fail(handle, "图标改写失败：删除旧图标组出错"));
            }
        }
        for (i, img) in images.iter().enumerate() {
            let id = (i + 1) as u16;
            if UpdateResourceW(
                handle,
                RT_ICON,
                int_id(id),
                lang,
                img.data.as_ptr(),
                img.data.len() as u32,
            ) == 0
            {
                return Err(fail(handle, "图标写入失败：写入图标资源出错"));
            }
        }
        if UpdateResourceW(
            handle,
            RT_GROUP_ICON,
            int_id(group_id),
            lang,
            group_data.as_ptr(),
            group_data.len() as u32,
        ) == 0
        {
            return Err(fail(handle, "图标改写失败：写入图标组出错"));
        }
        if EndUpdateResourceW(handle, 0) == 0 {
            return Err("图标改写失败：EndUpdateResource 提交出错".into());
        }
    }
    Ok(())
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(lpLibFileName: *const u16, hFile: *mut u8, dwFlags: u32) -> isize;
    fn FreeLibrary(hLibModule: isize) -> i32;
    fn EnumResourceNamesW(
        hModule: isize,
        lpType: *const u16,
        lpEnumFunc: Option<unsafe extern "system" fn(isize, *const u16, *const u16, isize) -> i32>,
        lParam: isize,
    ) -> i32;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 生成一张 w×h 的测试 PNG（渐变色块，带 alpha）
    fn make_png(w: u32, h: u32) -> Vec<u8> {
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let o = ((y * w + x) * 4) as usize;
                rgba[o] = (x * 255 / w.max(1)) as u8;
                rgba[o + 1] = (y * 255 / h.max(1)) as u8;
                rgba[o + 2] = 128;
                rgba[o + 3] = 255;
            }
        }
        encode_png(&rgba, w, h).unwrap()
    }

    fn sizes(load: &IconLoad) -> Vec<u32> {
        load.images.iter().map(|i| dim_value(i.width)).collect()
    }

    #[test]
    fn 大图自动缩放并补齐小尺寸() {
        let png = make_png(1024, 1024);
        let load = build_from_png(&png, "big.png").unwrap();
        assert_eq!(sizes(&load), vec![16, 24, 32, 48, 64, 128, 256]);
        // 主尺寸是 256 PNG
        let master = load
            .images
            .iter()
            .find(|i| dim_value(i.width) == 256)
            .unwrap();
        assert_eq!(png_size(&master.data), Some((256, 256)));
        assert!(load.note.as_ref().unwrap().contains("1024×1024"));
        // 小尺寸是 32bpp DIB，且真实尺寸与条目一致
        for img in load.images.iter().filter(|i| dim_value(i.width) < 256) {
            assert!(!is_png(&img.data));
            assert_eq!(
                entry_size(img),
                Some((dim_value(img.width), dim_value(img.height)))
            );
        }
    }

    #[test]
    fn 非正方形按比例居中不拉伸() {
        // 200×100：两边都没超过 256，只是形状不是正方形
        let png = make_png(200, 100);
        let load = build_from_png(&png, "wide.png").unwrap();
        let master = load
            .images
            .iter()
            .find(|i| dim_value(i.width) == 200)
            .unwrap();
        let (w, h) = png_size(&master.data).unwrap();
        assert_eq!((w, h), (200, 200));
        let (_, _, rgba) = decode_png(&master.data, "x").unwrap();
        // 上下留空：第一行全透明，中间行有像素
        assert_eq!(rgba[3], 0);
        let mid = (100 * 200 + 100) * 4;
        assert_eq!(rgba[mid + 3], 255);
        assert!(load.note.as_ref().unwrap().contains("非正方形"));

        // 800×400：既超尺寸又非正方形，先缩到 256 再居中
        let big = build_from_png(&make_png(800, 400), "wide2.png").unwrap();
        let master = big
            .images
            .iter()
            .find(|i| dim_value(i.width) == 256)
            .unwrap();
        assert_eq!(png_size(&master.data), Some((256, 256)));
        let (_, _, rgba) = decode_png(&master.data, "x").unwrap();
        assert_eq!(rgba[3], 0);
        assert_eq!(rgba[(128 * 256 + 128) * 4 + 3], 255);
    }

    #[test]
    fn 小图标不放大且补齐更小尺寸() {
        let png = make_png(48, 48);
        let load = build_from_png(&png, "small.png").unwrap();
        assert_eq!(sizes(&load), vec![16, 24, 32, 48]);
        assert!(load.note.is_none());
    }

    #[test]
    fn 预览大图会缩小() {
        let png = make_png(1024, 512);
        let small = png_preview(&png, 512).unwrap();
        let (w, h) = png_size(&small).unwrap();
        assert_eq!((w, h), (512, 256));
        // 未超限的图像原样返回
        let tiny = make_png(64, 64);
        assert_eq!(png_preview(&tiny, 512).unwrap(), tiny);
    }

    #[test]
    fn dib头部与掩码符合规范() {
        let rgba = vec![255u8; 32 * 32 * 4];
        let img = dib_image(&rgba, 32);
        assert_eq!(img.width, 32);
        assert_eq!(u32le(&img.data, 0), 40);
        assert_eq!(i32le(&img.data, 4), 32);
        assert_eq!(i32le(&img.data, 8), 64);
        assert_eq!(u16le(&img.data, 14), 32);
        assert_eq!(img.data.len(), 40 + 32 * 32 * 4 + 4 * 32);
        // 不透明像素在掩码里为 0
        let mask = &img.data[40 + 32 * 32 * 4..];
        assert!(mask.iter().all(|b| *b == 0));
    }
}
