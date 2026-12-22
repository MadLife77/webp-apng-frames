//! WebP 路径。
//!
//! `image-webp` 的 `read_frame` 内部是 `assert!(self.is_animated())` ——
//! 对**静态** WebP 调用它会直接 panic（进程退出码 101）。
//! 本文件因此分成两条路：
//!
//! - **动态**（VP8X 带动画标志 + ANMF 帧）：用 `read_frame` 逐帧读取，
//!   它内部已把子帧合成到画布上；
//! - **静态**（VP8 / VP8L）：用 `read_image` 读一张图，按**单帧**处理。
//!
//! 两条路都在调用前用 `is_animated()` 判定，从根上避开那个 assert。
//!
//! 此外这里做**轻量 RIFF 扫描**，只读 ANMF 头，不重复解码像素，
//! 用来取每帧的偏移 / 时长 / blend / dispose。

use std::error::Error;
use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;

use image_webp::{LoopCount, WebPDecoder};

use super::{
    AnimInfo, Blend, DecodeResult, Dispose, FrameMeta, FrameSource, BPP,
};
use crate::format::Format;

pub struct WebPSource {
    decoder: WebPDecoder<BufReader<File>>,
    info: AnimInfo,
    frames: Vec<AnmfHeader>,
    has_alpha: bool,
    buf: Vec<u8>,
    index: u32,
    /// 静态 WebP 只有一帧
    single: bool,
}

#[derive(Debug, Clone, Copy)]
struct AnmfHeader {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    duration_ms: u32,
    blend: Blend,
    dispose: Dispose,
}

impl WebPSource {
    pub fn open(path: &Path) -> DecodeResult<Self> {
        let file_size = std::fs::metadata(path)?.len();
        let mut file = File::open(path)?;
        let frames = scan_anmf(&mut file)?;
        file.seek(std::io::SeekFrom::Start(0))?;

        let decoder = WebPDecoder::new(BufReader::new(file))?;
        let (width, height) = decoder.dimensions();
        let has_alpha = decoder.has_alpha();
        let loop_count = match decoder.loop_count() {
            LoopCount::Forever => 0,
            LoopCount::Times(n) => n.get() as u32,
        };

        // is_animated() 决定走哪条路：
        // 动态 -> read_frame 逐帧；静态 -> read_image 读一张。
        // 之前这里用 num_frames()==0 来判断，而 num_frames 只在遇到 ANMF 时才自增，
        // 于是**静态** WebP 被判成「不是动画」而直接报错（用户表现为「认不出」）。
        let animated = decoder.is_animated();
        let frame_count = if animated {
            decoder.num_frames()
        } else {
            1
        };
        if frame_count == 0 {
            return Err("该 WebP 的动画帧数为 0，文件可能已损坏".into());
        }
        if width == 0 || height == 0 {
            return Err("该 WebP 的画布尺寸为 0，文件可能已损坏".into());
        }
        let buf_len = decoder.output_buffer_size().ok_or("画布过大")?;

        let info = AnimInfo {
            format: Format::WebP,
            width,
            height,
            frame_count,
            loop_count,
            has_alpha,
            file_size,
        };

        Ok(Self {
            decoder,
            info,
            frames,
            has_alpha,
            buf: vec![0u8; buf_len],
            index: 0,
            single: !animated,
        })
    }
}

impl FrameSource for WebPSource {
    fn info(&self) -> &AnimInfo {
        &self.info
    }

