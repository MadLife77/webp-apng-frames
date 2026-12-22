//! 第三层：导出。
//!
//! 只做一件事：把一帧 RGBA8 画布写成 PNG，命名可预期。
//! 批量、重编码、原始子帧导出留到后续，接口按 `frame_XXXX.png` 约定固定下来。

use std::error::Error;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use png::{BitDepth, ColorType, Encoder};

pub type ExportResult<T> = Result<T, Box<dyn Error>>;

/// 稳定命名：frame_0001.png 起（1 基，4 位补零）。
pub fn frame_file_name(index: u32) -> String {
    format!("frame_{:04}.png", index + 1)
}

pub fn frame_path(dir: &Path, index: u32) -> PathBuf {
    dir.join(frame_file_name(index))
}

/// 写单帧 PNG。`rgba` 必须是 `width*height*4` 字节。
pub fn write_png(
    dir: &Path,
    index: u32,
    rgba: &[u8],
    width: u32,
    height: u32,
) -> ExportResult<PathBuf> {
    let expected = width as usize * height as usize * 4;
    if rgba.len() != expected {
        return Err(format!(
            "画布尺寸不符：期望 {expected} 字节，实际 {}",
            rgba.len()
        )
        .into());
    }
    std::fs::create_dir_all(dir)?;
    let path = frame_path(dir, index);

    let file = BufWriter::with_capacity(64 * 1024, File::create(&path)?);
    let mut enc = Encoder::new(file, width, height);
    enc.set_color(ColorType::Rgba);
    enc.set_depth(BitDepth::Eight);
    // 导出帧以速度优先：fdeflate 比默认的 flate2 明显更快，仍是无损 PNG
    enc.set_compression(png::Compression::Fast);
    let mut writer = enc.write_header()?;
    writer.write_image_data(rgba)?;
    writer.finish()?;

    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn naming_is_one_based_and_padded() {
        assert_eq!(frame_file_name(0), "frame_0001.png");
        assert_eq!(frame_file_name(9), "frame_0010.png");
        assert_eq!(frame_file_name(9999), "frame_10000.png");
    }

    #[test]
    fn rejects_wrong_canvas_size() {
        let dir = std::env::temp_dir().join("wapng_export_test");
        let err = write_png(&dir, 0, &[0u8; 8], 4, 4).unwrap_err();
        assert!(err.to_string().contains("画布尺寸不符"));
    }

    #[test]
    fn writes_readable_png() {
        let dir = std::env::temp_dir().join("wapng_export_ok");
        let _ = std::fs::remove_dir_all(&dir);
        let rgba = vec![200u8; 2 * 2 * 4];
        let p = write_png(&dir, 0, &rgba, 2, 2).unwrap();
        assert!(p.exists());
        // 回读校验
        let d = png::Decoder::new(std::io::BufReader::new(File::open(&p).unwrap()));
        let mut r = d.read_info().unwrap();
        let mut buf = vec![0u8; r.output_buffer_size().unwrap()];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (2, 2));
        assert_eq!(info.color_type, ColorType::Rgba);
    }
}
