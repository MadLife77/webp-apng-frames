//! 回归测试：批量导入、多帧导出、重复运行、GDI 资源释放、注入诊断。
//!
//! 这些用例覆盖 v1.0 事故的两个根因：
//!   1. 解码/导出在 UI 线程上跑导致窗口「未响应」—— 这里验证解码/缩略图
//!      生成可以在**后台线程**独立完成，且结果与前台一致；
//!   2. GDI 对象选入/还原顺序错误、以及反复重绘/加载导致句柄泄漏 —— 这里
//!      用 `GetGuiResources` 断言 GDI 对象数不随重复运行增长。

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use wapng_split::decode;
use wapng_split::format;
use wapng_split::render::{self, ExportFormat};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("wapng_reg_{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 造一个 N 帧 APNG（每帧纯色 + 递增偏移）。
fn make_apng(path: &Path, frames: usize) {
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut enc = png::Encoder::new(file, 8, 8);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_animated(frames as u32, 0).unwrap();
    enc.set_frame_delay(1, 10).unwrap();
    let mut w = enc.write_header().unwrap();
    for i in 0..frames {
        // 首帧是整幅 8x8；后续帧是 4x4 子帧，写入的字节数必须与子帧尺寸一致
        let pixels = if i > 0 {
            w.set_frame_dimension(4, 4).unwrap();
            w.set_frame_position(2, 2).unwrap();
            w.set_blend_op(png::BlendOp::Source).unwrap();
            w.set_dispose_op(png::DisposeOp::None).unwrap();
            w.set_frame_delay(1, 10).unwrap();
            4 * 4
        } else {
            8 * 8
        };
        let v = (i as u8).wrapping_mul(37).wrapping_add(11);
        w.write_image_data(&[v, 255 - v, v, 255].repeat(pixels)).unwrap();
    }
    w.finish().unwrap();
}

/// 解码一个文件并返回全部合成帧（模拟 GUI 后台线程里做的事）。
fn decode_all(path: &Path) -> (u32, u32, Vec<Vec<u8>>) {
    let fmt = format::sniff(path).unwrap();
    let mut src = decode::open(path, fmt).unwrap();
    let info = src.info().clone();
    let mut canvas = Vec::new();
    let mut frames = Vec::new();
    while let Some(meta) = src.next_frame(&mut canvas).unwrap() {
        assert_eq!(meta.index, frames.len() as u32);
        frames.push(canvas.clone());
    }
    (info.width, info.height, frames)
}

/// 批量导入：多个文件解码后帧数应当正确累加，且互不串帧。
#[test]
fn batch_import_accumulates_frames_correctly() {
    let dir = tmp("batch");
    let mut paths = Vec::new();
    for i in 0..5 {
        let p = dir.join(format!("a{i}.png"));
        make_apng(&p, 3 + i);
        paths.push(p);
    }

    let mut total_frames = 0u32;
    for p in &paths {
        let (_, _, frames) = decode_all(p);
        total_frames += frames.len() as u32;
    }
    // 3+4+5+6+7
    assert_eq!(total_frames, 25);

    // 逐个复核每个文件的帧数，确认没有跨文件污染
    for (i, p) in paths.iter().enumerate() {
        let (_, _, frames) = decode_all(p);
        assert_eq!(frames.len(), 3 + i, "文件 {i} 帧数不符");
    }
}

/// 后台线程解码结果必须与前台一致（GUI 依赖这一点回贴界面）。
#[test]
fn background_decode_matches_foreground() {
    let dir = tmp("bg");
    let p = dir.join("anim.png");
    make_apng(&p, 6);

    let (w, h, fg_frames) = decode_all(&p);

    let (tx, rx) = mpsc::channel();
    let p2 = p.clone();
    std::thread::spawn(move || {
        let (w, h, frames) = decode_all(&p2);
        let _ = tx.send((w, h, frames));
    });
    let (bw, bh, bg_frames) = rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap();

    assert_eq!((bw, bh), (w, h));
    assert_eq!(bg_frames.len(), fg_frames.len());
    for (a, b) in bg_frames.iter().zip(fg_frames.iter()) {
        assert_eq!(a, b, "后台与前台解码像素不一致");
    }
}

/// 多帧导出：每种格式都要产出正确数量、正确命名的文件，且内容非空。
#[test]
fn multi_frame_export_writes_all_frames() {
    let dir = tmp("export");
    let src = dir.join("anim.png");
    make_apng(&src, 8);
    let (_, _, frames) = decode_all(&src);

    for fmt in ExportFormat::ALL {
        let out = dir.join(fmt.ext());
        let mut names = Vec::new();
        for (i, rgba) in frames.iter().enumerate() {
            let name = render::frame_name(i as u32, fmt.ext());
            let data = fmt.encode(rgba, 8, 8).unwrap();
            render::write_file(&out, &name, &data).unwrap();
            names.push(name);
        }
        assert_eq!(names.len(), 8);
        assert_eq!(names[0], format!("frame_0001.{}", fmt.ext()));
        assert_eq!(names[7], format!("frame_0008.{}", fmt.ext()));
        for n in &names {
            let f = out.join(n);
            assert!(f.exists(), "{n} 未写出");
            assert!(std::fs::metadata(&f).unwrap().len() > 0, "{n} 是空文件");
        }
        let count = std::fs::read_dir(&out).unwrap().count();
        assert_eq!(count, 8, "{} 目录里帧数不对", fmt.ext());
    }
}

/// PNG 导出内容可回读且尺寸正确（确认不是「空壳」文件）。
#[test]
fn exported_png_is_readable_with_correct_size() {
    let dir = tmp("readback");
    let src = dir.join("anim.png");
    make_apng(&src, 4);
    let (_, _, frames) = decode_all(&src);
    let out = dir.join("frames");

    for (i, rgba) in frames.iter().enumerate() {
        let data = ExportFormat::Png.encode(rgba, 8, 8).unwrap();
        let path = out.join(render::frame_name(i as u32, "png"));
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(&path, &data).unwrap();

        let d = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
        let mut r = d.read_info().unwrap();
        let mut buf = vec![0u8; r.output_buffer_size().unwrap()];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (8, 8));
    }
}