    fn next_frame(&mut self, canvas: &mut Vec<u8>) -> DecodeResult<Option<FrameMeta>> {
        if self.index >= self.info.frame_count {
            return Ok(None);
        }

        // 静态图：用 read_image 读一次；动画：用 read_frame 逐帧。
        // 两者互斥，绝不会对静态图调用 read_frame（那会触发 assert 而 panic）。
        let duration = if self.single {
            self.decoder.read_image(&mut self.buf)?;
            0
        } else {
            match self.decoder.read_frame(&mut self.buf) {
                Ok(d) => d,
                Err(image_webp::DecodingError::NoMoreFrames) => return Ok(None),
                Err(e) => return Err(Box::new(e) as Box<dyn Error>),
            }
        };

        // 无 alpha 时 read_frame 输出 RGB8，统一补成 RGBA
        canvas.clear();
        if self.has_alpha {
            canvas.extend_from_slice(&self.buf);
        } else {
            let pixels = self.buf.len() / 3;
            // 先整体填 255，再只写 RGB：省掉逐像素写 alpha
            canvas.resize(pixels * BPP, 255);
            for (d, s) in canvas.chunks_exact_mut(BPP).zip(self.buf.chunks_exact(3)) {
                d[0] = s[0];
                d[1] = s[1];
                d[2] = s[2];
            }
        }

        let hdr = self.frames.get(self.index as usize).copied().unwrap_or(AnmfHeader {
            x: 0,
            y: 0,
            width: self.info.width,
            height: self.info.height,
            duration_ms: duration,
            blend: Blend::Over,
            dispose: Dispose::None,
        });

        let meta = FrameMeta {
            index: self.index,
            delay_ms: if hdr.duration_ms == 0 {
                duration
            } else {
                hdr.duration_ms
            },
            x: hdr.x,
            y: hdr.y,
            width: hdr.width,
            height: hdr.height,
            blend: hdr.blend,
            dispose: hdr.dispose,
        };
        self.index += 1;
        Ok(Some(meta))
    }
}

fn u24(b: &[u8]) -> u32 {
    b[0] as u32 | (b[1] as u32) << 8 | (b[2] as u32) << 16
}

/// 只走一遍 chunk 表，收集 ANMF 头。不碰 VP8/VP8L 负载。
///
/// 缓冲故意开得很小：每个 chunk 只读 8 字节头（ANMF 再多 16 字节），
/// 用默认 8KB 缓冲会导致每帧白读 8KB。
fn scan_anmf(file: &mut File) -> DecodeResult<Vec<AnmfHeader>> {
    let mut f = BufReader::with_capacity(32, file);
    let mut head = [0u8; 12];
    f.read_exact(&mut head)?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WEBP" {
        return Err("不是 WebP 文件".into());
    }
    let end = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as u64 + 8;

    let mut frames = Vec::new();
    let mut pos = 12u64;
    let mut fourcc = [0u8; 4];
    let mut size_raw = [0u8; 4];

    while pos + 8 <= end {
        f.seek(std::io::SeekFrom::Start(pos))?;
        if f.read_exact(&mut fourcc).is_err() || f.read_exact(&mut size_raw).is_err() {
            break;
        }
        let size = u32::from_le_bytes(size_raw) as u64;
        let padded = size + (size & 1);

        if &fourcc == b"ANMF" && size >= 16 {
            let mut hdr = [0u8; 16];
            f.read_exact(&mut hdr)?;
            let flags = hdr[15];
            frames.push(AnmfHeader {
                x: u24(&hdr[0..3]) * 2,
                y: u24(&hdr[3..6]) * 2,
                width: u24(&hdr[6..9]) + 1,
                height: u24(&hdr[9..12]) + 1,
                duration_ms: u24(&hdr[12..15]),
                // bit1: 0 => alpha 混合，1 => 直接覆盖
                blend: if flags & 0b0000_0010 == 0 {
                    Blend::Over
                } else {
                    Blend::Source
                },
                // bit0: 1 => 绘制后清成背景
                dispose: if flags & 0b0000_0001 != 0 {
                    Dispose::Background
                } else {
                    Dispose::None
                },
            });
        }
        pos += 8 + padded;
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_little_endian_24bit() {
        assert_eq!(u24(&[0x01, 0x02, 0x03]), 0x030201);
        assert_eq!(u24(&[0xff, 0x00, 0x00]), 255);
    }

    #[test]
    fn anmf_flag_bits() {
        // flags=0 -> 混合 + 保留
        let (blend, dispose) = decode_flags(0);
        assert_eq!(blend, Blend::Over);
        assert_eq!(dispose, Dispose::None);
        // flags=3 -> 覆盖 + 清背景
        let (blend, dispose) = decode_flags(3);
        assert_eq!(blend, Blend::Source);
        assert_eq!(dispose, Dispose::Background);
    }

    fn decode_flags(flags: u8) -> (Blend, Dispose) {
        (
            if flags & 0b0000_0010 == 0 {
                Blend::Over
            } else {
                Blend::Source
            },
            if flags & 0b0000_0001 != 0 {
                Dispose::Background
            } else {
                Dispose::None
            },
        )
    }
}
