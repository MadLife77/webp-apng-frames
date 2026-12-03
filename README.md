# wapng-split v1.0

WebP / APNG 动画帧分解工具（Rust + Win32/GDI 原生 exe）。

[![CI](https://github.com/MadLife77/webp-apng-frames/actions/workflows/ci.yml/badge.svg)](https://github.com/MadLife77/webp-apng-frames/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/MadLife77/webp-apng-frames)](https://github.com/MadLife77/webp-apng-frames/releases/latest)
[![License](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

## 下载

发行版页面：<https://github.com/MadLife77/webp-apng-frames/releases/latest>

`wapng-split-v1.0.zip` 内含：

| 文件 | 说明 |
|---|---|
| `wapng-gui.exe` | 图形界面版（双击运行） |
| `wapng-split.exe` | 命令行版 |

## 分层

| 层 | 文件 | 职责 |
|---|---|---|
| 格式识别 | `src/format.rs` | 只读 12 字节文件头，`RIFF`+`WEBP` → WebP，PNG 八字节签名 → APNG |
| 解码合成 | `src/decode/` | `FrameSource` 统一接口；`webp.rs` / `apng.rs` 各自实现 |
| 导出 | `src/export.rs` | 合成帧 → `frame_0001.png`（1 基、4 位补零） |
| 编码 | `src/render.rs` | PNG / JPEG / WebP（有损·无损）编码 + ZIP 打包 |
| 编排 | `src/lib.rs` | `run()` + `Progress` 事件，CLI 与 GUI 共用 |
| 界面 | `src/bin/wapng-gui.rs` | GDI 自绘窗口；`build.rs` 嵌入图标与 v1.0 版本资源 |

## 命令行

```bash
cargo run --release -- <输入.webp|.png> [输出目录]
```

输出目录缺省为 `<输入名>_frames`。

## 图形界面

```bash
cargo run --release --bin wapng-gui -- <输入.webp|.png>
```

- 上传：点击选择 / 拖拽 / `Ctrl+V` 粘贴，支持批量
- 导出格式：PNG（无损）/ JPEG（有损）/ WebP（有损）/ WebP（无损）
- 「下载选中」逐帧写出，「打包全部为 ZIP」打包全部帧
- 默认导出目录：`%USERPROFILE%\Downloads\webp_apng`（首次导出时自动创建）

## 帧参数

每帧输出：`时长(ms)`、`偏移(x,y)`、`矩形(w,h)`、`blend`、`dispose`。
GUI 暂不展示这些参数（解码器已合成完整画布），是后续「原始子帧模式」的接口。

## 构建说明

依赖全部随仓库提供在 `vendor/`（`cargo vendor` 生成，含校验文件），通过
`.cargo/config.toml` 的 source 替换指向本地目录，可在**完全离线**的环境构建：

```bash
cargo build --release --offline
```

> 用 source 替换而非 `[patch.crates-io]`，是因为同名多版本依赖只有 source 替换能处理
> （`png` 需要 `miniz_oxide 0.8.9`，`flate2` 需要 `0.9.1`）。

Windows 资源（图标 `resources/app.ico`、版本 v1.0）由 `build.rs` + `winres`
在编译期嵌入；`resources/app.ico` 由 `icon_src.png` 经 `make_ico.py` 生成
（16/24/32/48/64/128/256 七档）。

## 未实现（留扩展点）

- 批量处理：`Job` 单文件，包一层遍历即可
- 原始子帧导出：`FrameMeta` 已带矩形与 blend/dispose，接 `decode` 内部子帧缓冲即可
- GUI 帧参数面板：消费 `Progress` 的四个状态位（文件信息 / 帧总数 / 当前帧 / 进度）

## 免责声明

本项目**仅供学习与技术研究使用**。

- **仅限学习研究**：本项目的代码与文档用于技术学习、研究与交流，不构成任何形式的产品或服务承诺。
- **禁止违法使用**：不得将本项目用于任何违反所在地法律法规的用途。使用者应确保其使用行为合法合规，并对使用目的与使用方式负全部责任。
- **责任免除**：使用者应自行承担因使用或无法使用本工具而产生的一切后果。作者不对任何直接或间接损失承担责任，包括但不限于数据丢失、文件损坏、业务中断或第三方索赔。

## License

[MIT](LICENSE)。`vendor/` 下随仓库提供的第三方 crate 保留各自许可证。
