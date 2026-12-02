//! 第二层：解码合成。
//!
//! 对外只暴露一个 [`FrameSource`]：两条格式路径各自实现它，上层用同一个循环
//! 消费帧。帧一律以「合成后的完整画布 RGBA8」交付，同时携带该帧的时长、
//! 偏移与混合/处置参数 —— 后者本轮不参与绘制（解码器已合成），
//! 是给后续「原始子帧模式」留的接口。

pub mod apng;
pub mod webp;

use std::error::Error;

use crate::format::Format;

pub const BPP: usize = 4; // 画布统一 RGBA8

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blend {
    /// 直接覆盖（含 alpha）
    Source,
    /// alpha 混合
    Over,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispose {
    /// 保留
    None,
    /// 清成透明
    Background,
    /// 还原到上一帧绘制前
    Previous,
}

/// 单帧元数据。`x/y/width/height` 是该帧在画布上的矩形（子帧模式的输入）。
#[derive(Debug, Clone, Copy)]
pub struct FrameMeta {
    pub index: u32,
    pub delay_ms: u32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub blend: Blend,
    pub dispose: Dispose,
}

impl FrameMeta {
    pub fn blend_label(&self) -> &'static str {
        match self.blend {
            Blend::Source => "覆盖",
            Blend::Over => "混合",
        }
    }

    pub fn dispose_label(&self) -> &'static str {
        match self.dispose {
            Dispose::None => "保留",
            Dispose::Background => "清背景",
            Dispose::Previous => "还原",
        }
    }
}

/// 文件级信息，对应界面「文件信息」与「帧总数」两个分区。
#[derive(Debug, Clone)]
pub struct AnimInfo {
    pub format: Format,
    pub width: u32,
    pub height: u32,
    pub frame_count: u32,
    /// 0 表示无限循环
    pub loop_count: u32,
    pub has_alpha: bool,
    pub file_size: u64,
}

pub type DecodeResult<T> = Result<T, Box<dyn Error>>;

/// 统一的帧迭代接口。
///
/// 实现方负责：分配/复用 `canvas`（`width*height*4` 字节 RGBA8），
/// 把下一帧合成进去，返回该帧元数据；没有更多帧时返回 `Ok(None)`。
pub trait FrameSource {
    fn info(&self) -> &AnimInfo;
    fn next_frame(&mut self, canvas: &mut Vec<u8>) -> DecodeResult<Option<FrameMeta>>;
}

/// 按格式打开对应解码器。这是两条路径唯一的汇合点。
pub fn open(path: &std::path::Path, format: Format) -> DecodeResult<Box<dyn FrameSource>> {
    Ok(match format {
        Format::WebP => Box::new(webp::WebPSource::open(path)?),
        Format::Apng => Box::new(apng::ApngSource::open(path)?),
    })
}

// ---- 合成原语：APNG 路径需要自己贴图，WebP 路径由 image-webp 内部完成 ----

pub(crate) fn canvas_len(w: u32, h: u32) -> usize {
    w as usize * h as usize * BPP
}

/// 把 packed RGBA 的 `src` 按 `blend` 贴到画布 `rect` 处。
pub(crate) fn blit(
    canvas: &mut [u8],
    canvas_w: u32,
    rect: (u32, u32, u32, u32),
    src: &[u8],
    blend: Blend,
) {
    let (rx, ry, rw, rh) = rect;
    let stride = canvas_w as usize * BPP;
    for row in 0..rh as usize {
        let dst_off = (ry as usize + row) * stride + rx as usize * BPP;
        let src_off = row * rw as usize * BPP;
        let dst_row = &mut canvas[dst_off..dst_off + rw as usize * BPP];
        let src_row = &src[src_off..src_off + rw as usize * BPP];
        match blend {
            Blend::Source => dst_row.copy_from_slice(src_row),
            Blend::Over => {
                for (d, s) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                    over(d, s);
                }
            }
        }
    }
}

/// src-over，非预乘。
fn over(dst: &mut [u8], src: &[u8]) {
    let sa = src[3] as u32;
    if sa == 255 {
        dst.copy_from_slice(src);
        return;
    }
    if sa == 0 {
        return;
    }
    let da = dst[3] as u32;
    let a = sa + da * (255 - sa) / 255;
    if a == 0 {
        dst.copy_from_slice(&[0, 0, 0, 0]);
        return;
    }
    for c in 0..3 {
        let v = (src[c] as u32 * sa * 255 + dst[c] as u32 * da * (255 - sa)) / (a * 255);
        dst[c] = v.min(255) as u8;
    }
    dst[3] = a as u8;
}

/// 把矩形区域清成透明。
pub(crate) fn clear_rect(canvas: &mut [u8], canvas_w: u32, rect: (u32, u32, u32, u32)) {
    let (rx, ry, rw, rh) = rect;
    let stride = canvas_w as usize * BPP;
    let start = ry as usize * stride + rx as usize * BPP;
    // 逐行清零，避免把行尾的相邻区域也抹掉
    for row in 0..rh as usize {
        let off = start + row * stride;
        canvas[off..off + rw as usize * BPP].fill(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn over_opaque_replaces() {
        let mut dst = [10u8, 20, 30, 255];
        over(&mut dst, &[1, 2, 3, 255]);
        assert_eq!(dst, [1, 2, 3, 255]);
    }

    #[test]
    fn over_transparent_is_noop() {
        let mut dst = [10u8, 20, 30, 128];
        over(&mut dst, &[1, 2, 3, 0]);
        assert_eq!(dst, [10, 20, 30, 128]);
    }

    #[test]
    fn over_half_on_transparent() {
        let mut dst = [0u8, 0, 0, 0];
        over(&mut dst, &[255, 0, 0, 128]);
        assert_eq!(dst[3], 128);
        assert!(dst[0] > 200, "红色应基本保留, got {}", dst[0]);
    }

    #[test]
    fn blit_source_writes_rect_only() {
        let mut canvas = vec![0u8; 4 * 4 * BPP];
        // 2x2 白块贴到 (1,1)
        let src = vec![255u8; 2 * 2 * BPP];
        blit(&mut canvas, 4, (1, 1, 2, 2), &src, Blend::Source);
        assert_eq!(canvas[(1 * 4 + 1) * BPP], 255);
        assert_eq!(canvas[(2 * 4 + 2) * BPP], 255);
        assert_eq!(canvas[(0 * 4 + 0) * BPP], 0);
        assert_eq!(canvas[(1 * 4 + 0) * BPP], 0);
        assert_eq!(canvas[(1 * 4 + 3) * BPP], 0);
    }

    #[test]
    fn clear_rect_only_clears_rect() {
        let mut canvas = vec![255u8; 4 * 4 * BPP];
        clear_rect(&mut canvas, 4, (1, 1, 2, 2));
        assert_eq!(canvas[(1 * 4 + 1) * BPP], 0);
        assert_eq!(canvas[(2 * 4 + 2) * BPP], 0);
        assert_eq!(canvas[(1 * 4 + 0) * BPP], 255);
        assert_eq!(canvas[(0 * 4 + 1) * BPP], 255);
    }
}