/// ZIP 打包：条目数与帧数一致，且是合法 zip。
#[test]
fn zip_export_contains_all_frames() {
    let dir = tmp("zip");
    let src = dir.join("anim.png");
    make_apng(&src, 5);
    let (_, _, frames) = decode_all(&src);

    let mut entries = Vec::new();
    for (i, rgba) in frames.iter().enumerate() {
        let data = ExportFormat::Png.encode(rgba, 8, 8).unwrap();
        entries.push((render::frame_name(i as u32, "png"), data));
    }
    let zip = render::make_zip(&entries);
    assert_eq!(&zip[0..4], &0x0403_4b50u32.to_le_bytes());
    assert_eq!(&zip[zip.len() - 22..zip.len() - 18], &0x0605_4b50u32.to_le_bytes());

    let zip_path = dir.join("out.zip");
    std::fs::write(&zip_path, &zip).unwrap();

    // 解析 ZIP 中央目录，断言条目数正确
    let eocd = zip
        .windows(22)
        .rposition(|w| &w[0..4] == [0x50, 0x4b, 0x05, 0x06])
        .expect("找不到 ZIP 结束记录");
    let cd_count = u16::from_le_bytes([zip[eocd + 10], zip[eocd + 11]]) as usize;
    assert_eq!(cd_count, 5, "ZIP 中央目录条目数不符");

    // 用系统解压再数一遍，确认文件真的能解开（而不是只校验了字节头）
    let extract = dir.join("unzipped");
    std::fs::create_dir_all(&extract).unwrap();
    let script = format!(
        "Add-Type -AssemblyName System.IO.Compression.FileSystem; \
         [System.IO.Compression.ZipFile]::ExtractToDirectory('{zip}','{out}')",
        zip = zip_path.to_str().unwrap(),
        out = extract.to_str().unwrap()
    );
    let ok = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    assert!(ok, "系统解压 ZIP 失败");
    let count = std::fs::read_dir(&extract).unwrap().count();
    assert_eq!(count, 5, "ZIP 内条目数与帧数不符");
    assert!(extract.join("frame_0001.png").exists());
    assert!(extract.join("frame_0005.png").exists());
}

