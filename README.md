# wapng-split v1.1.1

WebP / APNG 动画帧分解工具（Rust + Win32/GDI 原生 exe）。

[![CI](https://github.com/MadLife77/webp-apng-frames/actions/workflows/ci.yml/badge.svg)](https://github.com/MadLife77/webp-apng-frames/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/MadLife77/webp-apng-frames)](https://github.com/MadLife77/webp-apng-frames/releases/latest)
[![License](https://img.shields.io/github/license/MadLife77/webp-apng-frames)](LICENSE)

## 下载

发行版页面：<https://github.com/MadLife77/webp-apng-frames/releases/latest>

`wapng-split-v1.1.1.zip` 内含：

| 文件 | 说明 |
|---|---|
| `wapng-split.exe` | **单文件版**：双击即图形界面；加 `--cli` 参数走命令行 |

## 已知问题：加速器 / 录屏工具注入导致闪退（环境级）

> **本程序无法消除由第三方覆盖层注入引起的闪退。** 崩溃发生在被注入的 DLL 内部，
> 不是本程序的代码里。若你遇到双击后立即闪退：
>
> 1. **完全退出**游戏加快 / 其它加速器 / 录屏工具（托盘图标右键退出，不是关窗口）；
> 2. 或在它们里关闭「游戏内覆盖 / Overlay / 进程注入」类开关；
> 3. 或把 `wapng-split.exe` 加入它们的排除名单。
>
> v1.1.0 起（v1.1.1 补充了实测结论），程序启动时会**只读**检测这类注入并在界面上给出提示；
> 它**不会**卸载、修改或屏蔽任何系统文件。
>
> 判定依据：崩溃故障模块为 `%LOCALAPPDATA%\GamePPSdk\*\GPP64.dll`，
> 同一机器上与本项目无关的其它 GUI 程序也在同一 DLL 同一偏移崩溃
> （近 30 天共 215 次）；本程序导入表不含该 DLL 且全部为 DELAY-LOAD；
> 命令行版从不崩溃；改名后运行仍崩溃。
>
> **为什么不在程序里直接拦截？** 这条路**实测过**，走不通：
>
> - Windows 官方的镜像加载白名单（`ProcessImageLoadPolicy`，最对口的手段）
>   在本机**无法配置**（带真实白名单时返回 `ERROR_INVALID_PARAMETER`，
>   而能被接受的空策略并不拦截任何东西）；
> - 注入**发生在 `main()` 之后** —— 时机探针显示 `main()` 入口时进程内只有
>   7 个系统模块、没有任何 `GPP*`，应用侧「预先设防」来不及；
> - 对已注入的 DLL 调 `FreeLibrary` 卸载**反而更危险**：它挂着全局钩子，
>   卸载会让钩子指向已释放的代码；
> - 「检测到就退出」只能自保，代价是让程序在用户机器上一开就退。
>
> 完整实验记录（含错误码与对照结果）见 `RELEASE_NOTES.md`。

## 分层

| 层 | 文件 | 职责 |
|---|---|---|
| 格式识别 | `src/format.rs` | 只读 12 字节文件头，`RIFF`+`WEBP` -> WebP，PNG 八字节签名 -> APNG |
| 解码合成 | `src/decode/` | `FrameSource` 统一接口；`webp.rs` / `apng.rs` 各自实现 |
| 导出 | `src/export.rs` | 合成帧 -> `frame_0001.png`（1 基、4 位补零） |
| 编码 | `src/render.rs` | PNG / JPEG / WebP（有损·无损）编码 + ZIP 打包 |
| 编排 | `src/lib.rs` | `run()` + `Progress` 事件，CLI 与 GUI 共用 |
| GDI 封装 | `src/gdi.rs` | RAII 守卫：选入 -> 逆序还原 -> 删除，杜绝 DC 残留野对象 |
| 环境诊断 | `src/diag.rs` | 只读枚举已加载模块，识别覆盖层注入 |
| 界面 | `src/gui.rs` | GDI 自绘窗口；后台线程 + 世代号消息回贴；**拖拽上传**（`DragAcceptFiles` + `WM_DROPFILES`）；`build.rs` 嵌入图标与版本资源 |
| 命令行 | `src/cli.rs` | 命令行模式的参数解析与输出 |
| 入口 | `src/main.rs` | 单一 exe：按参数决定走图形界面还是命令行 |

## 两种用法（同一个 exe）

发行包里只有**一个** `wapng-split.exe`，它按参数决定走哪条路：

| 怎么启动 | 走哪条路 |
|---|---|
| 双击（无参数） | 图形界面 |
| 双击时带上文件路径 / 把文件拖到 exe 图标上 | 图形界面，并直接打开该文件 |
| `wapng-split.exe --cli <输入文件> [输出目录]` | 命令行分解 |
| `wapng-split.exe --help` / `--version` | 帮助 / 版本号 |

命令行模式下输出目录缺省为 `<输入名>_frames`。

```bash
wapng-split --cli <输入.webp|.png> [输出目录]
```

## 图形界面

```bash
cargo run --release -- <输入.webp|.png>
```

- 上传：**拖拽文件到上传框** / 点击选择 / `Ctrl+V` 粘贴，支持批量（单次上限 100 个文件）
- 导出格式：PNG（无损）/ JPEG（有损）/ WebP（有损）/ WebP（无损）
- 「下载选中」逐帧写出，「打包全部为 ZIP」打包全部帧
- 默认导出目录：`%USERPROFILE%\Downloads\webp_apng`（首次导出时自动创建）
- 解码与导出均在后台线程完成，导入期间界面保持可响应
- 拖拽文件悬停在窗口上时，上传框会高亮提示「可以松手」

## 帧参数

每帧输出：`时长(ms)`、`偏移(x,y)`、`矩形(w,h)`、`blend`、`dispose`。
GUI 暂不展示这些参数（解码器已合成完整画布），是后续「原始子帧模式」的接口。

## 构建

依赖全部随仓库提供在 `vendor/`（`cargo vendor` 生成，含校验文件），通过
`.cargo/config.toml` 的 source 替换指向本地目录，可在**完全离线**的环境构建：

```bash
cargo build --release --offline
cargo test --offline
```

> 用 source 替换而非 `[patch.crates-io]`，是因为同名多版本依赖只有 source 替换能处理
> （`png` 需要 `miniz_oxide 0.8.9`，`flate2` 需要 `0.9.1`）。

Windows 资源（图标 `resources/app.ico`、版本信息）由 `build.rs` + `winres`
在编译期嵌入；版本号**从 `Cargo.toml` 读取**，不会与 crate 版本漂移。
`resources/app.ico` 由 `icon_src.png` 经 `make_ico.py` 生成
（16/24/32/48/64/128/256 七档）。

## 打包发行

```powershell
pwsh -File release.ps1
```

脚本做四件事，每一步都是为了**杜绝「发布产物与源码不同步」**：

1. `cargo build --release --offline`；
2. **新鲜度闸门** —— 产物必须比所有 `src/` 文件都新，否则直接失败；
3. 把**这一次构建**的 exe 复制进 `dist/wapng-split-vX.Y.Z/`，
   并用**同一批文件**生成 `dist/wapng-split-vX.Y.Z.zip`；
4. 打印每个文件的 SHA256，并写出 `dist/wapng-split-vX.Y.Z.manifest.json`。

CI（`.github/workflows/ci.yml`）发行流水线调用同一个脚本，并额外校验
「dist 目录里的 exe」与「zip 里的 exe」是同一份构建（SHA256 比对）。

## 稳定性测试

```powershell
pwsh -File tests/smoke.ps1                       # 连启 30 轮，断言无异常退出
pwsh -File tests/smoke.ps1 -ExePath dist\wapng-split-v1.2.0\wapng-split.exe
```

脚本同时轮询窗口 `Responding` 状态，用于发现「导入大文件时 UI 线程被阻塞」。

## 未实现（留扩展点）

- 原始子帧导出：`FrameMeta` 已带矩形与 blend/dispose，接 `decode` 内部子帧缓冲即可
- GUI 帧参数面板：消费 `Progress` 的四个状态位（文件信息 / 帧总数 / 当前帧 / 进度）

## 免责声明

本项目**仅供学习与技术研究使用**。

- **仅限学习研究**：本项目的代码与文档用于技术学习、研究与交流，不构成任何形式的产品或服务承诺。
- **禁止违法使用**：不得将本项目用于任何违反所在地法律法规的用途。使用者应确保其使用行为合法合规，并对使用目的与使用方式负全部责任。
- **责任免除**：使用者应自行承担因使用或无法使用本工具而产生的一切后果。作者不对任何直接或间接损失承担责任，包括但不限于数据丢失、文件损坏、业务中断或第三方索赔。

## License

[MIT](LICENSE)。`vendor/` 下随仓库提供的第三方 crate 保留各自许可证。
