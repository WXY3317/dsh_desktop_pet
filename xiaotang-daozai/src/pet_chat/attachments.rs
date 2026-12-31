use std::path::{Path, PathBuf};

pub(super) fn is_image_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp")
    )
}

fn image_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        _ => "image/png",
    }
}

pub(super) fn build_multimodal_user_content(text: &str, attached: &[PathBuf]) -> serde_json::Value {
    use base64::Engine as _;
    let mut text_parts = String::from(text);
    let mut image_parts: Vec<serde_json::Value> = Vec::new();
    for path in attached {
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
        if is_image_path(path) {
            if let Ok(bytes) = std::fs::read(path) {
                if bytes.len() <= 10 * 1024 * 1024 {
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                    let mime = image_mime(path);
                    image_parts.push(serde_json::json!({
                        "type": "image_url",
                        "image_url": { "url": format!("data:{mime};base64,{b64}") }
                    }));
                }
            }
        } else if let Ok(raw) = std::fs::read(path) {
            let content = String::from_utf8_lossy(&raw);
            let snippet: String = content.chars().take(24_000).collect();
            text_parts.push_str(&format!("\n\n<attachment name=\"{name}\">\n{snippet}\n</attachment>"));
        }
    }
    if image_parts.is_empty() {
        serde_json::Value::String(text_parts)
    } else {
        let mut arr = vec![serde_json::json!({ "type": "text", "text": text_parts })];
        arr.extend(image_parts);
        serde_json::Value::Array(arr)
    }
}

#[cfg(windows)]
pub(super) fn pick_files_native() -> Vec<PathBuf> {
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
        SIGDN_FILESYSPATH,
    };
    let mut out = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Ok(dialog) = CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_ALL) {
            if let Ok(opts) = dialog.GetOptions() {
                let _ = dialog.SetOptions(opts | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST);
            }
            if dialog.Show(None).is_ok() {
                if let Ok(results) = dialog.GetResults() {
                    if let Ok(count) = results.GetCount() {
                        for i in 0..count {
                            if let Ok(item) = results.GetItemAt(i) {
                                if let Ok(pwstr) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                                    if let Ok(s) = pwstr.to_string() {
                                        if !s.is_empty() {
                                            out.push(PathBuf::from(s));
                                        }
                                    }
                                    CoTaskMemFree(Some(pwstr.0 as *const _));
                                }
                            }
                        }
                    }
                }
            }
        }
        CoUninitialize();
    }
    out
}

#[cfg(not(windows))]
pub(super) fn pick_files_native() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(windows)]
pub(super) fn is_os_ctrl_v_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe {
        let ctrl = (GetAsyncKeyState(0x11) as u16) & 0x8000 != 0; // VK_CONTROL
        let v = (GetAsyncKeyState(0x56) as u16) & 0x8000 != 0; // 'V'
        ctrl && v
    }
}

#[cfg(not(windows))]
pub(super) fn is_os_ctrl_v_down() -> bool {
    false
}

/// 尝试从 Windows 剪贴板读取复制的文件列表（资源管理器 Ctrl+C）、原生 PNG 截图（含 PixPin / Qt / Win+Shift+S）或 BMP/DIB 截图，
/// 存为临时图片路径供 Ctrl+V 粘贴发图（打字与语音通话模式均可用）。
#[cfg(windows)]
pub(super) fn try_paste_clipboard_attachments() -> Vec<PathBuf> {
    // 1. 优先识别在资源管理器 / 桌面 Ctrl+C 复制的文件（图片或文档）以及 PixPin 的 CF_HDROP
    if let Ok(files) = clipboard_win::get_clipboard::<Vec<String>, _>(clipboard_win::formats::FileList)
    {
        let valid: Vec<PathBuf> = files
            .into_iter()
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .collect();
        if !valid.is_empty() {
            return valid;
        }
    }

    let Some(home) = std::env::var_os("USERPROFILE") else {
        return Vec::new();
    };
    let dir = PathBuf::from(home).join(".dsh-pet").join("workbuddy-images");
    let _ = std::fs::create_dir_all(&dir);
    let ts = chrono::Utc::now().timestamp_millis();

    // 2. 原生 PNG 剪贴板格式（Win+Shift+S、Snipaste、PixPin Qt MIME、微信/QQ、浏览器复制图片）
    for fmt_name in [
        "PNG",
        "application/x-qt-windows-mime;value=\"PNG\"",
        "image/png",
    ] {
        if let Some(png_fmt) = clipboard_win::register_format(fmt_name) {
            if let Ok(_clip) = clipboard_win::Clipboard::new_attempts(5) {
                let mut png_bytes = Vec::new();
                if clipboard_win::raw::get_vec(png_fmt.get(), &mut png_bytes).is_ok()
                    && png_bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                {
                    let out = dir.join(format!("clip-{ts}.png"));
                    if std::fs::write(&out, &png_bytes).is_ok() {
                        return vec![out];
                    }
                }
            }
        }
    }

    // 3. 回退标准 Windows Bitmap/DIB 剪贴板格式（支持 24/32 位 BI_RGB 与 BI_BITFIELDS）
    if let Ok(bytes) = clipboard_win::get_clipboard::<Vec<u8>, _>(clipboard_win::formats::Bitmap) {
        if let Some(rgba) = decode_bmp_to_rgba(&bytes) {
            let out = dir.join(format!("clip-{ts}.png"));
            if rgba.save(&out).is_ok() {
                return vec![out];
            }
        }
    }

    Vec::new()
}

