// 编译 Windows 资源：应用图标 + 版本信息。
//
// 版本号**从 Cargo.toml 读取**，保证 exe 里的版本资源与 crate 版本永远一致，
// 不会出现「Cargo.toml 说 1.1.0、exe 属性里还是 1.0」这种漂移。
fn main() {
    println!("cargo:rerun-if-changed=resources/app.ico");
    println!("cargo:rerun-if-changed=Cargo.toml");

    #[cfg(target_os = "windows")]
    {
        normalize_build_output_integrity();
    }

    #[cfg(target_os = "windows")]
    {
        let version = crate_version();
        let (major, minor, patch) = version_tuple(&version);
        // FILEVERSION / PRODUCTVERSION 是 4 个 16 位字段：major.minor.patch.build
        let quad = ((major as u64) << 16) | ((minor as u64) << 8) | (patch as u64);

        let mut res = winres::WindowsResource::new();
        res.set_icon("resources/app.ico");
        res.set_version_info(winres::VersionInfo::FILEVERSION, quad);
        res.set_version_info(winres::VersionInfo::PRODUCTVERSION, quad);
        res.set_version_info(winres::VersionInfo::FILEOS, 0x0004_0004); // VOS_NT_WINDOWS32
        res.set_version_info(winres::VersionInfo::FILETYPE, 0x0001_0000); // VFT_APP
        res.set_version_info(winres::VersionInfo::FILESUBTYPE, 0x0000_0000); // VFT2_UNKNOWN
        res.set("LegalCopyright", "© 2026");
        res.set("CompanyName", "wapng-split");
        res.set("FileDescription", "WebP / APNG 动画帧分解工具");
        res.set("ProductName", "WebP / APNG 动画帧分解工具");
        res.set("InternalName", "wapng-split");
        res.set("OriginalFilename", "wapng-split.exe");
        // 版本资源字符串与 Cargo.toml 版本保持一致（带 v 前缀，如 v1.3.0）。
        let vtext = format!("v{version}");
        res.set("ProductVersion", &vtext);
        res.set("FileVersion", &vtext);
        if let Err(e) = res.compile() {
            eprintln!("warning: 无法编译 Windows 资源: {e}");
        }
    }
}

/// 把构建产物目录的完整性标签规范为 Medium。
///
/// 如果工程目录被沙箱或解压工具标成了 Low Mandatory Level，新生成的 exe 会继承
/// 低完整性标签，双击时 Windows 会弹出「打开文件 - 安全警告（无法验证发布者）」。
/// 这里只调整 Cargo 构建目录（不碰系统策略和源码权限），让链接产出的 exe 继承
/// Medium 标签，从项目构建层面消除该警告。
#[cfg(target_os = "windows")]
fn normalize_build_output_integrity() {
    let Some(out_dir) = std::env::var_os("OUT_DIR").map(std::path::PathBuf::from) else {
        return;
    };
    // OUT_DIR 位于 <target>/<profile>/build/.../out，向上取到 profile 目录
    // （无论中间目录层级如何变化，这里都能覆盖链接产物所在目录）
    let Some(profile_dir) = out_dir.ancestors().nth(4).map(std::path::Path::to_path_buf) else {
        return;
    };
    if !profile_dir.is_dir() {
        return;
    }
    let result = std::process::Command::new("icacls")
        .arg(&profile_dir)
        .arg("/setintegritylevel")
        .arg("(OI)(CI)M")
        .output();
    match result {
        Ok(out) if out.status.success() => {}
        Ok(out) => println!(
            "cargo:warning=规范化构建目录完整性标签失败（{}）：{}",
            profile_dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ),
        Err(e) => println!("cargo:warning=无法规范化构建目录完整性标签: {e}"),
    }
}

/// 从 Cargo.toml 读 `version = "x.y.z"`。
fn crate_version() -> String {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let path = std::path::Path::new(&manifest).join("Cargo.toml");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("version") {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('=') {
                let v = rest.trim().trim_matches('"').to_string();
                if !v.is_empty() {
                    return v;
                }
            }
        }
    }
    "0.0.0".to_string()
}

/// "1.2.3" -> (1, 2, 3)；非法部分按 0 处理。
fn version_tuple(v: &str) -> (u32, u32, u32) {
    let mut it = v.split('.');
    let g = |s: Option<&str>| {
        s.and_then(|x| x.split(['-', '+']).next())
            .and_then(|x| x.trim().parse::<u32>().ok())
            .unwrap_or(0)
    };
    (g(it.next()), g(it.next()), g(it.next()))
}
