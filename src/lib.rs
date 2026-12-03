//! WebP / APNG 动画帧分解工具。
//!
//! 三层结构，互不依赖上层：
//! - [`format`]  格式识别（只读文件头）
//! - [`decode`]  解码合成（两条路径统一为 [`decode::FrameSource`]）
//! - [`export`]  导出（合成帧 → PNG）
//!
//! [`run`] 是三层之上的编排层，命令行与后续 GUI 共用它。

pub mod cli;
pub mod decode;
#[cfg(windows)]
pub mod diag;
pub mod export;
pub mod format;
#[cfg(windows)]
pub mod gdi;
#[cfg(windows)]
pub mod gui;
pub mod render;

use std::path::{Path, PathBuf};

use decode::{AnimInfo, FrameMeta};

/// 一次分解任务的配置。
pub struct Job {
    pub input: PathBuf,
    pub out_dir: PathBuf,
}

/// 进度事件。GUI 的「文件信息 / 帧总数 / 当前帧 / 进度」四个状态位直接消费它。
pub enum Progress<'a> {
    /// 已识别格式并打开文件，帧总数已确定
    Opened(&'a AnimInfo),
    /// 第 `meta.index` 帧（0 基）已导出到 `path`
    Frame {
        meta: &'a FrameMeta,
        total: u32,
        path: &'a Path,
    },
    /// 全部完成
    Finished { written: u32 },
}

#[derive(Debug)]
pub struct Summary {
    pub info: AnimInfo,
    pub written: u32,
    pub out_dir: PathBuf,
}/// 端到端跑一遍：识别 → 逐帧解码合成 → 导出 PNG。
pub fn run(
    job: &Job,
    mut on_progress: impl FnMut(Progress<'_>),
) -> Result<Summary, Box<dyn std::error::Error>> {
    let fmt = format::sniff(&job.input)?;
    let mut src = decode::open(&job.input, fmt)?;
    let info = src.info().clone();
    on_progress(Progress::Opened(&info));

    std::fs::create_dir_all(&job.out_dir)?;

    let mut canvas: Vec<u8> = Vec::new();
    let mut written = 0u32;

    while let Some(meta) = src.next_frame(&mut canvas)? {
        let path = export::write_png(
            &job.out_dir,
            meta.index,
            &canvas,
            info.width,
            info.height,
        )?;
        written += 1;
        on_progress(Progress::Frame {
            meta: &meta,
            total: info.frame_count,
            path: &path,
        });
    }

    on_progress(Progress::Finished { written });
    Ok(Summary {
        info,
        written,
        out_dir: job.out_dir.clone(),
    })
}