/// 重复运行：同一输入反复解码，帧数与像素必须稳定（无状态污染）。
#[test]
fn repeated_runs_are_deterministic() {
    let dir = tmp("repeat");
    let p = dir.join("anim.png");
    make_apng(&p, 5);

    let (_, _, first) = decode_all(&p);
    for round in 0..10 {
        let (_, _, again) = decode_all(&p);
        assert_eq!(again.len(), first.len(), "第 {round} 轮帧数变了");
        for (i, (a, b)) in again.iter().zip(first.iter()).enumerate() {
            assert_eq!(a, b, "第 {round} 轮第 {i} 帧像素变了");
        }
    }
}

/// 重复解码 + 绘制不应让 GDI/USER 句柄数持续增长。
///
/// GUI 每帧重绘都会新建/删除大量 GDI 对象。这里用同样的方式
/// （反复建内存 DC + 位图 + 画刷 + 画笔）验证 RAII 守卫没有泄漏。
#[cfg(windows)]
#[test]
fn repeated_gdi_allocations_do_not_leak() {
    use wapng_split::gdi;
    use windows_sys::Win32::Graphics::Gdi::{
        DeleteDC, GetDC, Rectangle, ReleaseDC,
    };

    // 预热：首次调用可能触发一次性初始化
    let _ = gdi::gui_resource_counts();
    let before = gdi::gui_resource_counts();

    for _ in 0..200 {
        unsafe {
            let hdc = GetDC(std::ptr::null_mut());
            assert!(!hdc.is_null());
            {
                let (mdc, _bmp) = gdi::SelectedBitmap::new(hdc, 64, 64).unwrap();
                let brush = gdi::SolidBrush::new(0x00FF_0000).unwrap();
                let _brush = brush.select(mdc).unwrap();
                let pen = gdi::GdiPen::new(0, 1, 0x0000_00FF).unwrap();
                let _pen = pen.select(mdc).unwrap();
                Rectangle(mdc, 0, 0, 32, 32);
                DeleteDC(mdc);
            }
            ReleaseDC(std::ptr::null_mut(), hdc);
        }
    }

    let after = gdi::gui_resource_counts();
    let gdi_growth = after.0 as i64 - before.0 as i64;
    let user_growth = after.1 as i64 - before.1 as i64;
    assert!(
        gdi_growth <= 4,
        "GDI 对象数持续增长（+{gdi_growth}）：{before:?} -> {after:?}"
    );
    assert!(
        user_growth <= 4,
        "USER 对象数持续增长（+{user_growth}）：{before:?} -> {after:?}"
    );
}

/// 注入诊断：只读枚举本进程模块，不应崩溃；结果结构可用。
#[cfg(windows)]
#[test]
fn injection_scan_is_safe_and_reports_ok() {
    let scan = wapng_split::diag::scan_injected_modules();
    assert!(scan.ok, "模块枚举失败");
    if scan.has_suspect() {
        let notice = scan.notice().expect("有可疑模块时必须给出提示");
        assert!(notice.contains("覆盖层"));
        assert!(notice.contains("闪退"));
    } else {
        assert!(scan.notice().is_none());
    }
}

/// 崩溃报告写入位置必须在 exe 同目录下的 crash-logs，不触碰系统目录。
#[cfg(windows)]
#[test]
fn crash_log_dir_is_relative_to_exe() {
    let dir = wapng_split::diag::crash_log_dir();
    assert!(dir.ends_with("crash-logs"));
    let exe = std::env::current_exe().unwrap();
    let parent = exe.parent().unwrap();
    assert_eq!(dir.parent().unwrap(), parent, "崩溃日志目录必须在 exe 同级");
}
