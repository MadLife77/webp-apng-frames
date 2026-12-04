//! 第一层：格式识别。
//!
//! 只读文件头字节，不构造解码器。APNG 与普通 PNG 共用同一签名，
//! 真正的「是不是动画」由解码层通过 acTL 块确认。
//!
//! 识别**只认文件内容，不看扩展名**：把 .webp 改名成 .png 也能正确识别，
//! 反过来一样。因此「拖进来却认不出」不可能是扩展名的问题，
//! 只可能是文件本身不是受支持的格式 —— 这种情况会给出**具体原因**
//! （见 `DetectError`），而不是笼统的「无法识别」。

use std::error::Error;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

pub const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    WebP,
    Apng,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Format::WebP => "WebP",
            Format::Apng => "APNG",
        }
    }
}

/// 文件头识别失败的原因。
///
/// 目的是把「无法识别」拆成用户能据此行动的几种情况：
/// 空文件、太短、认得出是别的图片格式、完全不认识。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectError {
    /// 空文件（0 字节）
    Empty,
    /// 太短，连 8 字节签名都读不满
    TooShort,
    /// 认得出容器/格式，但不是本工具支持的图片格式
    OtherFormat(&'static str),
    /// 完全无法识别的二进制内容
    Unknown,
}

impl DetectError {
    /// 生成给用户看的完整提示（含文件名）。
    pub fn message(self, path: &Path) -> String {
        let name = path.display();
        match self {
            DetectError::Empty => {
                format!("文件为空（0 字节），不是有效的图片：{name}")
            }
            DetectError::TooShort => {
                format!("文件太小，读不出完整的文件头，不是有效的图片：{name}")
            }
            DetectError::OtherFormat(what) => {
                format!("这是 {what}；本工具只支持 WebP 与 APNG（PNG）：{name}")
            }
            DetectError::Unknown => {
                format!(
                    "无法识别的文件头：既不是 WebP（RIFF/WEBP 签名），也不是 PNG（8 字节签名）：{name}"
                )
            }
        }
    }
}

/// 按文件头判定格式。WebP 走 RIFF/WEBP 双签名，APNG 走 PNG 八字节签名。
pub fn detect(head: &[u8]) -> Option<Format> {
    detect_reason(head).ok()
}

/// 按文件头判定格式，失败时给出**具体**原因。
pub fn detect_reason(head: &[u8]) -> Result<Format, DetectError> {
    if head.is_empty() {
        return Err(DetectError::Empty);
    }
    if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return Ok(Format::WebP);
    }
    if head.len() >= 8 && head[0..8] == PNG_SIG {
        return Ok(Format::Apng);
    }
    if head.len() < 8 {
        return Err(DetectError::TooShort);
    }

    // 常见的其它格式：点名道姓地提示，而不是「无法识别」
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Err(DetectError::OtherFormat("JPEG 图片"));
    }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return Err(DetectError::OtherFormat("GIF 图片"));
    }
    if head.starts_with(b"BM") {
        return Err(DetectError::OtherFormat("BMP 图片"));
    }
    if head.starts_with(b"PK\x03\x04") {
        return Err(DetectError::OtherFormat("ZIP 压缩包"));
    }
    if head.starts_with(b"\xff\x0a") {
        return Err(DetectError::OtherFormat("JPEG XL 图片"));
    }
    if head.starts_with(b"qoif") {
        return Err(DetectError::OtherFormat("QOI 图片"));
    }
    if head.starts_with(b"II*\x00") || head.starts_with(b"MM\x00*") {
        return Err(DetectError::OtherFormat("TIFF 图片"));
    }
    if head.starts_with(b"RIFF") {
        return Err(DetectError::OtherFormat("RIFF 容器（不是 WebP）"));
    }
    if head.starts_with(&[0x00, 0x00, 0x00, 0x18]) || head.starts_with(&[0x00, 0x00, 0x00, 0x1C]) {
        return Err(DetectError::OtherFormat("HEIF/HEIC 图片"));
    }
    Err(DetectError::Unknown)
}

/// 读取文件头并判定格式。
///
/// 目录、空文件、损坏文件都会得到可读的错误信息，不会静默失败。
pub fn sniff(path: &Path) -> Result<Format, Box<dyn Error>> {
    let meta = std::fs::metadata(path)?;
    if meta.is_dir() {
        return Err(format!(
            "这是一个文件夹，无法作为图片处理：{}",
            path.display()
        )
        .into());
    }
    let mut head = [0u8; 12];
    let n = BufReader::new(File::open(path)?).read(&mut head)?;
    detect_reason(&head[..n]).map_err(|e| e.message(path).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_both_containers() {
        let mut webp = vec![0u8; 12];
        webp[0..4].copy_from_slice(b"RIFF");
        webp[8..12].copy_from_slice(b"WEBP");
        assert_eq!(detect(&webp), Some(Format::WebP));

        let png = PNG_SIG.to_vec();
        assert_eq!(detect(&png), Some(Format::Apng));

        assert_eq!(detect(b"GIF89a"), None);
        assert_eq!(detect(b"RIFF"), None); // 太短，不能误判
    }

    #[test]
    fn empty_and_short_are_distinguished() {
        assert_eq!(detect_reason(b""), Err(DetectError::Empty));
        assert_eq!(detect_reason(b"RIFF"), Err(DetectError::TooShort));
    }

    #[test]
    fn other_formats_are_named() {
        assert_eq!(
            detect_reason(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0, 0, 0, 0, 0, 0, 0]),
            Err(DetectError::OtherFormat("JPEG 图片"))
        );
        assert_eq!(
            detect_reason(b"GIF89a12345678"),
            Err(DetectError::OtherFormat("GIF 图片"))
        );
    }

    #[test]
    fn content_wins_over_extension() {
        // 同一串字节无论叫什么，识别结果都一样
        let mut webp = vec![0u8; 12];
        webp[0..4].copy_from_slice(b"RIFF");
        webp[8..12].copy_from_slice(b"WEBP");
        assert_eq!(detect_reason(&webp), Ok(Format::WebP));
        assert_eq!(detect_reason(&PNG_SIG), Ok(Format::Apng));
    }
}
