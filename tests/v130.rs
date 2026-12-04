
// ============================================================================
// v1.3.0 回归：识别 / 解码 / 闪退根因
// ============================================================================

use std::path::PathBuf;

use wapng_split::{decode, format};

/// 静态 WebP（无 ANMF 帧）必须能解码为 1 帧，而不是报「不是动画」被拒。
///
/// 旧实现用 `num_frames()==0` 判定「不是动画」，而 image-webp 的
/// `num_frames` 只在遇到 ANMF 时才自增，于是所有静态 WebP 都被误判。
#[test]
fn static_webp_decodes_as_single_frame() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/static.webp");
    let fmt = format::sniff(&path).unwrap();
    assert_eq!(fmt, format::Format::WebP);
    let mut src = decode::open(&path, fmt).unwrap();
    assert_eq!(src.info().frame_count, 1);

    let mut canvas = Vec::new();
    let meta = src.next_frame(&mut canvas).unwrap().expect("应有 1 帧");
    assert_eq!(meta.index, 0);
    assert_eq!(canvas.len(), src.info().width as usize * src.info().height as usize * 4);
    assert!(src.next_frame(&mut canvas).unwrap().is_none(), "静态图只能有 1 帧");
}

/// 动态 WebP 必须解出全部帧（不能少帧）。
#[test]
fn animated_webp_decodes_all_frames() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/anim.webp");
    let fmt = format::sniff(&path).unwrap();
    let mut src = decode::open(&path, fmt).unwrap();
    let expected = src.info().frame_count;
    assert_eq!(expected, 6, "fixtures/anim.webp 应为 6 帧");

    let mut canvas = Vec::new();
    let mut n = 0;
    while let Some(meta) = src.next_frame(&mut canvas).unwrap() {
        assert_eq!(meta.index, n);
        assert_eq!(canvas.len(), src.info().width as usize * src.info().height as usize * 4);
        n += 1;
    }
    assert_eq!(n, expected, "解出的帧数必须与声明一致");
}

/// 格式识别只看内容，不看扩展名。
#[test]
fn format_detection_ignores_extension() {
    let d = tempfile_dir("spoof_ext");
    let webp = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/anim.webp"),
    ).unwrap();
    let png = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/anim.png"),
    ).unwrap();

    // WebP 内容伪装成 .png，PNG 内容伪装成 .webp
    let fake_png = d.join("actually_webp.png");
    let fake_webp = d.join("actually_png.webp");
    std::fs::write(&fake_png, &webp).unwrap();
    std::fs::write(&fake_webp, &png).unwrap();

    assert_eq!(format::sniff(&fake_png).unwrap(), format::Format::WebP);
    assert_eq!(format::sniff(&fake_webp).unwrap(), format::Format::Apng);
}

/// 空文件 / 损坏文件 / 其它格式 → 明确错误，不能笼统「无法识别」。
#[test]
fn detect_errors_are_specific() {
    let d = tempfile_dir("detect_errors");

    let empty = d.join("empty.webp");
    std::fs::write(&empty, b"").unwrap();
    let e = format::sniff(&empty).unwrap_err().to_string();
    assert!(e.contains("空"), "空文件应明确提示：{e}");

    let jpeg = d.join("photo.webp");
    std::fs::write(&jpeg, b"\xFF\xD8\xFF\xE0rest").unwrap();
    let e = format::sniff(&jpeg).unwrap_err().to_string();
    assert!(e.contains("JPEG"), "JPEG 应点名道姓：{e}");

    let gif = d.join("anim.gif.png");
    std::fs::write(&gif, b"GIF89a12345678").unwrap();
    let e = format::sniff(&gif).unwrap_err().to_string();
    assert!(e.contains("GIF"), "GIF 应点名道姓：{e}");
}

/// catch_panic 必须把解码器内部的 panic 变成可读错误，而不是让进程退出。
#[test]
fn decoder_panic_is_caught_as_error() {
    let err = wapng_split::catch_panic("解码帧", || {
        panic!("assertion failed: self.is_animated()")
    }).unwrap_err();
    assert!(err.contains("解码帧"), "错误里应含发生阶段：{err}");
    assert!(err.contains("is_animated"), "错误里应保留 panic 原文：{err}");

    // 正常闭包不应受影响
    assert_eq!(wapng_split::catch_panic("测试", || 42).unwrap(), 42);
}

/// 畸形 WebP（伪造 VP8X 动画标志缺失却有 ANMF 块）不得让进程 panic。
///
/// 这是真实触发过的闪退根因：image-webp 的 read_frame 里有
/// `assert!(self.is_animated())`，畸形文件会让断言失败 → exit 101。
#[test]
fn malformed_webp_never_panics() {
    let d = tempfile_dir("malformed");
    let path = d.join("fake.webp");
    // VP8X 声明非动画（flags=0），但塞了一个 ANMF 块进去
    let mut body = webp_chunk(b"VP8X", &[0u8; 10]);
    body.extend_from_slice(&webp_chunk(b"VP8 ", &[0u8; 16]));
    body.extend_from_slice(&webp_chunk(b"ANMF", &[0u8; 24]));
    let mut riff = b"RIFF".to_vec();
    riff.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
    riff.extend_from_slice(b"WEBP");
    riff.extend_from_slice(&body);
    std::fs::write(&path, &riff).unwrap();

    // 无论解码成功还是失败，都只能是 Err，绝不能 panic 杀死进程
    let result = wapng_split::catch_panic("解码", || {
        let fmt = format::sniff(&path)?;
        let mut src = decode::open(&path, fmt)?;
        let mut canvas = Vec::new();
        while src.next_frame(&mut canvas)?.is_some() {}
        Ok::<(), Box<dyn std::error::Error>>(())
    });
    // 关键断言：catch_panic 返回 Ok(Err(e)) 或 Ok(Ok(())) 都行，
    // 但绝不能是 Err(panic_payload) —— 那说明真的发生了 panic。
    assert!(result.is_ok(), "畸形 WebP 不应触发 panic：{:?}", result.err());
}

/// 助造函数：构造一个 RIFF chunk。
fn webp_chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(tag);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    if data.len() % 2 != 0 {
        out.push(0);
    }
    out
}

/// 每个测试独立的临时目录。
fn tempfile_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("wapng_fix_{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
