//! 唯一入口：一个 exe 同时提供图形界面与命令行两种用法。
//!
//! 判定规则：
//! - 不带任何参数            → 启动图形界面（双击即用的场景）
//! - 第一个参数以 `-` / `--` 开头 → 命令行模式（`--help` / `--version` / `--cli`）
//! - 其它情况               → 命令行模式，把第一个参数当作输入文件
//!
//! 这样既保留「双击打开图形界面」的体验，又不需要额外再发一个 CLI exe。

// 图形界面子系统：双击运行时不弹黑色控制台窗口。
// 该属性只能放在**二进制 crate 根**上（放库模块里无效），
// 所以图形界面代码放在 src/gui.rs，而属性留在本文件。
// 命令行输出通过 AttachConsole 重新挂到调用方的控制台。
#![windows_subsystem = "windows"]

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // 明确要求命令行模式
    if args.first().map(|s| s.as_str()) == Some("--cli") {
        let rest: Vec<String> = args[1..].to_vec();
        wapng_split::cli::attach_parent_console();
        return ExitCode::from(wapng_split::cli::run(&rest).exit_code() as u8);
    }

    if let Some(first) = args.first() {
        match first.as_str() {
            "--help" | "-h" => {
                wapng_split::cli::attach_parent_console();
                print_help();
                return ExitCode::SUCCESS;
            }
            "--version" | "-V" => {
                wapng_split::cli::attach_parent_console();
                println!("wapng-split {}", wapng_split::DISPLAY_VERSION);
                return ExitCode::SUCCESS;
            }
            _ => {}
        }
    }

    // 参数指向一个**已存在的文件** → 图形界面并直接打开它。
    // 这样「把文件拖到 exe 图标上」与「双击后带参数启动」都保持图形界面体验，
    // 与 v1.1 的行为一致。
    let looks_like_file = args
        .first()
        .map(|s| std::path::Path::new(s).is_file())
        .unwrap_or(false);

    if args.is_empty() || looks_like_file {
        #[cfg(windows)]
        {
            let files: Vec<std::path::PathBuf> =
                args.iter().map(std::path::PathBuf::from).collect();
            wapng_split::gui::run_with_files(files);
            return ExitCode::SUCCESS;
        }
        #[cfg(not(windows))]
        {
            print_help();
            return ExitCode::from(2);
        }
    }

    // 其余情况 → 命令行模式；先把输出挂回调用方的控制台
    // （整个 exe 是 GUI 子系统，不挂的话终端里看不到输出）
    wapng_split::cli::attach_parent_console();
    ExitCode::from(wapng_split::cli::run(&args).exit_code() as u8)
}

fn print_help() {
    println!("wapng-split {} — WebP / APNG 动画帧分解工具", wapng_split::DISPLAY_VERSION);
    println!();
    println!("用法：");
    println!("  wapng-split                          启动图形界面");
    println!("  wapng-split <现有文件>               启动图形界面并直接打开该文件");
    println!("  wapng-split --cli <输入文件> [输出目录]  命令行分解");
    println!();
    println!("选项：");
    println!("  -h, --help      显示本帮助");
    println!("  -V, --version   显示版本号");
    println!("  --cli           强制命令行模式");
    println!();
    println!("提示：命令行模式需要显式加 --cli，以免与图形界面混淆。");
    println!("      也可把文件拖到本 exe 图标上，直接在图形界面里打开。");
}
