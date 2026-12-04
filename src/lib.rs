//! WebP / APNG 动画帧分解工具。
//!
//! 三层结构，互不依赖上层：
//! - `format`  格式识别（只读文件头）
//! - `decode`  解码合成（两条路径统一为 `decode::FrameSource`）
//! - `export`  导出（合成帧 → PNG）
//!
//! `run` 是三层之上的编排层，命令行与图形界面共用它。

/// 用户可见的发行版版本号。
///
/// Cargo 的 semver 必须是三段式（1.1.0），但发行版对外只叫 v1.1。
/// 所有界面文字、帮助输出与文档统一用这个常量，避免各写各的。
pub const DISPLAY_VERSION: &str = "v1.1";

pub mod cli;
#[cfg(windows)]
pub mod clipboard;
pub mod decode;
#[cfg(windows)]
pub mod diag;
#[cfg(windows)]
pub mod droptarget;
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

/// 进度事件。界面的「文件信息 / 帧总数 / 当前帧 / 进度」四个状态位直接消费它。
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
}

/// 端到端跑一遍：识别 → 逐帧解码合成 → 导出 PNG。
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

/// 把解码过程中可能发生的 **panic** 转成普通错误。
///
/// 第三方解码器（`image-webp` / `png`）内部有 `assert!`，
/// 遇到构造出来的畸形文件会 panic —— panic 会直接终止进程，
/// 表现为「双击就闪退」且没有任何提示。
///
/// 这里统一兜住：解码失败变成一条可读的错误信息，
/// 进程继续活着，用户能看到「哪个文件、什么原因」。
pub fn catch_panic<T>(what: &str, f: impl FnOnce() -> T) -> Result<T, String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(v) => Ok(v),
        Err(payload) => {
            let detail = panic_message(&payload);
            Err(format!("{what}时解码器内部出错：{detail}"))
        }
    }
}

/// 从 panic payload 里取出可读信息。
pub fn panic_message(payload: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "未知错误（该文件可能已损坏或格式被刻意篡改）".to_string()
    }
}
