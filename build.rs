// 编译 Windows 资源：应用图标 + v1.0 版本信息
fn main() {
    println!("cargo:rerun-if-changed=resources/app.ico");

    #[cfg(target_os = "windows")]
    {
        let mut res = winres::WindowsResource::new();
        res.set_icon("resources/app.ico");
        res.set_version_info(winres::VersionInfo::FILEVERSION, 0x0001_0000);
        res.set_version_info(winres::VersionInfo::PRODUCTVERSION, 0x0001_0000);
        res.set_version_info(winres::VersionInfo::FILEOS, 0x0004_0004); // VOS_NT_WINDOWS32
        res.set_version_info(winres::VersionInfo::FILETYPE, 0x0001_0000); // VFT_APP
        res.set_version_info(winres::VersionInfo::FILESUBTYPE, 0x0000_0000); // VFT2_UNKNOWN
        res.set("LegalCopyright", "© 2026");
        res.set("CompanyName", "wapng-split");
        res.set("FileDescription", "WebP / APNG 动画帧分解工具");
        res.set("ProductName", "WebP / APNG 动画帧分解工具");
        res.set("InternalName", "wapng-gui");
        res.set("OriginalFilename", "wapng-gui.exe");
        res.set("ProductVersion", "v1.0");
        res.set("FileVersion", "v1.0");
        if let Err(e) = res.compile() {
            eprintln!("warning: 无法编译 Windows 资源: {e}");
        }
    }
}
