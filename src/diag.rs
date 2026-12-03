//! 运行环境诊断：检测注入到本进程的第三方覆盖层 DLL。
//!
//! 背景：本项目在部分机器上双击后「立即闪退」。取证结论是崩溃发生在**被外部注入**的
//! `GPP64.dll`（游戏加加 GamePP 的进程内覆盖层 hook）内部，而非本程序代码：
//!   - 故障模块路径位于 `%LOCALAPPDATA%\GamePPSdk\*\GPP64.dll`，不在项目目录内；
//!   - 本程序的导入表里没有它（且全部是 DELAY-LOAD）；
//!   - 同一台机器上与本项目无关的其它 GUI 程序也在同一 DLL 同一偏移崩溃。
//!
//! 这里**只做只读观测**：枚举本进程已加载的模块名，匹配已知的覆盖层特征。
//! 不卸载、不修改、不屏蔽任何工作区外的系统文件；仅在界面上给出可读提示，
//! 让「神秘闪退」变成用户可理解、可自行处置的问题。
//!
//! # 为什么不加「主动拦截注入」的代码？
//!
//! 这个方案**实测过**，走不通，故未实现。完整记录见 `RELEASE_NOTES.md`：
//!
//! - Windows 官方的镜像加载白名单（`SetProcessMitigationPolicy` 的
//!   `ProcessImageLoadPolicy`）在本机**带真实白名单时返回
//!   `ERROR_INVALID_PARAMETER`**，而能被接受的 4 字节空策略**不拦截任何东西**；
//!   同一 API 下的 `DynamicCode` / `Signature` 等策略却能设上，说明接口与链接
//!   正常，是这一形态被系统拒绝（`DEP` 更是全长度返回
//!   `ERROR_NOT_SUPPORTED`，已被系统/安全软件锁定）；
//! - **注入发生在 `main()` 之后**：时机探针在 `main()` 入口只看到 7 个系统模块、
//!   没有任何 `GPP*`，所以「在 `main()` 里预先设防」在时间上来不及；
//! - 对已注入的 DLL 调 `FreeLibrary` **更危险**：GPP64 用 `SetWindowsHookEx`
//!   挂了全局钩子，卸载会让钩子指向已释放的代码；
//! - 「检测到就退出」只能自保，代价是程序在用户机器上一开就退。
//!
//! 结论：拦截注入的处置权在**注入方与用户**手里，不在应用手里。

use std::path::PathBuf;

/// 已知会向第三方进程注入覆盖层、并可能与之冲突的 DLL 特征。
///
/// 匹配的是**文件名**（不含路径），大小写不敏感。
const INJECTOR_SIGNATURES: &[&str] = &["gpp64.dll", "gpp32.dll", "gppoverlay"];

/// 一次诊断扫描的结果。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InjectionScan {
    /// 命中的注入模块文件名（原始大小写）。
    pub suspects: Vec<String>,
    /// 扫描是否成功（枚举模块本身失败时为 false）。
    pub ok: bool,
}

impl InjectionScan {
    /// 是否发现可疑的注入模块。
    pub fn has_suspect(&self) -> bool {
        !self.suspects.is_empty()
    }

    /// 生成给用户看的提示文案。
    pub fn notice(&self) -> Option<String> {
        if !self.has_suspect() {
            return None;
        }
        let names = self.suspects.join("、");
        Some(format!(
            "检测到已注入本进程的覆盖层模块（{}）。这类加速器/录屏工具会在进程内挂钩 Win32 调用，可能导致本程序在启动或退出时闪退。如遇闪退请完全退出该工具后重试。",
            names
        ))
    }
}

/// 枚举本进程已加载的模块文件名。
///
/// 只读，不修改进程状态。失败时返回空列表。
fn loaded_module_names() -> Vec<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W,
        TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32,
    };

    unsafe {
        // 64 位进程要用 TH32CS_SNAPMODULE32 才能拿到正确的基础地址。
        let flags = TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32;
        let snapshot = CreateToolhelp32Snapshot(flags, 0);
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return Vec::new();
        }
        let mut names = Vec::new();
        let mut entry: MODULEENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<MODULEENTRY32W>() as u32;
        if Module32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let end = entry.szModule.iter().position(|&c| c == 0).unwrap_or(0);
                if end > 0 {
                    names.push(String::from_utf16_lossy(&entry.szModule[..end]));
                }
                if Module32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
        names
    }
}

/// 扫描当前进程，查找已知的覆盖层注入模块。
pub fn scan_injected_modules() -> InjectionScan {
    let names = loaded_module_names();
    if names.is_empty() {
        return InjectionScan {
            suspects: Vec::new(),
            ok: false,
        };
    }
    let mut suspects = Vec::new();
    for name in &names {
        let lower = name.to_ascii_lowercase();
        if INJECTOR_SIGNATURES.iter().any(|sig| lower.contains(sig)) {
            suspects.push(name.clone());
        }
    }
    InjectionScan { suspects, ok: true }
}

/// 崩溃日志的落盘目录：`<exe 同目录>/crash-logs`。
///
/// 只在项目产物所在目录内写文件，不触碰工作区外的系统路径。
pub fn crash_log_dir() -> PathBuf {
    let exe = std::env::current_exe().ok();
    let base = exe
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("crash-logs")
}

/// 在崩溃日志目录写入一份诊断文件，返回写入路径。
pub fn write_crash_report(name: &str, body: &str) -> Option<PathBuf> {
    let dir = crash_log_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    let path = dir.join(name);
    std::fs::write(&path, body).ok()?;
    Some(path)
}
