//! 命令行模式：验证「识别 → 解码合成 → 导出」整条链路。
//!
//! 用法：
//!   wapng-split --cli <输入文件> [输出目录]
//!
//! 输出目录缺省为 `<输入文件名>_frames`。

use std::path::{Path, PathBuf};

use crate::{run as run_job, Job, Progress};

/// 把当前进程的 stdout/stderr 重新挂到调用方的控制台。
///
/// 整个 exe 是 GUI 子系统（双击时不弹黑框），因此在命令行下运行时
/// 需要主动 `AttachConsole` 才能把输出送到用户的终端。
///
/// 挂不上也不影响功能，只是输出无处可去 —— 此时静默忽略。
#[cfg(windows)]
pub fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{
        AllocConsole, AttachConsole, ATTACH_PARENT_PROCESS,
    };
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            // 没有父控制台（例如从资源管理器直接双击）时自己开一个，
            // 这样命令行模式下的错误信息也至少不会「凭空消失」。
            AllocConsole();
        }
    }
}

#[cfg(not(windows))]
pub fn attach_parent_console() {}

/// 命令行模式的返回码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliOutcome {
    /// 成功
    Ok,
    /// 用法错误（缺少参数等）
    Usage,
    /// 处理失败
    Failed,
}

impl CliOutcome {
    /// 转成进程退出码。
    pub fn exit_code(self) -> i32 {
        match self {
            CliOutcome::Ok => 0,
            CliOutcome::Usage => 2,
            CliOutcome::Failed => 1,
        }
    }
}

/// 执行命令行模式。`args` 不含程序名。
pub fn run(args: &[String]) -> CliOutcome {
    let mut it = args.iter();
    let Some(input) = it.next() else {
        eprintln!("用法: wapng-split --cli <输入.webp|输入.png> [输出目录]");
        return CliOutcome::Usage;
    };

    let input = PathBuf::from(input);
    let out_dir = it
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| default_out_dir(&input));

    let job = Job {
        input: input.clone(),
        out_dir,
    };

    // 解码器内部 panic（畸形文件触发第三方库的 assert）必须变成
    // 一条可读的错误，而不是让进程带 101 退出码静默消失。
    let outcome = crate::catch_panic("处理文件", || run_job(&job, print_progress));
    match outcome {
        Ok(Ok(s)) => {
            println!(
                "\n完成：{} · {}x{} · {} 帧 · 循环 {} · {:.1} KB",
                s.info.format.label(),
                s.info.width,
                s.info.height,
                s.info.frame_count,
                loop_text(s.info.loop_count),
                s.info.file_size as f64 / 1024.0
            );
            println!("已写出 {} 个 PNG → {}", s.written, s.out_dir.display());
            CliOutcome::Ok
        }
        Ok(Err(e)) => {
            eprintln!("失败: {e}");
            CliOutcome::Failed
        }
        Err(e) => {
            eprintln!("失败: {e}");
            CliOutcome::Failed
        }
    }
}

fn default_out_dir(input: &Path) -> PathBuf {
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "frames".into());
    input.with_file_name(format!("{stem}_frames"))
}

fn loop_text(n: u32) -> String {
    if n == 0 {
        "无限".into()
    } else {
        n.to_string()
    }
}

fn print_progress(p: Progress<'_>) {
    match p {
        Progress::Opened(info) => {
            println!(
                "格式: {}  {}x{}  帧数: {}  循环: {}  文件: {:.1} KB",
                info.format.label(),
                info.width,
                info.height,
                info.frame_count,
                loop_text(info.loop_count),
                info.file_size as f64 / 1024.0
            );
        }
        Progress::Frame { meta, total, path } => {
            let done = meta.index + 1;
            println!(
                "[{:>4}/{}] {}  {}ms  @{},{},{}x{}  {}  {}%",
                done,
                total,
                path.file_name().unwrap_or_default().to_string_lossy(),
                meta.delay_ms,
                meta.x,
                meta.y,
                meta.width,
                meta.height,
                meta.blend_label(),
                done * 100 / total.max(1)
            );
        }
        Progress::Finished { written } => {
            println!("共写出 {written} 帧");
        }
    }
}
