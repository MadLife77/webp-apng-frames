//! 剪贴板粘贴：把剪贴板里的图片读成 RGBA 画布。
//!
//! 界面上一直写着「也可直接 Ctrl+V 粘贴图片」，但此前**从未实现**：
//! 窗口没有处理 `WM_KEYDOWN`，也没有任何剪贴板代码。
//! 这里补上实现，支持两种常见格式：
//!
//! - `CF_DIBV5`（17）：带 alpha 的 DIB，现代应用常用；
//! - `CF_DIB`（8）：设备无关位图，截图工具最常见。
//!
//! 剪贴板里的 DIB 像素是 **BGRA**，行序可能是自顶向下也可能是自底向上，
//! 这里统一转成自顶向下的 RGBA 供上层使用。

use windows_sys::Win32::Foundation::{HGLOBAL, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

use crate::decode::BPP;

/// 剪贴板里的图片（RGBA8，宽高已知）。
pub struct ClipImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// 粘贴失败的原因。
pub enum PasteError {
    /// 剪贴板里没有图片
    NoImage,
    /// 剪贴板被其它程序占用
    Busy,
    /// 剪贴板里的位图格式无法识别
    Unsupported,
    /// 位图尺寸非法或过大
    BadSize,
}

impl PasteError {
    pub fn message(&self) -> &'static str {
        match self {
            PasteError::NoImage => "剪贴板里没有图片（请先复制一张图片）",
            PasteError::Busy => "剪贴板正被其它程序占用，请稍后重试",
            PasteError::Unsupported => "剪贴板里的图片格式无法识别",
            PasteError::BadSize => "剪贴板里的图片尺寸异常",
        }
    }
}

/// 上限：防止一张超大位图把内存吃光（1600×1600 已远超常用截图尺寸）。
const MAX_PIXELS: u64 = 1600 * 1600;

/// 读取剪贴板里的图片。失败时返回可读原因，不 panic、不静默。
pub fn read_clipboard_image(hwnd: HWND) -> Result<ClipImage, PasteError> {
    const CF_DIB: u32 = 8;
    const CF_DIBV5: u32 = 17;

    // 优先试 V5（带 alpha）
    let format = unsafe {
        if IsClipboardFormatAvailable(CF_DIBV5) != 0 {
            CF_DIBV5
        } else if IsClipboardFormatAvailable(CF_DIB) != 0 {
            CF_DIB
        } else {
            return Err(PasteError::NoImage);
        }
    };

    if unsafe { OpenClipboard(hwnd) } == 0 {
        return Err(PasteError::Busy);
    }
    // 拿到数据后**必须**关闭剪贴板，否则其它程序无法再访问它。
    let result = unsafe { read_dib(format) };
    unsafe { CloseClipboard() };
    result
}

/// 读取并转换 DIB。
unsafe fn read_dib(format: u32) -> Result<ClipImage, PasteError> {
    let handle = GetClipboardData(format);
    if handle.is_null() {
        return Err(PasteError::NoImage);
    }
    let hglobal = handle as HGLOBAL;

    let size = GlobalSize(hglobal);
    if size < 40 {
        return Err(PasteError::Unsupported);
    }
    let ptr = GlobalLock(hglobal);
    if ptr.is_null() {
        return Err(PasteError::Unsupported);
    }
    let result = convert_dib(ptr as *const u8, size);
    GlobalUnlock(hglobal);
    result
}

/// 把 DIB 像素转成 RGBA。
unsafe fn convert_dib(ptr: *const u8, size: usize) -> Result<ClipImage, PasteError> {
    let bytes = std::slice::from_raw_parts(ptr, size);

    // BITMAPINFOHEADER：biSize(4) biWidth(4) biHeight(4) biPlanes(2) biBitCount(2) ...
    if bytes.len() < 40 {
        return Err(PasteError::Unsupported);
    }
    let bi_width = i32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let bi_height = i32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let bi_bit_count = u16::from_le_bytes([bytes[14], bytes[15]]) as i32;
    let header_size = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;

    // 高度为负表示自顶向下；取绝对值
    let height_abs = bi_height.unsigned_abs();
    let width = bi_width.unsigned_abs();

    if width == 0 || height_abs == 0 {
        return Err(PasteError::BadSize);
    }
    if width as u64 * height_abs as u64 > MAX_PIXELS {
        return Err(PasteError::BadSize);
    }
    if bi_bit_count != 32 && bi_bit_count != 24 {
        return Err(PasteError::Unsupported);
    }

    // 像素数据起点：BITMAPINFOHEADER 之后。24 位时每行按 4 字节对齐。
    let bytes_per_pixel = (bi_bit_count / 8) as usize;
    let row_stride = if bi_bit_count == 24 {
        (width as usize * 3 + 3) & !3
    } else {
        width as usize * 4
    };
    let pixel_offset = header_size.max(40);
    let rows_needed = row_stride.checked_mul(height_abs as usize).ok_or(PasteError::BadSize)?;
    if pixel_offset.checked_add(rows_needed).ok_or(PasteError::BadSize)? > bytes.len() {
        return Err(PasteError::BadSize);
    }

    // DIB 像素是 BGRA；biHeight > 0 表示自底向上
    let top_down = bi_height < 0;

    let mut rgba = vec![0u8; width as usize * height_abs as usize * BPP];
    for row in 0..height_abs as usize {
        let src_row = if top_down {
            row
        } else {
            height_abs as usize - 1 - row
        };
        let src_off = pixel_offset + src_row * row_stride;
        let dst_off = row * width as usize * BPP;
        for x in 0..width as usize {
            let s = src_off + x * bytes_per_pixel;
            let d = dst_off + x * BPP;
            rgba[d] = bytes[s + 2]; // R
            rgba[d + 1] = bytes[s + 1]; // G
            rgba[d + 2] = bytes[s]; // B
            // 24 位 DIB 的第 4 字节是填充位，按不透明处理
            rgba[d + 3] = if bytes_per_pixel == 4 { bytes[s + 3] } else { 255 };
        }
    }

    Ok(ClipImage {
        width,
        height: height_abs,
        rgba,
    })
}
