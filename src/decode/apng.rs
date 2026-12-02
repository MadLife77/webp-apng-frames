//! APNG 路径。
//!
//! `png` crate 的 `next_frame` 只解出「原始子帧」，blend/dispose 由调用方负责，
//! 所以这里自己维护画布与处置状态。

use std::error::Error;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use png::{ColorType, Decoder, DisposeOp, Transformations};

use super::{
    blit, canvas_len, clear_rect, AnimInfo, Blend, DecodeResult, Dispose, FrameMeta, FrameSource,
    BPP,
};
use crate::format::Format;

pub struct ApngSource {
    reader: png::Reader<BufReader<File>>,
    info: AnimInfo,
    canvas: Vec<u8>,
    buf: Vec<u8>,
    /// 上一帧的处置信息，用于在画下一帧前清理画布
    prev: Option<PrevFrame>,
    index: u32,
    done: bool,
}

struct PrevFrame {
    rect: (u32, u32, u32, u32),
    dispose: Dispose,
    /// dispose == Previous 时保存的「绘制本帧之前」的画布
    saved: Option<Vec<u8>>,
}

impl ApngSource {
    pub fn open(path: &Path) -> DecodeResult<Self> {
        let file_size = std::fs::metadata(path)?.len();
        let mut decoder = Decoder::new(BufReader::new(File::open(path)?));
        // ALPHA 隐含 EXPAND：调色板/低位深/灰度统一展开到 8bit 带 alpha；
        // STRIP_16 把 16bit 降到 8bit。输出只可能是 Rgba 或 GrayscaleAlpha。
        decoder.set_transformations(Transformations::ALPHA | Transformations::STRIP_16);

        let reader = decoder.read_info()?;
        let raw = reader.info().clone();

        let frame_count = match raw.animation_control {
            None => 1,
            Some(ac) => {
                // fcTL 在 IDAT 之前 => IDAT 就是第 0 帧；否则 IDAT 是独立的默认图，额外一帧
                if raw.frame_control.is_some() {
                    ac.num_frames
                } else {
                    ac.num_frames + 1
                }
            }
        };
        let loop_count = raw
            .animation_control
            .as_ref()
            .map(|ac| ac.num_plays)
            .unwrap_or(1);

        let (w, h) = raw.size();
        let info = AnimInfo {
            format: Format::Apng,
            width: w,
            height: h,
            frame_count,
            loop_count,
            has_alpha: true, // 统一按 RGBA 输出
            file_size,
        };

        let buf_len = reader.output_buffer_size().ok_or("画布过大")?;

        Ok(Self {
            canvas: vec![0u8; canvas_len(w, h)],
            buf: vec![0u8; buf_len],
            reader,
            info,
            prev: None,
            index: 0,
            done: false,
        })
    }

    /// 把解出的子帧整理成 packed RGBA（宽高 = 子帧尺寸）。
    fn to_rgba(&self, out: &png::OutputInfo, interlaced: bool) -> Vec<u8> {
        let (sw, sh) = (out.width as usize, out.height as usize);
        let bpp = match out.color_type {
            ColorType::Rgba => 4,
            ColorType::GrayscaleAlpha => 2,
            _ => 4,
        };
        // 非交错：行按子帧宽度紧凑排列；交错：png crate 按整幅画布宽度展开
        let stride = if interlaced {
            self.info.width as usize * bpp
        } else {
            out.line_size
        };
        let bound = self.buf.len();
        let mut rgba = vec![0u8; sw * sh * BPP];
        for y in 0..sh {
            let src_off = y * stride;
            if src_off + sw * bpp > bound {
                break;
            }
            let row = &self.buf[src_off..src_off + sw * bpp];
            let dst = &mut rgba[y * sw * BPP..(y + 1) * sw * BPP];
            match bpp {
                4 => dst.copy_from_slice(row),
                _ => {
                    for (d, s) in dst.chunks_exact_mut(BPP).zip(row.chunks_exact(2)) {
                        d[0] = s[0];
                        d[1] = s[0];
                        d[2] = s[0];
                        d[3] = s[1];
                    }
                }
            }
        }
        rgba
    }
}

impl FrameSource for ApngSource {
    fn info(&self) -> &AnimInfo {
        &self.info
    }

    fn next_frame(&mut self, canvas: &mut Vec<u8>) -> DecodeResult<Option<FrameMeta>> {
        if self.done {
            return Ok(None);
        }
        let out = match self.reader.next_frame(&mut self.buf) {
            Ok(o) => o,
            Err(png::DecodingError::Parameter(_)) => {
                self.done = true;
                return Ok(None);
            }
            Err(e) => return Err(Box::new(e) as Box<dyn Error>),
        };

        let fc = self.reader.info().frame_control;
        let interlaced = self.reader.info().interlaced;

        // 独立的默认图（fcTL 在 IDAT 之后）没有帧控制块：整幅、直接覆盖、不处置
        let (rect, delay_ms, blend, dispose) = match fc {
            Some(fc) => (
                (fc.x_offset, fc.y_offset, fc.width, fc.height),
                delay_ms(fc.delay_num, fc.delay_den),
                match fc.blend_op {
                    png::BlendOp::Source => Blend::Source,
                    png::BlendOp::Over => Blend::Over,
                },
                match fc.dispose_op {
                    DisposeOp::None => Dispose::None,
                    DisposeOp::Background => Dispose::Background,
                    DisposeOp::Previous => Dispose::Previous,
                },
            ),
            None => (
                (0, 0, self.info.width, self.info.height),
                0,
                Blend::Source,
                Dispose::None,
            ),
        };

        // 1. 处理上一帧的 dispose
        if let Some(p) = &self.prev {
            match p.dispose {
                Dispose::Background => {
                    clear_rect(&mut self.canvas, self.info.width, p.rect);
                }
                Dispose::Previous => {
                    if let Some(saved) = &p.saved {
                        self.canvas.copy_from_slice(saved);
                    }
                }
                Dispose::None => {}
            }
        }

        // 2. 本帧若声明 Previous，先快照当前画布（首帧按规范视为 Background）
        let saved = if dispose == Dispose::Previous && self.index > 0 {
            Some(self.canvas.clone())
        } else {
            None
        };

        // 3. 合成
        let rgba = self.to_rgba(&out, interlaced);
        blit(&mut self.canvas, self.info.width, rect, &rgba, blend);

        self.prev = Some(PrevFrame {
            rect,
            dispose,
            saved,
        });

        canvas.clear();
        canvas.extend_from_slice(&self.canvas);

        let meta = FrameMeta {
            index: self.index,
            delay_ms,
            x: rect.0,
            y: rect.1,
            width: rect.2,
            height: rect.3,
            blend,
            dispose,
        };
        self.index += 1;
        if self.index >= self.info.frame_count {
            self.done = true;
        }
        Ok(Some(meta))
    }
}

/// 秒 = num/den，den 为 0 时按 100 处理。
fn delay_ms(num: u16, den: u16) -> u32 {
    let den = if den == 0 { 100 } else { den };
    (num as u64 * 1000 / den as u64) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_fraction() {
        assert_eq!(delay_ms(1, 10), 100);
        assert_eq!(delay_ms(1, 0), 10); // den=0 => 1/100 秒
        assert_eq!(delay_ms(0, 0), 0);
        assert_eq!(delay_ms(3, 100), 30);
    }
}