#[cfg(windows)]
fn decode_bmp_to_rgba(bytes: &[u8]) -> Option<image::RgbaImage> {
    // clipboard_win::formats::Bitmap 返回完整 BMP（14 字节 BITMAPFILEHEADER + DIB）
    if bytes.len() < 54 || &bytes[0..2] != b"BM" {
        return None;
    }
    let pixel_offset = u32::from_le_bytes(bytes[10..14].try_into().ok()?) as usize;
    let dib_header_size = u32::from_le_bytes(bytes[14..18].try_into().ok()?) as usize;
    let width = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
    let height_raw = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
    let bpp = u16::from_le_bytes(bytes[28..30].try_into().ok()?);
    let compression = u32::from_le_bytes(bytes[30..34].try_into().ok()?);
    if width <= 0 || height_raw == 0 || (bpp != 24 && bpp != 32) {
        return None;
    }
    // 0 = BI_RGB, 3 = BI_BITFIELDS
    if compression != 0 && compression != 3 {
        return None;
    }
    let w = width as u32;
    let h = height_raw.unsigned_abs();
    let top_down = height_raw < 0;
    let bpp_bytes = (bpp / 8) as usize;
    let row_stride = ((w as usize * bpp_bytes) + 3) & !3;
    if pixel_offset + row_stride * (h as usize) > bytes.len() {
        return None;
    }

    // BI_BITFIELDS 32 位按位掩码提取 RGB（兼容 Win11 截图工具与部分浏览器）
    let bitfields = if compression == 3 && bpp == 32 && bytes.len() >= 14 + dib_header_size.min(52) && bytes.len() >= 66 {
        let mask_off = if dib_header_size >= 52 { 14 + 40 } else { 14 + dib_header_size };
        if mask_off + 12 <= bytes.len() {
            let r_m = u32::from_le_bytes(bytes[mask_off..mask_off + 4].try_into().ok()?);
            let g_m = u32::from_le_bytes(bytes[mask_off + 4..mask_off + 8].try_into().ok()?);
            let b_m = u32::from_le_bytes(bytes[mask_off + 8..mask_off + 12].try_into().ok()?);
            if r_m != 0 && g_m != 0 && b_m != 0 {
                Some((r_m, g_m, b_m))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let extract_channel = |px: u32, mask: u32| -> u8 {
        let shift = mask.trailing_zeros();
        let max_v = mask >> shift;
        if max_v == 0 {
            return 0;
        }
        let raw = (px & mask) >> shift;
        ((raw * 255 + max_v / 2) / max_v).min(255) as u8
    };

    let mut out = image::RgbaImage::new(w, h);
    for y in 0..h {
        let src_y = if top_down { y } else { h - 1 - y } as usize;
        let row = &bytes[pixel_offset + src_y * row_stride..];
        for x in 0..w {
            let off = (x as usize) * bpp_bytes;
            let (r, g, b) = if let Some((r_m, g_m, b_m)) = bitfields {
                let px = u32::from_le_bytes([row[off], row[off + 1], row[off + 2], row[off + 3]]);
                (
                    extract_channel(px, r_m),
                    extract_channel(px, g_m),
                    extract_channel(px, b_m),
                )
            } else {
                (row[off + 2], row[off + 1], row[off])
            };
            out.put_pixel(x, y, image::Rgba([r, g, b, 255]));
        }
    }
    Some(out)
}

#[cfg(not(windows))]
pub(super) fn try_paste_clipboard_attachments() -> Vec<PathBuf> {
    Vec::new()
}
