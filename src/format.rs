//! 第一层：格式识别。
//!
//! 只读文件头字节，不构造解码器。APNG 与普通 PNG 共用同一签名，
//! 真正的「是不是动画」由解码层通过 acTL 块确认。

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

/// 按文件头判定格式。WebP 走 RIFF/WEBP 双签名，APNG 走 PNG 八字节签名。
pub fn detect(head: &[u8]) -> Option<Format> {
    if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return Some(Format::WebP);
    }
    if head.len() >= 8 && head[0..8] == PNG_SIG {
        return Some(Format::Apng);
    }
    None
}

pub fn sniff(path: &Path) -> Result<Format, Box<dyn Error>> {
    let mut head = [0u8; 12];
    let n = BufReader::new(File::open(path)?).read(&mut head)?;
    detect(&head[..n]).ok_or_else(|| {
        format!("无法识别的文件头（既不是 WebP 也不是 PNG）：{}", path.display()).into()
    })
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
}
