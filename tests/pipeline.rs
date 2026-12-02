//! 端到端：现场造一个 2 帧 APNG，跑完整链路，校验帧数与像素。

use std::path::PathBuf;

use wapng_split::{run, Job, Progress};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("wapng_it_{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 2 帧 4x4 APNG：帧 0 全红，帧 1 只覆盖右下 2x2 为蓝。
fn make_apng(path: &PathBuf) {
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut enc = png::Encoder::new(file, 4, 4);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_animated(2, 0).unwrap();
    enc.set_frame_delay(1, 10).unwrap();
    let mut w = enc.write_header().unwrap();

    w.write_image_data(&[255, 0, 0, 255].repeat(16)).unwrap();

    w.set_frame_dimension(2, 2).unwrap();
    w.set_frame_position(2, 2).unwrap();
    w.set_blend_op(png::BlendOp::Source).unwrap();
    w.set_dispose_op(png::DisposeOp::None).unwrap();
    w.set_frame_delay(1, 10).unwrap();
    w.write_image_data(&[0, 0, 255, 255].repeat(4)).unwrap();
    w.finish().unwrap();
}

#[test]
fn splits_apng_end_to_end() {
    let dir = tmp("apng");
    let src = dir.join("in.png");
    let out = dir.join("frames");
    make_apng(&src);

    let mut frames_seen = 0u32;
    let mut totals = Vec::new();
    let summary = run(
        &Job {
            input: src.clone(),
            out_dir: out.clone(),
        },
        |p| {
            if let Progress::Frame { meta, total, .. } = p {
                frames_seen += 1;
                totals.push((meta.index, meta.delay_ms, meta.x, meta.y, total));
            }
        },
    )
    .unwrap();

    assert_eq!(summary.info.frame_count, 2);
    assert_eq!(summary.written, 2);
    assert_eq!(frames_seen, 2);

    // 时长 1/10 秒 = 100ms，第 2 帧偏移 (2,2)
    assert_eq!(totals[0], (0, 100, 0, 0, 2));
    assert_eq!(totals[1], (1, 100, 2, 2, 2));

    // 命名稳定
    assert!(out.join("frame_0001.png").exists());
    assert!(out.join("frame_0002.png").exists());
    assert!(!out.join("frame_0003.png").exists());

    // 第 2 帧应是「红底 + 右下蓝」，即合成后的完整画布
    let d = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(out.join("frame_0002.png")).unwrap(),
    ));
    let mut r = d.read_info().unwrap();
    let mut buf = vec![0u8; r.output_buffer_size().unwrap()];
    r.next_frame(&mut buf).unwrap();
    let px = |x: usize, y: usize| {
        let o = (y * 4 + x) * 4;
        [buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]
    };
    assert_eq!(px(0, 0), [255, 0, 0, 255], "左上应保持上一帧的红");
    assert_eq!(px(3, 3), [0, 0, 255, 255], "右下应被第二帧覆盖为蓝");
}

#[test]
fn rejects_non_image_input() {
    let dir = tmp("bad");
    let src = dir.join("nope.bin");
    std::fs::write(&src, b"hello world, not an image").unwrap();
    let err = run(
        &Job {
            input: src,
            out_dir: dir.join("frames"),
        },
        |_| {},
    )
    .unwrap_err();
    assert!(err.to_string().contains("无法识别的文件头"));
}
