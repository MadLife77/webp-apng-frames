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
        // 导出帧以速度优先：fdeflate 比默认的 flate2 明显更快，仍是无损 PNG
        enc.set_compression(png::Compression::Fast);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(rgba).map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// JPEG 无 alpha：先按白底合成再编码。
fn encode_jpeg(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let mut rgb = vec![0u8; rgba.len() / BPP * 3];
    for (d, px) in rgb.chunks_exact_mut(3).zip(rgba.chunks_exact(BPP)) {
        let a = px[3] as u32;
        if a == 255 {
            d.copy_from_slice(&px[..3]);
        } else {
            let inv = 255 - a;
            for c in 0..3 {
                let v = (px[c] as u32 * a + 255 * inv) / 255;
                d[c] = v as u8;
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
    crc32fast::hash(data)
}

/// 流式 store-only ZIP 写入器：边编码边落盘，只保留很小的中央目录，
/// 不再把所有条目字节同时攒在内存里。
pub struct ZipWriter<W: Write> {
    w: W,
    central: Vec<u8>,
    entries: u32,
    offset: u32,
}

impl<W: Write> ZipWriter<W> {
    pub fn new(w: W) -> Self {
        Self {
            w,
            central: Vec::new(),
            entries: 0,
            offset: 0,
        }
    }

    pub fn add_entry(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let start = self.offset;
        let size = data.len() as u32;

        let mut local = [0u8; 30];
        local[0..4].copy_from_slice(&0x0403_4b50u32.to_le_bytes());
        local[4..6].copy_from_slice(&20u16.to_le_bytes());
        local[6..8].copy_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 名
        local[14..18].copy_from_slice(&crc.to_le_bytes());
        local[18..22].copy_from_slice(&size.to_le_bytes());
        local[22..26].copy_from_slice(&size.to_le_bytes());
        local[26..28].copy_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        self.w.write_all(&local)?;
        self.w.write_all(name_bytes)?;
        self.w.write_all(data)?;

        self.central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        self.central.extend_from_slice(&20u16.to_le_bytes());
        self.central.extend_from_slice(&20u16.to_le_bytes());
        self.central.extend_from_slice(&0x0800u16.to_le_bytes());
        self.central.extend_from_slice(&0u16.to_le_bytes());
        self.central.extend_from_slice(&0u16.to_le_bytes());
        self.central.extend_from_slice(&0u16.to_le_bytes());
        self.central.extend_from_slice(&crc.to_le_bytes());
        self.central.extend_from_slice(&size.to_le_bytes());
        self.central.extend_from_slice(&size.to_le_bytes());
        self.central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        self.central.extend_from_slice(&0u16.to_le_bytes());
        self.central.extend_from_slice(&0u16.to_le_bytes());
        self.central.extend_from_slice(&0u16.to_le_bytes());
        self.central.extend_from_slice(&0u16.to_le_bytes());
        self.central.extend_from_slice(&0u32.to_le_bytes());
        self.central.extend_from_slice(&start.to_le_bytes());
        self.central.extend_from_slice(name_bytes);

        self.offset = start + 30 + name_bytes.len() as u32 + size;
        self.entries += 1;
        Ok(())
    }

    pub fn finish(mut self) -> std::io::Result<W> {
        let cd_offset = self.offset;
        let cd_size = self.central.len() as u32;
        self.w.write_all(&self.central)?;
        let mut tail = [0u8; 22];
        tail[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
        let count = self.entries as u16;
        tail[8..10].copy_from_slice(&count.to_le_bytes());
        tail[10..12].copy_from_slice(&count.to_le_bytes());
        tail[12..16].copy_from_slice(&cd_size.to_le_bytes());
        tail[16..20].copy_from_slice(&cd_offset.to_le_bytes());
        self.w.write_all(&tail)?;
        self.w.flush()?;
        Ok(self.w)
    }
}

pub fn make_zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Vec::new());
    for (name, data) in entries {
        zip.add_entry(name, data).expect("写入内存 Vec 不会失败");
    }
    zip.finish().expect("写入内存 Vec 不会失败")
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
    fn streaming_zip_writer_matches_make_zip() {
        let entries = vec![
            ("a.png".to_string(), vec![1, 2, 3]),
            ("frame_0002.png".to_string(), vec![4, 5, 6, 7]),
        ];
        let expected = make_zip(&entries);
        let mut zw = ZipWriter::new(Vec::new());
        for (name, data) in &entries {
            zw.add_entry(name, data).unwrap();
        }
        let got = zw.finish().unwrap();
        assert_eq!(got, expected);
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
