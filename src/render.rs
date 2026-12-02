//! 导出编码：合成帧 RGBA8 → PNG / JPEG / WebP，以及 store-only ZIP。

use std::io::Write;
use std::path::PathBuf;

use jpeg_encoder::{ColorType as JColor, Encoder as JpegEncoder};

use crate::decode::BPP;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Png,
    Jpeg,
    WebpLossy,
    WebpLossless,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 4] = [
        ExportFormat::Png,
        ExportFormat::Jpeg,
        ExportFormat::WebpLossy,
        ExportFormat::WebpLossless,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Png => "PNG（无损）",
            ExportFormat::Jpeg => "JPEG（有损）",
            ExportFormat::WebpLossy => "WebP（有损）",
            ExportFormat::WebpLossless => "WebP（无损）",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            ExportFormat::Png => "png",
            ExportFormat::Jpeg => "jpg",
            ExportFormat::WebpLossy | ExportFormat::WebpLossless => "webp",
        }
    }

    pub fn encode(self, rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
        match self {
            ExportFormat::Png => encode_png(rgba, w, h),
            ExportFormat::Jpeg => encode_jpeg(rgba, w, h),
            ExportFormat::WebpLossy => encode_webp(rgba, w, h, true),
            ExportFormat::WebpLossless => encode_webp(rgba, w, h, false),
        }
    }
}

pub fn encode_png(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(rgba).map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// JPEG 无 alpha：先按白底合成再编码。
fn encode_jpeg(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let mut rgb = Vec::with_capacity(rgba.len() / BPP * 3);
    for px in rgba.chunks_exact(BPP) {
        let a = px[3] as u32;
        if a == 255 {
            rgb.extend_from_slice(&px[..3]);
        } else {
            let inv = 255 - a;
            for c in 0..3 {
                let v = (px[c] as u32 * a + 255 * inv) / 255;
                rgb.push(v as u8);
            }
        }
    }
    if w > u16::MAX as u32 || h > u16::MAX as u32 {
        return Err("尺寸超出 JPEG 上限".into());
    }
    let mut out = Vec::new();
    JpegEncoder::new(&mut out, 92)
        .encode(&rgb, w as u16, h as u16, JColor::Rgb)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

fn encode_webp(rgba: &[u8], w: u32, h: u32, lossy: bool) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut enc = image_webp::WebPEncoder::new(&mut out);
    let mut params = image_webp::EncoderParams::default();
    params.use_lossy = lossy;
    params.lossy_quality = 90;
    enc.set_params(params);
    enc.encode(rgba, w, h, image_webp::ColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// 稳定命名：frame_0001.png 起（1 基，4 位补零，超过 9999 自然进位）。
pub fn frame_name(index0: u32, ext: &str) -> String {
    format!("frame_{:04}.{}", index0 + 1, ext)
}

// ---- store-only ZIP（无压缩，仅存储）----

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (n, slot) in table.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *slot = c;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = (crc >> 8) ^ table[((crc ^ b as u32) & 0xFF) as usize];
    }
    crc ^ 0xFFFF_FFFF
}

pub fn make_zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    let mut offset = 0u32;

    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let start = out.len();

        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 名
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);

        offset += (out.len() - start) as u32;
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// 写文件，返回是否成功。
pub fn write_file(dir: &std::path::Path, name: &str, data: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(name);
    let mut f = std::fs::File::create(&path)?;
    f.write_all(data)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_is_stable() {
        assert_eq!(frame_name(0, "png"), "frame_0001.png");
        assert_eq!(frame_name(9, "jpg"), "frame_0010.jpg");
        assert_eq!(frame_name(12345, "webp"), "frame_12346.webp");
    }

    #[test]
    fn zip_header_is_valid() {
        let zip = make_zip(&[("a.png".to_string(), vec![1, 2, 3])]);
        assert_eq!(&zip[0..4], &0x0403_4b50u32.to_le_bytes());
        let tail = &zip[zip.len() - 22..];
        assert_eq!(&tail[0..4], &0x0605_4b50u32.to_le_bytes());
        assert_eq!(u16::from_le_bytes([tail[10], tail[11]]), 1);
    }

    #[test]
    fn png_roundtrip() {
        let rgba = vec![7u8; 2 * 2 * 4];
        let png = encode_png(&rgba, 2, 2).unwrap();
        assert_eq!(&png[1..4], b"PNG");
    }

    #[test]
    fn jpeg_and_webp_encode() {
        let rgba = vec![200u8; 8 * 8 * 4];
        let jpg = encode_jpeg(&rgba, 8, 8).unwrap();
        assert_eq!(&jpg[0..2], &[0xFF, 0xD8]);
        let w = encode_webp(&rgba, 8, 8, true).unwrap();
        assert_eq!(&w[0..4], b"RIFF");
    }
}
