//! WebP / APNG 帧分解工具 —— Win32 桌面界面。
//!
//! 复用 `wapng_split` 的 format / decode / render 三层，只负责绘制与输入。
//!
//! 作为库模块存在，`src/main.rs` 决定是走图形界面还是命令行，
//! 最终只产出一个 exe。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Graphics::GdiPlus::{
    CompositingModeSourceOver, CompositingQualityHighQuality, CombineModeIntersect, CombineModeReplace, DashCapFlat,
    DashCapRound, DashStyleDash, FillModeAlternate, GdipAddPathArc, GdipAddPathLine,
    GdipAddPathRectangle, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath, GdipCreatePen1,
    GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen,
    GdipDrawLine, GdipDrawPath, GdipFillEllipseI, GdipFillPath, GdipRestoreGraphics,
    GdipSaveGraphics, GdipSetClipRectI, GdipSetCompositingMode, GdipSetCompositingQuality, GdipSetPenDashStyle,
    GdipSetPenLineCap197819, GdipSetPenLineJoin, GdipSetPixelOffsetMode, GdipSetSmoothingMode,
    GdiplusStartup, GdiplusStartupInput, GdiplusStartupOutput, GpBrush, GpGraphics, GpPath, GpPen,
    GpSolidFill, LineCapRound, LineJoinRound, PixelOffsetModeHighQuality, SmoothingModeAntiAlias,
    UnitPixel,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY,
    OFN_NOCHANGEDIR, OPENFILENAMEW,
};
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_CONTROL,
    VK_ESCAPE, VK_LBUTTON, VK_V,
};
use windows_sys::Win32::UI::Shell::{
    DragAcceptFiles, SHBrowseForFolderW, SHGetPathFromIDListW, BIF_EDITBOX, BIF_NEWDIALOGSTYLE,
    BIF_RETURNONLYFSDIRS, BROWSEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::decode;
use crate::format;
use crate::gdi;
use crate::render::{self, ExportFormat};

// ---------------------------------------------------------------- 颜色

// ---------------------------------------------------------------- 设计规范
// macOS / Apple 式简约风：白 + 冷灰 + 一档系统蓝，无饱和绿青、无厚重投影。

const C_PAGE: u32 = rgb(245, 245, 247); // Apple 灰页面底 #f5f5f7
const C_CARD: u32 = rgb(255, 255, 255); // 卡片 / 控件底 #ffffff
const C_LINE: u32 = rgb(229, 229, 234); // 极浅分割线 #e5e5ea
const C_BORDER: u32 = rgb(209, 209, 214); // 上传区虚线框 / 未选中框 #d1d1d6
const C_TITLE: u32 = rgb(0, 0, 0); // 标题纯黑 #000000
const C_TEXT: u32 = rgb(29, 29, 31); // 正文 #1d1d1f
const C_MUTED: u32 = rgb(110, 110, 115); // 次要文字 #6e6e73（灰底上满足对比度）
const C_BLUE: u32 = rgb(0, 113, 227); // Apple 蓝 #0071e3
const C_BLUE_HOVER: u32 = rgb(0, 119, 237); // Apple 蓝悬停 #0077ed
const C_BLUE_BG: u32 = rgb(235, 243, 254); // 极浅蓝悬停底
const C_CARD_HOVER: u32 = rgb(232, 232, 237); // 白胶囊悬停整片加深 #e8e8ed
const C_RED: u32 = rgb(255, 59, 48); // Apple 红 #ff3b30（仅失败/删除小面积）
const C_DARK: u32 = rgb(0, 0, 0); // 成功气泡纯黑胶囊
const C_PILL: u32 = rgb(245, 245, 247); // 键帽底 #f5f5f7

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

/// 两个 COLORREF 之间做线性插值（t=0 取 a，t=1 取 b）。
fn mix_color(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u32, y: u32| -> u32 {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u32
    };
    ch(a & 0xFF, b & 0xFF)
        | (ch((a >> 8) & 0xFF, (b >> 8) & 0xFF) << 8)
        | (ch((a >> 16) & 0xFF, (b >> 16) & 0xFF) << 16)
}

/// COLORREF (0x00BBGGRR) -> GDI+ ARGB (0xAARRGGBB)。
fn to_argb(c: u32, alpha: u8) -> u32 {
    ((alpha as u32) << 24)
        | ((c & 0xFF) << 16)
        | (c & 0xFF00)
        | ((c >> 16) & 0xFF)
}

/// Apple 标准减速曲线 cubic-bezier(0.25, 0.1, 0.25, 1)（二分求参，非线性 ease）。
fn ease_apple(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 || t >= 1.0 {
        return t;
    }
    let sx = |u: f32| {
        let s = 1.0 - u;
        0.75 * s * s * u + 0.75 * s * u * u + u * u * u
    };
    let sy = |u: f32| {
        let s = 1.0 - u;
        0.3 * s * s * u + 3.0 * s * u * u + u * u * u
    };
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..16 {
        let mid = (lo + hi) * 0.5;
        if sx(mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    sy((lo + hi) * 0.5)
}

fn anim_now() -> Instant {
    #[cfg(test)]
    {
        if let Some(t) = TEST_ANIM_NOW.with(|c| c.get()) {
            return t;
        }
    }
    Instant::now()
}

#[cfg(test)]
thread_local! {
    static TEST_ANIM_NOW: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// 围绕中心按比例缩放矩形（用于 active:scale 视觉反馈）。
fn scale_rect(r: &RECT, s: f32) -> RECT {
    if (s - 1.0).abs() < 0.001 {
        return *r;
    }
    let cx = (r.left + r.right) as f32 * 0.5;
    let cy = (r.top + r.bottom) as f32 * 0.5;
    let hw = (r.right - r.left) as f32 * s * 0.5;
    let hh = (r.bottom - r.top) as f32 * s * 0.5;
    RECT {
        left: (cx - hw).round() as i32,
        top: (cy - hh).round() as i32,
        right: (cx + hw).round() as i32,
        bottom: (cy + hh).round() as i32,
    }
}

// GDI+ 抗锯齿圆角：卡片 rounded-2xl(16) / 上传区 20 / 按钮与胶囊 rounded-full(999)
const R_CARD: i32 = 16;
const R_ZONE: i32 = 20;
const R_PILL: i32 = 999;
const R_BTN: i32 = 999;

// 帧卡片尺寸（布局 / 命中计算共用，避免每帧重建整个卡片列表）
const MAX_CONTENT_W: i32 = 1024; // max-w-5xl
const CARD_W: i32 = 236;
const CARD_H: i32 = 288;
const CARD_GAP: i32 = 20;

// 左下角导出目录选择器尺寸：主框与下拉行使用统一的路径文本宽度 DIR_PATH_W
const DIR_BOX_W: i32 = 420;
const DIR_PATH_W: i32 = 366;
const DIR_ROW_H: i32 = 30;
const DIR_ROW_GAP: i32 = 4;
const DIR_PANEL_PAD: i32 = 6;
const DIR_DELETE_W: i32 = 24;
const DIR_DELETE_H: i32 = 22;
const MAX_RECENT_DIRS: usize = 5;
const DIR_OPEN_SECS: f32 = 0.18;
const DIR_CLOSE_SECS: f32 = 0.14;

// 文字字号：标题（600 字重紧缩字距）/ 正文（400）/ 次要说明（400）
const F_TITLE: i32 = 30;
const F_BODY: i32 = 20;
const F_SMALL: i32 = 17;

// ---------------------------------------------------------------- 数据

#[derive(Clone)]
struct Frame {
    no: u32,
    delay_ms: u32,
    w: u32,
    h: u32,
    /// RGBA 画布用 Arc 共享：导出时只增引用计数，不在锁内整帧拷贝
    rgba: Arc<[u8]>,
    /// BGRA，给 StretchDIBits 用
    thumb: Vec<u8>,
    tw: u32,
    th: u32,
    sel: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    None,
    Zone,
    Clear,
    SelectAll,
    SelectNone,
    Combo,
    ComboPick(usize),
    Download,
    Zip,
    Card(usize),
    DirBox,
    DirPick(usize),
    DirDelete(usize),
    DirBrowse,
}

#[derive(Default, Clone)]
struct Layout {
    zone: RECT,
    clear: RECT,
    select_all: RECT,
    select_none: RECT,
    combo: RECT,
    download: RECT,
    zip: RECT,
    grid: RECT,
    combo_items: Vec<RECT>,
    /// 网格列数 / 总卡片数 / 当前滚动位置：卡片矩形按需 O(1) 计算，不再预分配 Vec<RECT>
    cols: i32,
    card_count: usize,
    scroll: i32,
    /// 网格内容超过可视高度时的可滚动上限
    scroll_max: i32,
    /// 纵向滚动条轨道 / 滑块
    scrollbar: RECT,
    thumb: RECT,
    has_scroll: bool,
    /// 左下角导出目录选择器：主框 / 上拉的历史路径面板 / 每行路径与删除按钮 / “选择文件夹…”行
    dir_box: RECT,
    dir_panel: RECT,
    dir_rows: Vec<RECT>,
    dir_deletes: Vec<RECT>,
    dir_pick: RECT,
    dir_menu_open: bool,
}

impl Layout {
    /// 卡片网格在容器内的左起点：在可用宽度内水平居中。
    fn cards_left(&self) -> i32 {
        let content_w = self.cols.max(1) * CARD_W + (self.cols.max(1) - 1) * CARD_GAP;
        let avail_right = if self.scrollbar.right > self.scrollbar.left {
            self.scrollbar.left - 8
        } else {
            self.grid.right
        };
        self.grid.left + ((avail_right - self.grid.left - content_w).max(0) / 2)
    }

    /// 第 i 张卡片的屏幕矩形。
    fn card_rect(&self, i: usize) -> RECT {
        let cols = self.cols.max(1);
        let col = i as i32 % cols;
        let row = i as i32 / cols;
        let cx = self.cards_left() + col * (CARD_W + CARD_GAP);
        let cy = self.grid.top + row * (CARD_H + CARD_GAP) - self.scroll;
        RECT {
            left: cx,
            top: cy,
            right: cx + CARD_W,
            bottom: cy + CARD_H,
        }
    }

    /// 坐标命中的卡片索引（与线性扫描 card_rect 等价，但 O(1)）。
    fn card_index_at(&self, x: i32, y: i32) -> Option<usize> {
        if self.cols <= 0 || self.card_count == 0 {
            return None;
        }
        let dx = x - self.cards_left();
        let dy = y + self.scroll - self.grid.top;
        if dx < 0 || dy < 0 {
            return None;
        }
        let col = dx / (CARD_W + CARD_GAP);
        let row = dy / (CARD_H + CARD_GAP);
        if col >= self.cols
            || dx % (CARD_W + CARD_GAP) >= CARD_W
            || dy % (CARD_H + CARD_GAP) >= CARD_H
        {
            return None;
        }
        let idx = (row * self.cols + col) as usize;
        (idx < self.card_count).then_some(idx)
    }

    /// 当前视口内可见的卡片索引区间。
    fn visible_cards(&self) -> std::ops::Range<usize> {
        if self.card_count == 0 || self.cols <= 0 {
            return 0..0;
        }
        let step_y = CARD_H + CARD_GAP;
        let view_h = (self.grid.bottom - self.grid.top).max(0);
        let rows = (self.card_count as i32 + self.cols - 1) / self.cols;
        let first_row = ((self.scroll - CARD_H + step_y - 1).div_euclid(step_y)).max(0);
        let last_row = ((self.scroll + view_h).div_euclid(step_y)).min(rows - 1);
        if last_row < first_row {
            return 0..0;
        }
        let start = (first_row as usize * self.cols as usize).min(self.card_count);
        let end = ((last_row as usize + 1) * self.cols as usize).min(self.card_count);
        start..end
    }
}

struct App {
    frames: Vec<Frame>,
    selected_count: usize,
    fmt: ExportFormat,
    canvas_w: u32,
    canvas_h: u32,
    file_bytes: u64,
    file_count: u32,
    duration_ms: u64,
    out_dir: PathBuf,
    /// 选择过的导出目录（最近优先，最多 MAX_RECENT_DIRS 条）
    recent_dirs: Vec<PathBuf>,
    dir_menu_open: bool,
    dir_anim_from: f32,
    dir_anim_since: Instant,
    dir_anim_active: bool,
    hover_dir_box: bool,
    hover_dir_item: Option<usize>,
    hover_dir_delete: Option<usize>,
    hover_dir_pick: bool,
    /// 是否已向系统注册 WM_MOUSELEAVE 跟踪
    mouse_tracked: bool,
    bubble: Option<(String, bool, Instant)>,
    /// 最近一次导入中失败的文件及其具体原因
    load_errors: Vec<String>,
    combo_open: bool,
    /// 当前鼠标悬停的控件（用于 500ms 渐入动画）
    hover_action: Action,
    hover_since: Instant,
    /// 正在渐出的上一个悬停控件
    leave_action: Action,
    leave_from: f32,
    leave_since: Instant,
    /// 其他仍在渐出中的悬停项：(动作, 渐出起点强度, 起始时刻)，避免快速扫过时旧项残留
    extra_leaves: Vec<(Action, f32, Instant)>,
    /// 鼠标按压缩放状态（active:scale 阻尼反馈）
    press_action: Action,
    press_dip: f32,
    press_since: Instant,
    press_from: f32,
    press_release: Option<Instant>,
    /// 鼠标正拖着文件悬停在窗口上（用于高亮上传区）
    drag_over: bool,
    scroll: i32,
    /// 滚动条拖拽状态
    drag_scroll: bool,
    drag_start_y: i32,
    drag_start_scroll: i32,
    /// 滚轮小步进累积余量（高精度触控板 delta < 120 不丢失）
    wheel_carry: i32,
    hover_thumb: bool,
    layout: Layout,
    busy: bool,
    /// 当前正在运行的后台任务世代号；完成消息的世代与之不符则丢弃
    task_epoch: u64,
    /// 复用的双缓冲后缓冲（仅窗口尺寸变化时重建）
    back: Option<gdi::BackBuffer>,
    f_title: *mut c_void,
    f_body: *mut c_void,
    f_small: *mut c_void,
}

/// App 内的 Win32 句柄（HWND / HFONT）都由 Mutex 串行访问，
/// 这里手动声明跨线程安全。
unsafe impl Send for App {}
unsafe impl Sync for App {}

impl App {
    fn new() -> Self {
        let now = anim_now();
        let (out_dir, recent_dirs) = load_prefs();
        Self {
            frames: Vec::new(),
            selected_count: 0,
            fmt: ExportFormat::Png,
            canvas_w: 0,
            canvas_h: 0,
            file_bytes: 0,
            file_count: 0,
            duration_ms: 0,
            out_dir,
            recent_dirs,
            dir_menu_open: false,
            dir_anim_from: 0.0,
            dir_anim_since: now,
            dir_anim_active: false,
            hover_dir_box: false,
            hover_dir_item: None,
            hover_dir_delete: None,
            hover_dir_pick: false,
            mouse_tracked: false,
            bubble: None,
            load_errors: Vec::new(),
            combo_open: false,
            hover_action: Action::None,
            hover_since: now,
            leave_action: Action::None,
            leave_from: 0.0,
            leave_since: now,
            extra_leaves: Vec::new(),
            press_action: Action::None,
            press_dip: 0.0,
            press_since: now,
            press_from: 1.0,
            press_release: None,
            drag_over: false,
            scroll: 0,
            drag_scroll: false,
            drag_start_y: 0,
            drag_start_scroll: 0,
            wheel_carry: 0,
            hover_thumb: false,
            layout: Layout::default(),
            busy: false,
            task_epoch: 0,
            back: None,
            f_title: std::ptr::null_mut(),
            f_body: std::ptr::null_mut(),
            f_small: std::ptr::null_mut(),
        }
    }

    /// 控件当前悬停强度 0..=1（cubic-bezier(0.25,0.1,0.25,1)，500ms）。
    #[cfg(test)]
    fn hover_value(&self, a: Action) -> f32 {
        self.hover_value_at(a, anim_now())
    }

    fn hover_value_at(&self, a: Action, now: Instant) -> f32 {
        if a == Action::None {
            return 0.0;
        }
        if self.hover_action == a {
            return ease_apple(now.saturating_duration_since(self.hover_since).as_secs_f32() / 0.5);
        }
        if self.leave_action == a {
            let k = (now.saturating_duration_since(self.leave_since).as_secs_f32() / 0.5).min(1.0);
            return self.leave_from * (1.0 - ease_apple(k));
        }
        for &(la, from, since) in &self.extra_leaves {
            if la == a {
                let k = (now.saturating_duration_since(since).as_secs_f32() / 0.5).min(1.0);
                return from * (1.0 - ease_apple(k));
            }
        }
        0.0
    }

    fn set_hover(&mut self, next: Action) {
        if self.hover_action == next {
            return;
        }
        let now = anim_now();
        // 先读取当前各动画在 now 的实时值，再改状态（顺序不能颠倒）
        let prev_leave = self.leave_action;
        let prev_leave_val = if prev_leave != Action::None { self.hover_value_at(prev_leave, now) } else { 0.0 };
        let prev_hover = self.hover_action;
        let prev_hv = if prev_hover != Action::None { self.hover_value_at(prev_hover, now) } else { 0.0 };

        self.extra_leaves.retain(|e| {
            e.0 != next && now.saturating_duration_since(e.2).as_secs_f32() < 0.5
        });
        // 原 leave_action 若仍在渐出且未成为新悬停项，转入 extra_leaves 以当前强度继续平滑渐出
        if prev_leave != Action::None && prev_leave != next && prev_leave_val > 0.001 {
            self.extra_leaves.retain(|e| e.0 != prev_leave);
            self.extra_leaves.push((prev_leave, prev_leave_val, now));
        }
        if prev_hover != Action::None && prev_hv > 0.005 {
            self.leave_action = prev_hover;
            self.leave_from = prev_hv;
            self.leave_since = now;
        } else {
            self.leave_action = Action::None;
        }
        self.hover_action = next;
        self.hover_since = now;
    }

    /// 按压阻尼缩放：按住快速下沉至 1-dip（100ms ease-out 消除迟滞），松开后 250ms 丝滑回弹至 1.0。
    #[cfg(test)]
    fn press_scale(&self, a: Action) -> f32 {
        self.press_scale_at(a, anim_now())
    }

    fn press_scale_at(&self, a: Action, now: Instant) -> f32 {
        if self.press_action != a || a == Action::None {
            return 1.0;
        }
        match self.press_release {
            None => {
                let k = (now.saturating_duration_since(self.press_since).as_secs_f32() / 0.10).min(1.0);
                let ease_out = 1.0 - (1.0 - k) * (1.0 - k) * (1.0 - k);
                1.0 - self.press_dip * ease_out
            }
            Some(t0) => {
                let k = ease_apple(now.saturating_duration_since(t0).as_secs_f32() / 0.25);
                self.press_from + (1.0 - self.press_from) * k
            }
        }
    }

    /// 目录下拉菜单开合切换：记录当前动画进度作为新过渡起点，打断时连续无跳变。
    fn set_dir_menu(&mut self, open: bool) {
        if self.dir_menu_open == open {
            return;
        }
        let now = anim_now();
        self.dir_anim_from = self.dir_menu_progress_at(now);
        self.dir_anim_since = now;
        self.dir_menu_open = open;
        self.dir_anim_active = true;
        self.hover_dir_item = None;
        self.hover_dir_delete = None;
        self.hover_dir_pick = false;
    }

    fn dir_menu_progress_at(&self, now: Instant) -> f32 {
        let dur = if self.dir_menu_open { DIR_OPEN_SECS } else { DIR_CLOSE_SECS };
        let k = ease_apple(now.saturating_duration_since(self.dir_anim_since).as_secs_f32() / dur);
        let p = if self.dir_menu_open {
            self.dir_anim_from + (1.0 - self.dir_anim_from) * k
        } else {
            self.dir_anim_from * (1.0 - k)
        };
        p.clamp(0.0, 1.0)
    }

    fn dir_menu_finished(&self, now: Instant) -> bool {
        let dur = if self.dir_menu_open { DIR_OPEN_SECS } else { DIR_CLOSE_SECS };
        now.saturating_duration_since(self.dir_anim_since).as_secs_f32() >= dur
    }

    fn reset(&mut self) {
        self.frames.clear();
        self.selected_count = 0;
        self.canvas_w = 0;
        self.canvas_h = 0;
        self.file_bytes = 0;
        self.file_count = 0;
        self.duration_ms = 0;
        self.scroll = 0;
        self.drag_scroll = false;
        self.hover_thumb = false;
        self.bubble = None;
        self.load_errors.clear();
    }

    /// 选中新的导出目录：更新当前值，写入最近缓存（去重、最近优先、最多 5 条）并持久化。
    fn remember_dir(&mut self, dir: PathBuf) {
        self.out_dir = dir;
        push_recent(&mut self.recent_dirs, self.out_dir.clone());
        save_prefs(&self.out_dir, &self.recent_dirs);
    }

    fn selected(&self) -> Vec<usize> {
        (0..self.frames.len()).filter(|&i| self.frames[i].sel).collect()
    }

    fn say(&mut self, text: impl Into<String>, ok: bool) {
        self.bubble = Some((text.into(), ok, Instant::now()));
    }

    fn bubble_view(&self) -> Option<(&str, bool)> {
        match &self.bubble {
            Some((t, ok, at)) if self.busy || at.elapsed().as_millis() < 2200 => {
                Some((t.as_str(), *ok))
            }
            _ => None,
        }
    }
}

fn default_out_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into());
    PathBuf::from(home).join("Downloads").join("webp_apng")
}

/// 最近导出目录的持久化文件：`%LOCALAPPDATA%\wapng-split\recent_dirs.txt`。
fn prefs_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|p| PathBuf::from(p).join("AppData").join("Local"))
        })?;
    Some(base.join("wapng-split").join("recent_dirs.txt"))
}

/// 把目录放进最近列表：去重、置顶、最多 5 条。
fn push_recent(recent: &mut Vec<PathBuf>, dir: PathBuf) {
    recent.retain(|p| p != &dir);
    recent.insert(0, dir);
    recent.truncate(MAX_RECENT_DIRS);
}

/// 解析持久化内容：第一行是当前导出目录，其后每行一条最近路径。
fn parse_prefs(content: &str, default_dir: PathBuf) -> (PathBuf, Vec<PathBuf>) {
    let mut lines = content.lines().filter(|l| !l.is_empty());
    let out_dir = lines
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| default_dir.clone());
    let mut recent = Vec::new();
    for line in lines {
        let p = PathBuf::from(line);
        if recent.contains(&p) {
            continue;
        }
        recent.push(p);
        if recent.len() >= MAX_RECENT_DIRS {
            break;
        }
    }
    (out_dir, recent)
}

fn load_prefs() -> (PathBuf, Vec<PathBuf>) {
    let default_dir = default_out_dir();
    let Some(path) = prefs_path() else {
        return (default_dir, Vec::new());
    };
    match std::fs::read_to_string(&path) {
        Ok(content) => parse_prefs(&content, default_dir),
        Err(_) => (default_dir, Vec::new()),
    }
}

fn save_prefs(out_dir: &Path, recent: &[PathBuf]) {
    let Some(path) = prefs_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut content = String::new();
    content.push_str(&out_dir.to_string_lossy());
    content.push('\n');
    for p in recent.iter().take(MAX_RECENT_DIRS) {
        content.push_str(&p.to_string_lossy());
        content.push('\n');
    }
    let _ = std::fs::write(&path, content);
}

static APP: OnceLock<Mutex<App>> = OnceLock::new();

fn app() -> &'static Mutex<App> {
    APP.get_or_init(|| Mutex::new(App::new()))
}

/// 后台任务完成后回贴给 UI 线程的自定义消息
const WM_APP_LOAD_DONE: u32 = WM_APP + 1;
const WM_APP_EXPORT_DONE: u32 = WM_APP + 2;
/// 悬停颜色过渡动画定时器
const TIMER_HOVER: usize = 3;

/// 后台任务的「世代号」。
///
/// 每次启动一个新任务就自增，并随完成消息一起回传。UI 收到消息时比对
/// `wParam` 里的世代号：只有与当前世代一致的消息才被采纳。
///
/// 这解决了一个真实存在的竞态：若用户在任务 A 未完成时又触发了任务 B
/// （例如窗口被最小化/恢复、系统重发消息），A 的完成消息可能晚于 B 到达；
/// 旧实现只按消息类型处理，A 的迟到消息会把 B 的结果覆盖掉，
/// 表现为「界面显示的帧数/导出结果对不上」。世代号让过期消息被安全丢弃。
fn next_task_epoch() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static EPOCH: AtomicU64 = AtomicU64::new(1);
    EPOCH.fetch_add(1, Ordering::SeqCst)
}

/// 把解码/导出等重活放到后台线程执行；完成后通过 PostMessage 通知 UI 刷新。
/// 任务内部必须自行用短临界区访问全局状态，不能全程持有 App 锁，
/// 否则 UI 线程会在 lock() 上阻塞、窗口照样被判为「未响应」。
///
/// 世代号随消息回传；UI 侧据此丢弃过期消息（见 `next_task_epoch`）。
/// 任务 panic 不会让 `busy` 卡在 true：无论正常结束还是 panic，都会回贴完成消息。
fn spawn_worker(hwnd: HWND, done_msg: u32, work: impl FnOnce() + Send + 'static) {
    // HWND 是裸指针，本身不 Send；转成 isize 跨线程传递，回贴时再还原
    let hwnd = hwnd as isize;
    let epoch = next_task_epoch();
    // 记录「当前认可的任务世代」：只有这一代的消息会被 UI 采纳。
    if let Ok(mut guard) = app().lock() {
        guard.task_epoch = epoch;
    }
    std::thread::spawn(move || {
        // 用 catch_unwind 兜住 panic，保证 busy 一定被复位、消息一定被回贴，
        // 否则一次 panic 就会让界面永远停在「正在处理…」而无法再次操作。
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
        if let Ok(mut guard) = app().lock() {
            guard.busy = false;
        }
        unsafe {
            PostMessageW(hwnd as HWND, done_msg, epoch as WPARAM, 0);
        }
    });
}

// ---------------------------------------------------------------- 小工具

/// 弹出致命错误对话框。
///
/// v1.0 在建窗失败时静默 `return`，用户只看到「双击后什么都没发生」。
/// 有了这个对话框，启动失败至少是可读、可上报的。
fn fatal_msg(title: &str, detail: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_OK, MB_TOPMOST,
    };
    let t = wide(title);
    let d = wide(detail);
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            d.as_ptr(),
            t.as_ptr(),
            MB_OK | MB_ICONERROR | MB_TOPMOST,
        );
    }
}

/// 环境诊断：若检测到已注入本进程的覆盖层 DLL，返回一句用户可读的提示。
///
/// 只做只读枚举。**不**卸载、不修改、不屏蔽任何工作区外的系统文件 ——
/// 那属于系统级处置，应由用户在对应软件里自行关闭覆盖层功能。
fn injection_note() -> Option<String> {
    let scan = crate::diag::scan_injected_modules();
    if !scan.ok {
        return None;
    }
    scan.notice()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn hit(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

// 绘制热路径固定颜色/样式的 GDI 画刷与画笔线程内缓存：
// 每次重绘不再为每张卡片反复 Create/Delete 同一批对象（种类有界，进程退出由系统回收）。
thread_local! {
    static BRUSH_CACHE: RefCell<HashMap<u32, HGDIOBJ>> = RefCell::new(HashMap::new());
    static PEN_CACHE: RefCell<HashMap<(i32, i32, u32), HGDIOBJ>> = RefCell::new(HashMap::new());
}

fn cached_brush(color: u32) -> Option<HGDIOBJ> {
    BRUSH_CACHE.with(|cache| {
        let hit = cache.borrow().get(&color).copied();
        if let Some(h) = hit {
            return Some(h);
        }
        let h = unsafe { CreateSolidBrush(color) };
        if gdi::is_invalid(h) {
            return None;
        }
        cache.borrow_mut().insert(color, h);
        Some(h)
    })
}

fn cached_pen(style: i32, width: i32, color: u32) -> Option<HGDIOBJ> {
    PEN_CACHE.with(|cache| {
        let key = (style, width, color);
        let hit = cache.borrow().get(&key).copied();
        if let Some(h) = hit {
            return Some(h);
        }
        let h = unsafe { CreatePen(style, width, color) };
        if gdi::is_invalid(h) {
            return None;
        }
        cache.borrow_mut().insert(key, h);
        Some(h)
    })
}

// ---------------------------------------------------------------- GDI+ 抗锯齿绘制

static GDIPLUS_TOKEN: OnceLock<usize> = OnceLock::new();

fn ensure_gdiplus() -> bool {
    if GDIPLUS_TOKEN.get().is_some() {
        return true;
    }
    let mut token = 0usize;
    let input = GdiplusStartupInput {
        GdiplusVersion: 1,
        DebugEventCallback: 0,
        SuppressBackgroundThread: 0,
        SuppressExternalCodecs: 0,
    };
    let mut output: GdiplusStartupOutput = unsafe { std::mem::zeroed() };
    let status = unsafe { GdiplusStartup(&mut token, &input, &mut output) };
    if status == 0 {
        let _ = GDIPLUS_TOKEN.set(token);
        true
    } else {
        false
    }
}

thread_local! {
    static ACTIVE_GFX: Cell<*mut GpGraphics> = const { Cell::new(std::ptr::null_mut()) };
}

/// 一次 `WM_PAINT` 期间的 GDI+ 图形上下文（线程内生效），退出时自动释放。
struct GfxGuard {
    g: *mut GpGraphics,
}

impl GfxGuard {
    unsafe fn new(hdc: HDC) -> Option<Self> {
        if !ensure_gdiplus() {
            return None;
        }
        let mut g: *mut GpGraphics = std::ptr::null_mut();
        if GdipCreateFromHDC(hdc, &mut g) != 0 || g.is_null() {
            return None;
        }
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHighQuality);
        GdipSetCompositingMode(g, CompositingModeSourceOver);
        GdipSetCompositingQuality(g, CompositingQualityHighQuality);
        ACTIVE_GFX.with(|c| c.set(g));
        Some(Self { g })
    }
}

impl Drop for GfxGuard {
    fn drop(&mut self) {
        ACTIVE_GFX.with(|c| c.set(std::ptr::null_mut()));
        unsafe {
            GdipDeleteGraphics(self.g);
        }
    }
}

fn active_gfx() -> Option<*mut GpGraphics> {
    ACTIVE_GFX.with(|c| {
        let p = c.get();
        if p.is_null() {
            None
        } else {
            Some(p)
        }
    })
}

/// 创建圆角矩形路径（浮点坐标，便于 0.5px 内缩描边保持边缘锐利）。
unsafe fn round_path_f(x: f32, y: f32, w: f32, h: f32, radius: f32) -> *mut GpPath {
    if w <= 0.0 || h <= 0.0 {
        return std::ptr::null_mut();
    }
    let mut path: *mut GpPath = std::ptr::null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path) != 0 {
        return std::ptr::null_mut();
    }
    let rad = radius.max(0.0).min(w / 2.0).min(h / 2.0);
    if rad < 0.5 {
        GdipAddPathRectangle(path, x, y, w, h);
        return path;
    }
    let d = rad * 2.0;
    // 顺时针四段圆弧 + 直线闭合
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathLine(path, x + rad, y, x + w - rad, y);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathLine(path, x + w, y + rad, x + w, y + h - rad);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathLine(path, x + w - rad, y + h, x + rad, y + h);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipAddPathLine(path, x, y + h - rad, x, y + rad);
    GdipClosePathFigure(path);
    path
}

unsafe fn round_path_rect(r: &RECT, radius: f32) -> *mut GpPath {
    round_path_f(
        r.left as f32,
        r.top as f32,
        (r.right - r.left) as f32,
        (r.bottom - r.top) as f32,
        radius,
    )
}

/// 带透明度的圆角矩形填充（用于投影/浅色叠层）。
unsafe fn round_fill_alpha(hdc: HDC, r: &RECT, radius: i32, color: u32, alpha: u8) {
    if alpha == 0 {
        return;
    }
    if let Some(g) = active_gfx() {
        let path = round_path_rect(r, radius as f32);
        if path.is_null() {
            return;
        }
        let mut brush: *mut GpSolidFill = std::ptr::null_mut();
        if GdipCreateSolidFill(to_argb(color, alpha), &mut brush) == 0 {
            GdipFillPath(g, brush as *mut GpBrush, path);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
        GdipDeletePath(path);
        return;
    }
    if alpha < 250 {
        return;
    }
    if let Some(brush) = cached_brush(color) {
        let nb = gdi::null_pen();
        if let Ok(_b) = gdi::Selected::new_borrowed(hdc, brush) {
            if let Ok(_p) = gdi::Selected::new_borrowed(hdc, nb) {
                RoundRect(hdc, r.left, r.top, r.right, r.bottom, radius * 2, radius * 2);
            }
        }
    }
}

/// 实心圆角矩形（GDI+ 抗锯齿；失败时退回 GDI）。
unsafe fn round_fill(hdc: HDC, r: &RECT, radius: i32, color: u32) {
    round_fill_alpha(hdc, r, radius, color, 255);
}

/// 圆角矩形描边（GDI+ 抗锯齿；描边内缩一半线宽，1px 边线更锐利）。
unsafe fn round_stroke(hdc: HDC, r: &RECT, radius: i32, color: u32, width: f32, dashed: bool) {
    if let Some(g) = active_gfx() {
        let w = width.max(0.6);
        let mut pen: *mut GpPen = std::ptr::null_mut();
        if GdipCreatePen1(to_argb(color, 255), w, UnitPixel, &mut pen) != 0 {
            return;
        }
        if dashed {
            GdipSetPenDashStyle(pen, DashStyleDash);
            GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapRound);
        } else {
            GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
        }
        GdipSetPenLineJoin(pen, LineJoinRound);
        let inset = w / 2.0;
        let path = round_path_f(
            r.left as f32 + inset,
            r.top as f32 + inset,
            (r.right - r.left) as f32 - w,
            (r.bottom - r.top) as f32 - w,
            (radius as f32 - inset).max(0.0),
        );
        if !path.is_null() {
            GdipDrawPath(g, pen, path);
            GdipDeletePath(path);
        }
        GdipDeletePen(pen);
        return;
    }
    let px_w = width.round().max(1.0) as i32;
    if let Some(pen) = cached_pen(if dashed { PS_DASH } else { PS_SOLID }, px_w, color) {
        let nb = gdi::null_brush();
        if let Ok(_b) = gdi::Selected::new_borrowed(hdc, nb) {
            if let Ok(_p) = gdi::Selected::new_borrowed(hdc, pen) {
                RoundRect(hdc, r.left, r.top, r.right, r.bottom, radius * 2, radius * 2);
            }
        }
    }
}

// 预乘 alpha 九宫格柔光阴影：一次性生成 96×96 纯黑 SDF 高斯衰减模板，
// 之后每次绘制只做九宫格 AlphaBlend（预乘像素硬件级合成），避免 GDI+ 逐像素实时半透明混合。
const SH_SRC: i32 = 96;
const SH_E: i32 = 24; // 卡片边缘距模板外框距离（阴影外侧衰减带宽）
const SH_CORE_ALPHA: f32 = 15.0; // 阴影核心最大 alpha（黑度约 6%，乘 strength 后柔和）

#[repr(C)]
#[derive(Clone, Copy)]
struct BlendFn {
    op: u8,
    flags: u8,
    const_alpha: u8,
    alpha_fmt: u8,
}

#[link(name = "msimg32")]
unsafe extern "system" {
    fn AlphaBlend(
        hdc_dest: HDC,
        x_dest: i32,
        y_dest: i32,
        w_dest: i32,
        h_dest: i32,
        hdc_src: HDC,
        x_src: i32,
        y_src: i32,
        w_src: i32,
        h_src: i32,
        blend: BlendFn,
    ) -> i32;
}

unsafe fn shadow_template_dc() -> Option<HDC> {
    thread_local! {
        static SHADOW_DC: std::cell::Cell<HDC> = const { std::cell::Cell::new(std::ptr::null_mut()) };
    }
    let cached = SHADOW_DC.with(|c| c.get());
    if !cached.is_null() {
        return Some(cached);
    }
    let screen = GetDC(std::ptr::null_mut());
    if screen.is_null() {
        return None;
    }
    let mdc = CreateCompatibleDC(screen);
    ReleaseDC(std::ptr::null_mut(), screen);
    if mdc.is_null() {
        return None;
    }
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = SH_SRC;
    bmi.bmiHeader.biHeight = -SH_SRC; // 自顶向下
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut c_void = std::ptr::null_mut();
    let bmp = CreateDIBSection(mdc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
    if bmp.is_null() || bits.is_null() {
        DeleteDC(mdc);
        return None;
    }
    // 卡片圆角矩形在源坐标 [SH_E, SH_E+3, SH_SRC-SH_E, SH_SRC-SH_E+3]，圆角半径 16，阴影向下偏移 3px
    let rad = 16.0f32;
    let cx = SH_SRC as f32 * 0.5;
    let cy = SH_SRC as f32 * 0.5 + 3.0;
    let half = (SH_SRC - 2 * SH_E) as f32 * 0.5;
    let buf = std::slice::from_raw_parts_mut(bits as *mut u8, (SH_SRC * SH_SRC * 4) as usize);
    for y in 0..SH_SRC {
        for x in 0..SH_SRC {
            let px = x as f32 + 0.5 - cx;
            let py = y as f32 + 0.5 - cy;
            // 圆角盒 SDF：外正内负
            let qx = px.abs() - (half - rad);
            let qy = py.abs() - (half - rad);
            let ox = qx.max(0.0);
            let oy = qy.max(0.0);
            let d = (ox * ox + oy * oy).sqrt() + qx.min(0.0).max(qy.min(0.0)) - rad;
            let a = if d <= 0.0 {
                SH_CORE_ALPHA
            } else {
                SH_CORE_ALPHA * (-(d * d) / (2.0 * 6.5 * 6.5)).exp()
            };
            let o = ((y * SH_SRC + x) * 4) as usize;
            // 纯黑预乘 alpha：B=G=R=0，A=a
            buf[o] = 0;
            buf[o + 1] = 0;
            buf[o + 2] = 0;
            buf[o + 3] = a.round().clamp(0.0, 255.0) as u8;
        }
    }
    SelectObject(mdc, bmp as HGDIOBJ);
    SHADOW_DC.with(|c| c.set(mdc));
    Some(mdc)
}

/// 柔和下投影：近似 shadow-[0_4px_12px_rgba(0,0,0,0.08)]，预乘九宫格快速合成。
unsafe fn soft_shadow(hdc: HDC, r: &RECT, radius: i32, strength: f32, clip: &RECT) {
    let _clip_guard = GdiClipGuard::new(hdc, clip);
    if strength <= 0.01 || active_gfx().is_none() {
        return;
    }
    let Some(src) = shadow_template_dc() else {
        return;
    };
    let _ = radius;
    let const_alpha = (255.0 * strength.clamp(0.0, 1.0)).round().clamp(0.0, 255.0) as u8;
    let bf = BlendFn { op: 0, flags: 0, const_alpha, alpha_fmt: 1 };

    // 模板圆角盒：[24, 27, 72, 75]、R=16；源固定带 1:1 映射，不拉伸圆角与衰减带
    let dx = [r.left - 24, r.left + 16, r.right - 16, r.right + 24];
    let dy = [r.top - 27, r.top + 16, r.bottom - 16, r.bottom + 21];
    let sx = [0, 40, 56, 96];
    let sy = [0, 43, 59, 96];
    for row in 0..3 {
        let dw = dx[row + 1] - dx[row];
        if dw <= 0 {
            continue;
        }
        for col in 0..3 {
            let dh = dy[col + 1] - dy[col];
            if dh <= 0 {
                continue;
            }
            AlphaBlend(
                hdc,
                dx[row],
                dy[col],
                dw,
                dh,
                src,
                sx[row],
                sy[col],
                sx[row + 1] - sx[row],
                sy[col + 1] - sy[col],
                bf,
            );
        }
    }
}

/// 下拉箭头：折线箭头，up 为真时朝上，否则朝下。
unsafe fn chevron(hdc: HDC, cx: i32, cy: i32, half: i32, color: u32, up: bool) {
    if let Some(g) = active_gfx() {
        let mut pen: *mut GpPen = std::ptr::null_mut();
        if GdipCreatePen1(to_argb(color, 255), 1.8, UnitPixel, &mut pen) == 0 {
            GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
            GdipSetPenLineJoin(pen, LineJoinRound);
            let mut path: *mut GpPath = std::ptr::null_mut();
            if GdipCreatePath(FillModeAlternate, &mut path) == 0 {
                let x = cx as f32;
                let y = cy as f32;
                let h = half as f32;
                if up {
                    GdipAddPathLine(path, x - h, y + 2.0, x, y - h + 2.0);
                    GdipAddPathLine(path, x, y - h + 2.0, x + h, y + 2.0);
                } else {
                    GdipAddPathLine(path, x - h, y - 2.0, x, y + h - 2.0);
                    GdipAddPathLine(path, x, y + h - 2.0, x + h, y - 2.0);
                }
                GdipDrawPath(g, pen, path);
                GdipDeletePath(path);
            }
            GdipDeletePen(pen);
        }
        return;
    }
    let Some(pen) = cached_pen(PS_SOLID, 2, color) else {
        return;
    };
    let nb = gdi::null_brush();
    let Ok(_brush) = gdi::Selected::new_borrowed(hdc, nb) else {
        return;
    };
    let Ok(_pen) = gdi::Selected::new_borrowed(hdc, pen) else {
        return;
    };
    let (p1, p2, p3) = if up {
        (
            POINT { x: cx - half, y: cy + 2 },
            POINT { x: cx, y: cy - half + 2 },
            POINT { x: cx + half, y: cy + 2 },
        )
    } else {
        (
            POINT { x: cx - half, y: cy - 2 },
            POINT { x: cx, y: cy + half - 2 },
            POINT { x: cx + half, y: cy - 2 },
        )
    };
    MoveToEx(hdc, p1.x, p1.y, std::ptr::null_mut());
    LineTo(hdc, p2.x, p2.y);
    LineTo(hdc, p3.x, p3.y);
}

/// 矢量对勾（圆头圆角，比字体符号更清晰居中）。
unsafe fn draw_check(_hdc: HDC, r: &RECT, color: u32, width: f32) {
    let Some(g) = active_gfx() else {
        return;
    };
    let mut pen: *mut GpPen = std::ptr::null_mut();
    if GdipCreatePen1(to_argb(color, 255), width, UnitPixel, &mut pen) != 0 {
        return;
    }
    GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
    GdipSetPenLineJoin(pen, LineJoinRound);
    let x = r.left as f32;
    let y = r.top as f32;
    let w = (r.right - r.left) as f32;
    let h = (r.bottom - r.top) as f32;
    let mut path: *mut GpPath = std::ptr::null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path) == 0 {
        GdipAddPathLine(path, x + w * 0.24, y + h * 0.52, x + w * 0.43, y + h * 0.70);
        GdipAddPathLine(path, x + w * 0.43, y + h * 0.70, x + w * 0.77, y + h * 0.33);
        GdipDrawPath(g, pen, path);
        GdipDeletePath(path);
    }
    GdipDeletePen(pen);
}

/// 矢量叉号（删除按钮 / 失败提示）。
unsafe fn draw_cross(_hdc: HDC, r: &RECT, color: u32, width: f32) {
    let Some(g) = active_gfx() else {
        return;
    };
    let mut pen: *mut GpPen = std::ptr::null_mut();
    if GdipCreatePen1(to_argb(color, 255), width, UnitPixel, &mut pen) != 0 {
        return;
    }
    GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
    let x = r.left as f32;
    let y = r.top as f32;
    let w = (r.right - r.left) as f32;
    let h = (r.bottom - r.top) as f32;
    let pad_x = w * 0.30;
    let pad_y = h * 0.30;
    GdipDrawLine(g, pen, x + pad_x, y + pad_y, x + w - pad_x, y + h - pad_y);
    GdipDrawLine(g, pen, x + w - pad_x, y + pad_y, x + pad_x, y + h - pad_y);
    GdipDeletePen(pen);
}

/// 上传区的向上箭头（矢量绘制，边缘平滑）。
unsafe fn upload_icon(_hdc: HDC, cx: i32, cy: i32, size: f32, color: u32) {
    let Some(g) = active_gfx() else {
        return;
    };
    let mut pen: *mut GpPen = std::ptr::null_mut();
    if GdipCreatePen1(to_argb(color, 255), 4.0, UnitPixel, &mut pen) != 0 {
        return;
    }
    GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
    GdipSetPenLineJoin(pen, LineJoinRound);
    let x = cx as f32;
    let y = cy as f32;
    let mut path: *mut GpPath = std::ptr::null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path) == 0 {
        GdipAddPathLine(path, x - size * 0.27, y - size * 0.08, x, y - size * 0.35);
        GdipAddPathLine(path, x, y - size * 0.35, x + size * 0.27, y - size * 0.08);
        GdipDrawPath(g, pen, path);
        GdipDeletePath(path);
    }
    GdipDrawLine(g, pen, x, y + size * 0.42, x, y - size * 0.30);
    GdipDeletePen(pen);
}

unsafe fn text(
    hdc: HDC,
    font: *mut c_void,
    s: &str,
    r: &RECT,
    color: u32,
    center: bool,
    vcenter: bool,
) {
    let w: Vec<u16> = s.encode_utf16().collect();
    if w.is_empty() {
        // DrawTextW 传 cchText=0 会当成空结尾字符串读取，悬空指针会崩溃
        return;
    }
    let Ok(_font) = gdi::SelectedFont::new(hdc, font as HGDIOBJ) else {
        return;
    };
    let _clip_guard = GdiClipGuard::new(hdc, &intersect_rects(r, &current_gdi_clip()));
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, color);
    let mut flags = DT_SINGLELINE | DT_NOPREFIX;
    if center {
        flags |= DT_CENTER;
    }
    if vcenter {
        flags |= DT_VCENTER;
    }
    let mut rect = *r;
    DrawTextW(hdc, w.as_ptr(), w.len() as i32, &mut rect, flags);
}

fn text_width(hdc: HDC, font: *mut c_void, s: &str) -> i32 {
    thread_local! {
        static TW_CACHE: RefCell<HashMap<(usize, String), i32>> = RefCell::new(HashMap::new());
    }
    let key = (font as usize, s.to_string());
    if let Some(hit) = TW_CACHE.with(|c| c.borrow().get(&key).copied()) {
        return hit;
    }
    unsafe {
        let w: Vec<u16> = s.encode_utf16().collect();
        if w.is_empty() {
            return 0;
        }
        let Ok(_font) = gdi::SelectedFont::new(hdc, font as HGDIOBJ) else {
            return 0;
        };
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        DrawTextW(
            hdc,
            w.as_ptr(),
            w.len() as i32,
            &mut r,
            DT_SINGLELINE | DT_NOPREFIX | DT_CALCRECT,
        );
        let width = r.right - r.left;
        TW_CACHE.with(|c| {
            let mut m = c.borrow_mut();
            if m.len() > 1024 {
                m.clear();
            }
            m.insert(key, width);
        });
        width
    }
}

/// 把路径截断到固定像素宽度内，超出部分以 "..." 结尾（保持各行长度统一）。
fn ellipsize_path(hdc: HDC, font: *mut c_void, s: &str, max_w: i32) -> String {
    let budget = (max_w - 2).max(0);
    if text_width(hdc, font, s) <= budget {
        return s.to_string();
    }
    const ELLIPSIS: &str = "...";
    let ew = text_width(hdc, font, ELLIPSIS);
    if budget <= ew {
        return ELLIPSIS.to_string();
    }
    let rest = budget - ew;
    let chars: Vec<char> = s.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let probe: String = chars[..mid].iter().collect();
        if text_width(hdc, font, &probe) <= rest {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let mut out: String = chars[..lo].iter().collect();
    out.push_str(ELLIPSIS);
    out
}

// ---------------------------------------------------------------- 缩略图

fn make_thumb(rgba: &[u8], w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let max_w = 212.0f32;
    let max_h = 220.0f32;
    let scale = (max_w / w as f32).min(max_h / h as f32).min(1.0);
    let tw = ((w as f32 * scale).round() as u32).max(1);
    let th = ((h as f32 * scale).round() as u32).max(1);
    let mut out = vec![0u8; (tw * th * 4) as usize];
    let wu = w as usize;
    let twu = tw as usize;

    // 源区间与缩放系数与旧实现完全一致，只是把浮点计算提到循环外、按整行切片求和
    let sx = w as f32 / tw as f32;
    let sy = h as f32 / th as f32;
    let mut x_ranges: Vec<(usize, usize)> = Vec::with_capacity(twu);
    for x in 0..tw {
        let x0 = (x as f32 * sx) as u32;
        let x1 = (((x + 1) as f32 * sx).ceil() as u32).min(w);
        x_ranges.push((x0 as usize, x1.max(x0 + 1).min(w) as usize));
    }
    let mut y_ranges: Vec<(usize, usize)> = Vec::with_capacity(th as usize);
    for y in 0..th {
        let y0 = (y as f32 * sy) as u32;
        let y1 = (((y + 1) as f32 * sy).ceil() as u32).min(h);
        y_ranges.push((y0 as usize, y1.max(y0 + 1).min(h) as usize));
    }

    for y in 0..th {
        let (y0, y1) = y_ranges[y as usize];
        for x in 0..tw {
            let (x0, x1) = x_ranges[x as usize];
            let (mut r, mut g, mut b, mut a) = (0u32, 0u32, 0u32, 0u32);
            for yy in y0..y1 {
                let row_start = (yy * wu + x0) * 4;
                let row_end = (yy * wu + x1) * 4;
                for px in rgba[row_start..row_end].chunks_exact(4) {
                    r += px[0] as u32;
                    g += px[1] as u32;
                    b += px[2] as u32;
                    a += px[3] as u32;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)).max(1) as u32;
            let o = (y as usize * twu + x as usize) * 4;
            // 缩略图铺白底：StretchDIBits 不认 alpha，直接把透明区合到白色上
            let a = a / n;
            let inv = 255 - a;
            out[o] = ((b / n) * a / 255 + inv) as u8;
            out[o + 1] = ((g / n) * a / 255 + inv) as u8;
            out[o + 2] = ((r / n) * a / 255 + inv) as u8;
            out[o + 3] = 255;
        }
    }
    (tw, th, out)
}

/// 纯 Rust 矩形求交（空交集返回 0 宽高矩形）。
fn intersect_rects(a: &RECT, b: &RECT) -> RECT {
    RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    }
}

// GDI 绝对裁剪守卫：GDI+ 绘制到 HDC 时会改写 HDC 的 GDI ClipRgn（局部重绘实测会被改成全屏），
// 因此所有 GDI 绘制（位图、AlphaBlend 阴影）必须自带 SaveDC + 绝对裁剪(RGN_COPY) + RestoreDC，
// 不能依赖外部 IntersectClipRect 在 GDI+ 调用后仍然生效。
thread_local! {
    static CURRENT_GDI_CLIP: Cell<RECT> = const { Cell::new(RECT { left: 0, top: 0, right: 32767, bottom: 32767 }) };
}

fn set_current_gdi_clip(r: &RECT) {
    CURRENT_GDI_CLIP.with(|c| c.set(*r));
}

fn current_gdi_clip() -> RECT {
    CURRENT_GDI_CLIP.with(|c| c.get())
}

struct GdiClipGuard(HDC, i32);

impl GdiClipGuard {
    unsafe fn new(hdc: HDC, r: &RECT) -> Self {
        let saved = SaveDC(hdc);
        let box_r = if r.right > r.left && r.bottom > r.top {
            *r
        } else {
            RECT { left: 0, top: 0, right: 0, bottom: 0 }
        };
        let rgn = CreateRectRgn(box_r.left, box_r.top, box_r.right, box_r.bottom);
        if !rgn.is_null() {
            ExtSelectClipRgn(hdc, rgn, RGN_COPY);
            DeleteObject(rgn);
        }
        Self(hdc, saved)
    }
}

impl Drop for GdiClipGuard {
    fn drop(&mut self) {
        if self.1 != 0 {
            unsafe { RestoreDC(self.0, self.1); }
        }
    }
}

/// 在缩略图内衬圆角区域内绘制位图，支持悬停 scale-105 放大而不越界。
unsafe fn draw_bitmap(
    hdc: HDC,
    clip: &RECT,
    x: i32,
    y: i32,
    dw: i32,
    dh: i32,
    tw: u32,
    th: u32,
    bgra: &[u8],
) {
    if bgra.is_empty() || tw == 0 || th == 0 || dw <= 0 || dh <= 0 || clip.right <= clip.left || clip.bottom <= clip.top {
        return;
    }
    // 自带绝对裁剪：防止 GDI+ 覆盖 HDC ClipRgn 后位图越界画出卡片/网格/dirty
    let _clip = GdiClipGuard::new(hdc, clip);
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = tw as i32;
    bi.bmiHeader.biHeight = -(th as i32);
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB;
    // 1:1 快路径：无需缩放与 HALFTONE，直接 COLORONCOLOR 块拷贝
    if dw == tw as i32 && dh == th as i32 {
        SetStretchBltMode(hdc, COLORONCOLOR);
        StretchDIBits(
            hdc, x, y, dw, dh, 0, 0, tw as i32, th as i32,
            bgra.as_ptr() as *const c_void, &bi, DIB_RGB_COLORS, SRCCOPY,
        );
        return;
    }
    // 缩放路径（悬停/动画中的卡片）：在 clip 基础上再叠加圆角内裁剪
    let rgn = CreateRoundRectRgn(clip.left, clip.top, clip.right, clip.bottom, 24, 24);
    if !rgn.is_null() {
        ExtSelectClipRgn(hdc, rgn, RGN_AND);
        DeleteObject(rgn);
    }
    SetStretchBltMode(hdc, HALFTONE);
    SetBrushOrgEx(hdc, x, y, std::ptr::null_mut());
    StretchDIBits(
        hdc, x, y, dw, dh, 0, 0, tw as i32, th as i32,
        bgra.as_ptr() as *const c_void, &bi, DIB_RGB_COLORS, SRCCOPY,
    );
}

// ---------------------------------------------------------------- 载入

// 后台解码产物：先在工作线程本地攒好，再用短临界区合并进 App
struct LoadOutcome {
    frames: Vec<Frame>,
    file_bytes: u64,
    file_count: u32,
    duration_ms: u64,
    canvas_w: u32,
    canvas_h: u32,
    message: String,
    ok: bool,
    /// 每个失败文件的具体原因（文件名 + 原因），用于在界面上如实告知
    errors: Vec<String>,
}

fn decode_paths(paths: &[PathBuf]) -> LoadOutcome {
    let mut frames: Vec<Frame> = Vec::new();
    let mut file_bytes: u64 = 0;
    let mut file_count: u32 = 0;
    let mut duration_ms: u64 = 0;
    let mut canvas_w = 0u32;
    let mut canvas_h = 0u32;
    let mut accepted = 0usize;
    let mut errors: Vec<String> = Vec::new();
    let mut taken = 0usize;

    for p in paths {
        if taken >= 100 {
            break;
        }
        taken += 1;

        // 识别失败：记录**具体原因**，不再静默跳过
        let fmt = match format::sniff(p) {
            Ok(f) => f,
            Err(e) => {
                errors.push(e.to_string());
                continue;
            }
        };

        // 打开失败（文件损坏 / 格式伪装）：同样记录原因
        let mut src = match decode::open(p, fmt) {
            Ok(s) => s,
            Err(e) => {
                errors.push(format!("{}：无法解码（{}）", file_name(p), e));
                continue;
            }
        };
        let info = src.info().clone();
        if canvas_w == 0 {
            canvas_w = info.width;
            canvas_h = info.height;
        }
        let mut canvas: Vec<u8> = Vec::new();
        let mut frame_err: Option<String> = None;
        loop {
            // 解码每一帧：出错要**报错**，不能默默少一帧
            match crate::catch_panic("解码帧", || src.next_frame(&mut canvas)) {
                Ok(Ok(Some(meta))) => {
                    let no = frames.len() as u32 + 1;
                    let (tw, th, thumb) = make_thumb(&canvas, info.width, info.height);
                    frames.push(Frame {
                        no,
                        delay_ms: meta.delay_ms,
                        w: info.width,
                        h: info.height,
                        // 直接移交画布所有权，省掉每帧一次整幅 clone
                        rgba: Arc::from(std::mem::take(&mut canvas)),
                        thumb,
                        tw,
                        th,
                        sel: false,
                    });
                    duration_ms += meta.delay_ms as u64;
                }
                Ok(Ok(None)) => break,
                Ok(Err(e)) => {
                    frame_err = Some(format!("{}：第 {} 帧解码失败（{}）", file_name(p), frames.len() + 1, e));
                    break;
                }
                Err(e) => {
                    frame_err = Some(format!("{}：{}", file_name(p), e));
                    break;
                }
            }
        }
        if let Some(e) = frame_err {
            errors.push(e);
            // 这一份文件已经解出了一些帧：仍然计入，但如实告知出错
            if frames.is_empty() {
                continue;
            }
        }
        file_bytes += std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        file_count += 1;
        accepted += 1;
    }
    let truncated = paths.len() > 100;
    let total = frames.len();
    let message = if accepted == 0 && !errors.is_empty() {
        // 全部失败：把**第一个**具体原因直接说出来，而不是「不支持的格式」
        let first = errors
            .first()
            .map(|s| s.as_str())
            .unwrap_or("未知原因");
        format!("未能导入任何文件：{first}")
    } else if accepted == 0 {
        "不支持的格式：仅接受 WebP / APNG 文件".to_string()
    } else if truncated {
        format!("已达单次上限 100 个文件，超出部分已截断；当前共 {} 帧", total)
    } else if !errors.is_empty() {
        format!(
            "已接收 {} 个文件，共 {} 帧（{} 个文件失败）",
            file_count,
            total,
            errors.len()
        )
    } else {
        format!("已接收 {} 个文件，共 {} 帧", file_count, total)
    };
    LoadOutcome {
        frames,
        file_bytes,
        file_count,
        duration_ms,
        canvas_w,
        canvas_h,
        message,
        ok: accepted > 0,
        errors,
    }
}

/// 取文件名（不含目录），用于错误提示。
fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| p.display().to_string())
}

// 短临界区：把后台解码产物合并进全局状态
fn merge_load(outcome: LoadOutcome) {
    let mut app = app().lock().unwrap();
    if app.canvas_w == 0 {
        app.canvas_w = outcome.canvas_w;
        app.canvas_h = outcome.canvas_h;
    }
    app.frames.extend(outcome.frames);
    app.file_bytes += outcome.file_bytes;
    app.file_count += outcome.file_count;
    app.duration_ms += outcome.duration_ms;
    app.say(outcome.message, outcome.ok);
    // 失败文件的具体原因也存下来，供界面如实展示
    if !outcome.errors.is_empty() {
        app.load_errors = outcome.errors;
    }
}

// ---------------------------------------------------------------- 导出

fn do_export(only_selected: bool) {
    // 短临界区快照帧索引、格式与输出目录；逐帧再加锁取 RGBA，编码/写盘在锁外完成
    let (idxs, fmt, dir): (Vec<usize>, ExportFormat, PathBuf) = {
        let app = app().lock().unwrap();
        let idxs: Vec<usize> = if only_selected {
            app.selected()
        } else {
            (0..app.frames.len()).collect()
        };
        (idxs, app.fmt, app.out_dir.clone())
    };
    if idxs.is_empty() {
        let mut app = app().lock().unwrap();
        app.say(
            if only_selected {
                "未选中任何帧，请先勾选要下载的帧"
            } else {
                "暂无可打包的帧"
            },
            false,
        );
        return;
    }

    let snapshot = |i: usize| -> (Arc<[u8]>, u32, u32) {
        let app = app().lock().unwrap();
        let f = &app.frames[i];
        (Arc::clone(&f.rgba), f.w, f.h)
    };

    let mut encode_failed = 0usize;
    let mut written = 0usize;
    let mut result: Result<(), String> = Ok(());

    if only_selected {
        // 逐帧编码完立刻写盘，不再先把所有编码结果攒在内存里
        for &i in &idxs {
            let (rgba, w, h) = snapshot(i);
            let data = match fmt.encode(&rgba, w, h) {
                Ok(d) => d,
                Err(_) => {
                    // 记录失败数：部分帧编码失败时也要如实告知用户，
                    // 否则会出现「说导出了 N 张，实际少了 M 张」的对不上。
                    encode_failed += 1;
                    continue;
                }
            };
            let name = render::frame_name(i as u32, fmt.ext());
            if let Err(e) = render::write_file(&dir, &name, &data) {
                result = Err(e.to_string());
                break;
            }
            written += 1;
        }
    } else {
        // 边编码边写入 ZIP 临时文件：只保留很小的中央目录，避免整包二次拷贝；
        // 全部写完后再按最终帧数重命名成原有命名格式。
        const TMP_ZIP: &str = ".wapng-frames.tmp.zip";
        let mut zip: Option<render::ZipWriter<std::io::BufWriter<std::fs::File>>> = None;
        for &i in &idxs {
            let (rgba, w, h) = snapshot(i);
            let data = match fmt.encode(&rgba, w, h) {
                Ok(d) => d,
                Err(_) => {
                    encode_failed += 1;
                    continue;
                }
            };
            if zip.is_none() {
                let created = std::fs::create_dir_all(&dir)
                    .and_then(|_| std::fs::File::create(dir.join(TMP_ZIP)));
                match created {
                    Ok(file) => {
                        zip = Some(render::ZipWriter::new(std::io::BufWriter::new(file)));
                    }
                    Err(e) => {
                        result = Err(e.to_string());
                        break;
                    }
                }
            }
            let name = render::frame_name(i as u32, fmt.ext());
            if let Some(zw) = zip.as_mut() {
                if let Err(e) = zw.add_entry(&name, &data) {
                    result = Err(e.to_string());
                    break;
                }
            }
            written += 1;
        }
        let tmp_path = dir.join(TMP_ZIP);
        if result.is_ok() && written > 0 {
            let final_name = format!("wapng-frames-{}x-{}.zip", written, fmt.ext());
            let finalized = match zip.take().expect("written > 0 时 zip 必然已创建").finish() {
                Ok(buf) => match buf.into_inner() {
                    Ok(file) => {
                        drop(file);
                        std::fs::rename(&tmp_path, dir.join(&final_name)).map_err(|e| e.to_string())
                    }
                    Err(e) => Err(e.into_error().to_string()),
                },
                Err(e) => Err(e.to_string()),
            };
            if let Err(e) = finalized {
                let _ = std::fs::remove_file(&tmp_path);
                result = Err(e);
            }
        } else if result.is_err() {
            // 先释放文件句柄再清理临时文件（Windows 下打开中的文件不能删）
            drop(zip.take());
            let _ = std::fs::remove_file(&tmp_path);
        }
    }

    if result.is_ok() && written == 0 {
        let mut app = app().lock().unwrap();
        app.say(
            if encode_failed > 0 {
                format!("导出失败：{encode_failed} 帧均无法编码")
            } else {
                "导出失败：未能编码任何帧".to_string()
            },
            false,
        );
        return;
    }

    let mut app = app().lock().unwrap();
    match result {
        Ok(()) => {
            if encode_failed > 0 {
                app.say(
                    format!("已下载 {} 张图（{} 帧编码失败已跳过）", written, encode_failed),
                    false,
                );
            } else {
                app.say(format!("已成功下载 {} 张图", written), true);
            }
        }
        Err(e) => app.say(format!("写入失败：{}", e), false),
    }
}

// ---------------------------------------------------------------- 文件对话框

unsafe fn pick_files(hwnd: HWND) -> Vec<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let filter: Vec<u16> = "图片文件 (*.webp;*.png;*.apng)\0*.webp;*.png;*.apng\0所有文件 (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title = wide("选择 WebP / APNG 动画文件");
    let mut ofn: OPENFILENAMEW = std::mem::zeroed();
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_ALLOWMULTISELECT | OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_HIDEREADONLY
        | OFN_NOCHANGEDIR;

    if GetOpenFileNameW(&mut ofn) == 0 {
        return Vec::new();
    }

    // 多选时：目录\0名1\0名2\0\0；单选时：完整路径\0\0
    let mut parts: Vec<String> = Vec::new();
    let mut start = 0usize;
    for i in 0..buf.len() {
        if buf[i] == 0 {
            if i == start {
                break;
            }
            parts.push(String::from_utf16_lossy(&buf[start..i]));
            start = i + 1;
        }
    }
    match parts.len() {
        0 => Vec::new(),
        1 => vec![PathBuf::from(&parts[0])],
        _ => {
            let dir = PathBuf::from(&parts[0]);
            parts[1..].iter().map(|n| dir.join(n)).collect()
        }
    }
}

// ---------------------------------------------------------------- 目录选择

/// 弹出系统“选择文件夹”对话框；取消或失败返回 None。
unsafe fn pick_folder(hwnd: HWND) -> Option<PathBuf> {
    let title = wide("选择导出目录");
    let mut display = vec![0u16; 260];
    let mut bi: BROWSEINFOW = std::mem::zeroed();
    bi.hwndOwner = hwnd;
    bi.pszDisplayName = display.as_mut_ptr();
    bi.lpszTitle = title.as_ptr();
    bi.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_EDITBOX;
    let pidl = SHBrowseForFolderW(&bi);
    if pidl.is_null() {
        return None;
    }
    let mut path_buf = vec![0u16; 32768];
    let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr()) != 0;
    CoTaskMemFree(pidl as *const c_void);
    if !ok {
        return None;
    }
    let len = path_buf.iter().position(|&c| c == 0).unwrap_or(0);
    if len == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(&path_buf[..len]);
    Some(PathBuf::from(path))
}

// ---------------------------------------------------------------- 拖拽上传

/// 处理 WM_DROPFILES：取出文件并交给后台解码。
///
/// 拖拽是本程序对外的主要上传入口之一，必须真的能用：
/// 之前完全没有调用 `DragAcceptFiles`，窗口根本不接受拖放，
/// 鼠标指针会显示禁止标识。
/// 收到一批文件（来自拖放 / 文件对话框 / 命令行参数）后统一处理。
///
/// 三条入口共用这一段，保证「拖进来能识别、拖进来不闪退、失败有提示」。
unsafe fn on_files_received(hwnd: HWND, files: Vec<PathBuf>) {
    // 拖放结束：高亮关掉
    {
        let mut app = app().lock().unwrap();
        app.drag_over = false;
        if app.busy {
            return;
        }
    }

    if files.is_empty() {
        // 拖进来一个目录或非文件：明确告知，而不是毫无反应
        let mut app = app().lock().unwrap();
        app.say("拖入的内容里没有可用的文件（只接受文件，不接受文件夹）", false);
        InvalidateRect(hwnd, std::ptr::null(), 0);
        return;
    }

    {
        let mut app = app().lock().unwrap();
        app.busy = true;
        app.say("正在解码，请稍候…", true);
    }
    spawn_worker(hwnd, WM_APP_LOAD_DONE, move || merge_load(decode_paths(&files)));
    InvalidateRect(hwnd, std::ptr::null(), 0);
}

/// 处理 Ctrl+V：读取剪贴板里的图片并当作一帧导入。
unsafe fn on_paste(hwnd: HWND) {
    {
        let app = app().lock().unwrap();
        if app.busy {
            return;
        }
    }

    let img = match crate::clipboard::read_clipboard_image(hwnd) {
        Ok(i) => i,
        Err(e) => {
            let mut app = app().lock().unwrap();
            app.say(e.message(), false);
            InvalidateRect(hwnd, std::ptr::null(), 0);
            return;
        }
    };

    {
        let mut app = app().lock().unwrap();
        app.busy = true;
        app.say("正在处理粘贴的图片…", true);
    }
    spawn_worker(hwnd, WM_APP_LOAD_DONE, move || merge_load(paste_frames(img)));
}

/// 把剪贴板图片转成一次导入的结果（一张图 = 一帧）。
fn paste_frames(img: crate::clipboard::ClipImage) -> LoadOutcome {
    let (tw, th, thumb) = make_thumb(&img.rgba, img.width, img.height);
    let frames = vec![Frame {
        no: 1,
        delay_ms: 0,
        w: img.width,
        h: img.height,
        rgba: Arc::from(img.rgba),
        thumb,
        tw,
        th,
        sel: false,
    }];
    LoadOutcome {
        frames,
        file_bytes: 0,
        file_count: 1,
        duration_ms: 0,
        canvas_w: img.width,
        canvas_h: img.height,
        message: format!("已粘贴 1 张图片（{}×{}）", img.width, img.height),
        ok: true,
        errors: Vec::new(),
    }
}

// ---------------------------------------------------------------- 绘制

fn compute_layout(
    cw: i32,
    ch: i32,
    n_cards: usize,
    scroll: i32,
    combo_open: bool,
    dir_menu_open: bool,
    n_recent_dirs: usize,
) -> Layout {
    // 容器最大宽度 max-w-5xl (1024px) 居中，两侧留白随窗口宽度增加
    let pad = ((cw - MAX_CONTENT_W).max(48) / 2).max(24);
    let mut l = Layout::default();

    l.zone = RECT {
        left: pad,
        top: 28,
        right: cw - pad,
        bottom: 328,
    };

    let row1 = l.zone.bottom + 20;
    l.clear = RECT {
        left: cw - pad - 88,
        top: row1 - 2,
        right: cw - pad,
        bottom: row1 + 34,
    };

    let row2 = row1 + 48;
    let mut x = pad;
    let mut btn = |w: i32, _l: &mut Layout| {
        let r = RECT {
            left: x,
            top: row2,
            right: x + w,
            bottom: row2 + 40,
        };
        x += w + 12;
        r
    };
    l.select_all = btn(84, &mut l);
    l.select_none = btn(84, &mut l);
    l.combo = btn(188, &mut l);
    l.download = btn(188, &mut l);
    l.zip = btn(196, &mut l);

    l.grid = RECT {
        left: pad,
        top: row2 + 40 + 24,
        right: cw - pad,
        bottom: ch - 56,
    };

    // 左下角导出目录选择器：主框 + 上拉的历史路径面板
    let dir_left = pad + 106;
    let dir_top = ch - 44;
    let dir_bottom = ch - 12;
    l.dir_box = RECT {
        left: dir_left,
        top: dir_top,
        right: dir_left + DIR_BOX_W,
        bottom: dir_bottom,
    };
    l.dir_menu_open = dir_menu_open;
    if dir_menu_open {
        let rows = n_recent_dirs + 1;
        let panel_h = DIR_PANEL_PAD * 2
            + rows as i32 * DIR_ROW_H
            + (rows as i32 - 1).max(0) * DIR_ROW_GAP;
        let panel_bottom = dir_top - 8;
        let panel_top = (panel_bottom - panel_h).max(8);
        l.dir_panel = RECT {
            left: dir_left,
            top: panel_top,
            right: dir_left + DIR_BOX_W,
            bottom: panel_bottom,
        };
        let mut y = panel_top + DIR_PANEL_PAD;
        for _ in 0..n_recent_dirs {
            let row = RECT {
                left: l.dir_panel.left + 6,
                top: y,
                right: l.dir_panel.right - 6,
                bottom: y + DIR_ROW_H,
            };
            let del = RECT {
                left: row.right - 4 - DIR_DELETE_W,
                top: y + (DIR_ROW_H - DIR_DELETE_H) / 2,
                right: row.right - 4,
                bottom: y + (DIR_ROW_H + DIR_DELETE_H) / 2,
            };
            l.dir_rows.push(row);
            l.dir_deletes.push(del);
            y += DIR_ROW_H + DIR_ROW_GAP;
        }
        l.dir_pick = RECT {
            left: l.dir_panel.left + 6,
            top: y,
            right: l.dir_panel.right - 6,
            bottom: y + DIR_ROW_H,
        };
    }

    // 右侧纵向滚动条轨道（仅在内容溢出时绘制 / 可交互）
    const SB_W: i32 = 12;
    l.scrollbar = RECT {
        left: l.grid.right - SB_W,
        top: l.grid.top,
        right: l.grid.right,
        bottom: l.grid.bottom,
    };

    // 卡片可用宽度让出滚动条轨道
    let content_right = l.scrollbar.left - 8;
    let avail = (content_right - l.grid.left).max(CARD_W);
    let cols = ((avail + CARD_GAP) / (CARD_W + CARD_GAP)).max(1);
    l.cols = cols;
    l.card_count = n_cards;
    l.scroll = scroll;

    if combo_open {
        for i in 0..ExportFormat::ALL.len() {
            let top = l.combo.bottom + 8 + i as i32 * 38;
            l.combo_items.push(RECT {
                left: l.combo.left,
                top,
                right: l.combo.right,
                bottom: top + 34,
            });
        }
    }

    // 内容高度超出可视高度时才有滚动空间
    let rows = (n_cards as i32 + cols - 1) / cols;
    let content_h = (rows * (CARD_H + CARD_GAP) - CARD_GAP).max(0);
    let view_h = (l.grid.bottom - l.grid.top).max(0);
    l.scroll_max = (content_h - view_h).max(0);
    l.has_scroll = l.scroll_max > 0;

    if l.has_scroll {
        let track_h = (l.scrollbar.bottom - l.scrollbar.top).max(1);
        let ratio = view_h as f32 / content_h as f32;
        let thumb_h = ((track_h as f32) * ratio).clamp(24.0, track_h as f32) as i32;
        let max_track = (track_h - thumb_h).max(0);
        let frac = if l.scroll_max > 0 {
            scroll as f32 / l.scroll_max as f32
        } else {
            0.0
        };
        let ty = l.scrollbar.top + (max_track as f32 * frac) as i32;
        l.thumb = RECT {
            left: l.scrollbar.left + 2,
            top: ty,
            right: l.scrollbar.right - 2,
            bottom: ty + thumb_h,
        };
    } else {
        l.thumb = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
    }

    l
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let cw = rc.right;
    let ch = rc.bottom;

    let mut app = app().lock().unwrap();

    // 双缓冲：复用的内存 DC + 兼容位图，仅窗口尺寸变化时重建，
    // 避免每次重绘都分配/释放整窗大小的位图（1240×940 约 4.6MB）。
    let rebuilt_back = app.back.as_ref().map_or(true, |b| b.width() != cw || b.height() != ch);
    if rebuilt_back {
        app.back = gdi::BackBuffer::new(hdc, cw, ch);
    }
    let Some(mdc) = app.back.as_ref().map(|b| b.dc()) else {
        drop(app);
        EndPaint(hwnd, &ps);
        return;
    };
    // 后缓冲首帧 / 窗口尺寸变化 / 存在浮层、提示气泡或拖拽高亮时全量重绘；
    // 其余日常悬停 / 滚轮仅重绘失效矩形 ps.rcPaint，避免全窗反复重画。
    let dirty: RECT = if rebuilt_back
        || app.combo_open
        || app.bubble_view().is_some()
        || app.drag_over
    {
        rc
    } else {
        let pr = ps.rcPaint;
        RECT {
            left: pr.left.max(0).min(cw),
            top: pr.top.max(0).min(ch),
            right: pr.right.max(0).min(cw),
            bottom: pr.bottom.max(0).min(ch),
        }
    };

    // GDI+ 抗锯齿上下文：整帧绘制结束后自动释放
    let gfx_guard = GfxGuard::new(mdc);

    // 裁剪限制在 dirty 内：GDI 与 GDI+ 同步设置，保证局部重绘不触碰其他区域
    let saved_dc = SaveDC(mdc);
    IntersectClipRect(mdc, dirty.left, dirty.top, dirty.right, dirty.bottom);
    if let Some(g) = active_gfx() {
        GdipSetClipRectI(
            g,
            dirty.left,
            dirty.top,
            (dirty.right - dirty.left).max(0),
            (dirty.bottom - dirty.top).max(0),
            CombineModeReplace,
        );
    }
    // 铺 dirty 底色：FillRect 直接接受画刷句柄，不需要选入 DC
    if let Some(page) = cached_brush(C_PAGE) {
        FillRect(mdc, &dirty, page as HBRUSH);
    }

    {
        if app.f_title.is_null() {
            let face = wide("Microsoft YaHei UI");
            // 标题 font-semibold(600)，正文/说明 font-normal(400)，ClearType 抗锯齿
            app.f_title = CreateFontW(F_TITLE, 0, 0, 0, 600, 0, 0, 0, 134, 0, 0, 5, 0, face.as_ptr());
            app.f_body = CreateFontW(F_BODY, 0, 0, 0, 400, 0, 0, 0, 134, 0, 0, 5, 0, face.as_ptr());
            app.f_small = CreateFontW(F_SMALL, 0, 0, 0, 400, 0, 0, 0, 134, 0, 0, 5, 0, face.as_ptr());
        }

        let n = app.frames.len();
        app.scroll = app.scroll.min(
            compute_layout(cw, ch, n, 0, app.combo_open, app.dir_menu_open, app.recent_dirs.len())
                .scroll_max,
        );
        app.layout = compute_layout(
            cw,
            ch,
            n,
            app.scroll,
            app.combo_open,
            app.dir_menu_open,
            app.recent_dirs.len(),
        );
        let l = &app.layout;
        let frame_now = anim_now();
        let hv_of = |a: Action| app.hover_value_at(a, frame_now);
        let sc_of = |a: Action| app.press_scale_at(a, frame_now);
        // 判定控件（含阴影外扩 32px）是否与本次重绘区相交
        let near = |r: &RECT, pad: i32| -> bool {
            !(r.right + pad < dirty.left
                || r.left - pad > dirty.right
                || r.bottom + pad < dirty.top
                || r.top - pad > dirty.bottom)
        };

        let mut cur_clip = dirty;
        set_current_gdi_clip(&cur_clip);
        // ---- 上传区（白底圆角大卡片 + 柔和投影，悬停/拖入淡蓝高亮，active 缩放 0.98）
        if near(&l.zone, 32) {
        let zone_hv = if app.drag_over { 1.0 } else { hv_of(Action::Zone) };
        let zone_r = scale_rect(&l.zone, sc_of(Action::Zone));
        soft_shadow(mdc, &zone_r, R_ZONE, 0.9 + 0.4 * zone_hv, &cur_clip);
        round_fill(mdc, &zone_r, R_ZONE, mix_color(C_CARD, C_BLUE_BG, zone_hv * 0.7));
        round_stroke(
            mdc,
            &zone_r,
            R_ZONE,
            mix_color(C_BORDER, C_BLUE, zone_hv),
            1.2,
            true,
        );

        let center = zone_r.left + (zone_r.right - zone_r.left) / 2;
        // 圆形图标底衬随悬停微放大（group-hover:scale-105）
        let icon_cy = zone_r.top + 62;
        let icon_scale = 1.0 + 0.05 * zone_hv;
        let badge_r = (28.0 * icon_scale).round() as i32;
        let badge = RECT {
            left: center - badge_r,
            top: icon_cy - badge_r,
            right: center + badge_r,
            bottom: icon_cy + badge_r,
        };
        round_fill(mdc, &badge, badge_r, mix_color(C_PAGE, C_BLUE_BG, zone_hv.max(0.35)));
        upload_icon(mdc, center, icon_cy + 1, 34.0 * icon_scale, C_BLUE);

        let t1 = RECT {
            left: zone_r.left,
            top: zone_r.top + 108,
            right: zone_r.right,
            bottom: zone_r.top + 148,
        };
        // tracking-tight：紧缩字距并在绘制后恢复，避免污染 DC 状态
        let prev_extra = SetTextCharacterExtra(mdc, -1);
        text(mdc, app.f_title, "上传 WebP 动画文件", &t1, C_TITLE, true, true);
        SetTextCharacterExtra(mdc, prev_extra);

        // 第一行：正文常规字重 + “点击选择文件” Apple 蓝链接强调
        let line1_y = zone_r.top + 152;
        {
            let (pre, link) = ("拖拽文件到此处，或", "点击选择文件");
            let w_pre = text_width(mdc, app.f_small, pre);
            let w_link = text_width(mdc, app.f_small, link);
            let total = w_pre + w_link;
            let sx = center - total / 2;
            let r1 = RECT {
                left: sx,
                top: line1_y,
                right: sx + w_pre + 2,
                bottom: line1_y + 26,
            };
            text(mdc, app.f_small, pre, &r1, C_TEXT, false, true);
            let r2 = RECT {
                left: sx + w_pre,
                top: line1_y,
                right: sx + total + 4,
                bottom: line1_y + 26,
            };
            let link_color = if app.hover_action == Action::Zone {
                C_BLUE_HOVER
            } else {
                C_BLUE
            };
            text(mdc, app.f_small, link, &r2, link_color, false, true);
        }
        for (i, s) in ["支持动态 WebP（ANIM），最大 50MB", "支持批量上传"].iter().enumerate() {
            let lr = RECT {
                left: zone_r.left,
                top: zone_r.top + 184 + i as i32 * 26,
                right: zone_r.right,
                bottom: zone_r.top + 209 + i as i32 * 26,
            };
            text(mdc, app.f_small, s, &lr, C_MUTED, true, true);
        }

        // 带键帽的第四行：也可直接 [Ctrl+V] 粘贴图片
        let y = zone_r.top + 184 + 2 * 26 + 2;
        let a = "也可直接";
        let key = "Ctrl+V";
        let b = "粘贴图片";
        let wa = text_width(mdc, app.f_small, a);
        let wk = text_width(mdc, app.f_small, key);
        let wb = text_width(mdc, app.f_small, b);
        let kbox = wk + 16;
        let total = wa + 8 + kbox + 8 + wb;
        let mut x = center - total / 2;
        let ar = RECT {
            left: x,
            top: y,
            right: x + wa + 4,
            bottom: y + 26,
        };
        text(mdc, app.f_small, a, &ar, C_MUTED, false, true);
        x += wa + 8;
        let kr = RECT {
            left: x,
            top: y + 2,
            right: x + kbox,
            bottom: y + 25,
        };
        round_fill(mdc, &kr, R_PILL, C_PILL);
        text(mdc, app.f_small, key, &kr, C_TEXT, true, true);
        x += kbox + 8;
        let br = RECT {
            left: x,
            top: y,
            right: x + wb + 4,
            bottom: y + 26,
        };
        text(mdc, app.f_small, b, &br, C_MUTED, false, true);
        }

        // ---- 信息行（轻量无底色，数值深色 + 单位次要色，间距舒展）
        let row1_top = l.zone.bottom + 20;
        let info_rect = RECT { left: l.grid.left, top: row1_top, right: l.clear.left - 16, bottom: row1_top + 34 };
        if near(&info_rect, 8) {
            let dims = if app.canvas_w == 0 {
                "—".to_string()
            } else {
                format!("{} × {}", app.canvas_w, app.canvas_h)
            };
            let pills = [
                (dims, ""),
                (n.to_string(), " 帧"),
                (format!("{:.2}", app.duration_ms as f64 / 1000.0), " s"),
                (fmt_size(app.file_bytes), ""),
            ];
            let mut px = l.grid.left;
            for (val, label) in &pills {
                let wv = text_width(mdc, app.f_small, val);
                let wl = text_width(mdc, app.f_small, label);
                let vr = RECT {
                    left: px,
                    top: row1_top,
                    right: px + wv + 4,
                    bottom: row1_top + 32,
                };
                text(mdc, app.f_small, val, &vr, C_TEXT, false, true);
                if !label.is_empty() {
                    let lr = RECT {
                        left: px + wv + 1,
                        top: row1_top,
                        right: px + wv + wl + 6,
                        bottom: row1_top + 32,
                    };
                    text(mdc, app.f_small, label, &lr, C_MUTED, false, true);
                }
                px += wv + wl + 30;
            }
        }

        // ---- 次级白胶囊按钮（圆角胶囊 + 整片悬停加深 + active:scale 0.96）
        if near(&l.clear, 32) {
            button(mdc, app.f_body, &l.clear, "清空", false, hv_of(Action::Clear), sc_of(Action::Clear), &cur_clip);
        }
        if near(&l.select_all, 32) {
            button(mdc, app.f_body, &l.select_all, "全选", false, hv_of(Action::SelectAll), sc_of(Action::SelectAll), &cur_clip);
        }
        if near(&l.select_none, 32) {
            button(mdc, app.f_body, &l.select_none, "取消", false, hv_of(Action::SelectNone), sc_of(Action::SelectNone), &cur_clip);
        }

        // 导出格式下拉
        if near(&l.combo, 32) {
            let combo_hv = hv_of(Action::Combo);
            let cr_box = scale_rect(&l.combo, sc_of(Action::Combo));
            soft_shadow(mdc, &cr_box, R_BTN, 0.45, &cur_clip);
            round_fill(mdc, &cr_box, R_BTN, mix_color(C_CARD, C_CARD_HOVER, combo_hv));
            if app.combo_open {
                round_stroke(mdc, &cr_box, R_BTN, C_BLUE, 1.2, false);
            }
            let mut cr = cr_box;
            cr.left += 22;
            cr.right -= 34;
            text(mdc, app.f_body, app.fmt.label(), &cr, C_TEXT, false, true);
            let acx = cr_box.right - 22;
            let acy = (cr_box.top + cr_box.bottom) / 2;
            let combo_chev = if app.combo_open {
                C_BLUE
            } else {
                mix_color(C_MUTED, C_BLUE, combo_hv)
            };
            chevron(mdc, acx, acy, 4, combo_chev, app.combo_open);
        }

        let dl_label = if app.selected_count == 0 {
            "下载选中".to_string()
        } else {
            format!("下载选中 ({})", app.selected_count)
        };
        if near(&l.download, 32) {
            button(
                mdc,
                app.f_body,
                &l.download,
                &dl_label,
                true,
                hv_of(Action::Download),
                sc_of(Action::Download),
                &cur_clip,
            );
        }
        if near(&l.zip, 32) {
            button(
                mdc,
                app.f_body,
                &l.zip,
                "打包全部为 ZIP",
                false,
                hv_of(Action::Zip),
                sc_of(Action::Zip),
                &cur_clip,
            );
        }

        // ---- 帧网格（整块裁剪到网格区域内，滚动时卡片不会溢出到上传区/工具条）
        let grid_saved_dc = SaveDC(mdc);
        let mut g_state: u32 = 0;
        let has_g_state = if let Some(g) = active_gfx() {
            GdipSaveGraphics(g, &mut g_state) == 0
        } else {
            false
        };
        if near(&l.grid, 0) {
        cur_clip = intersect_rects(&dirty, &l.grid);
        set_current_gdi_clip(&cur_clip);
        IntersectClipRect(mdc, l.grid.left, l.grid.top, l.grid.right, l.grid.bottom);
        if let Some(g) = active_gfx() {
            GdipSetClipRectI(
                g,
                l.grid.left,
                l.grid.top,
                l.grid.right - l.grid.left,
                l.grid.bottom - l.grid.top,
                CombineModeIntersect,
            );
        }

        if n == 0 {
            let mut r = l.grid;
            r.top += 56;
            picture_icon(mdc, (l.grid.left + l.grid.right) / 2, r.top + 32, 68, C_BORDER);
            let mut t = r;
            t.top += 88;
            t.bottom = t.top + 32;
            text(
                mdc,
                app.f_body,
                "上传 WebP 动画后，帧将显示在这里",
                &t,
                C_MUTED,
                true,
                true,
            );
            let mut s = r;
            s.top += 116;
            s.bottom = s.top + 24;
            text(
                mdc,
                app.f_small,
                "支持批量提取、单帧下载、打包导出",
                &s,
                C_MUTED,
                true,
                true,
            );
        }

        for i in l.visible_cards() {
            let card = l.card_rect(i);
            if card.bottom < l.grid.top || card.top > l.grid.bottom {
                continue;
            }
            if !near(&card, 32) {
                continue;
            }
            let f = &app.frames[i];
            let sel = f.sel;
            let card_hv = hv_of(Action::Card(i));
            let card = scale_rect(&card, sc_of(Action::Card(i)));
            let card = &card;

            // 卡片：白底 rounded-2xl + 轻阴影，选中用 1.5px Apple 蓝细环提示
            soft_shadow(mdc, card, R_CARD, 0.85 + 0.55 * card_hv, &cur_clip);
            round_fill(mdc, card, R_CARD, C_CARD);
            if sel {
                round_stroke(mdc, card, R_CARD, C_BLUE, 1.5, false);
            }

            let thumb_area = RECT {
                left: card.left + 8,
                top: card.top + 10,
                right: card.right - 8,
                bottom: card.bottom - 52,
            };
            // 缩略图透明区已铺白底，直接融于白卡留白，不另加灰底块

            // group-hover:scale-105：缩略图在圆角内衬内平滑放大 5%
            let z = 1.0 + 0.05 * card_hv;
            let dw = ((f.tw as f32) * z).round() as i32;
            let dh = ((f.th as f32) * z).round() as i32;
            let ix = (thumb_area.left + thumb_area.right - dw) / 2;
            let iy = (thumb_area.top + thumb_area.bottom - dh) / 2;
            let thumb_clip = intersect_rects(&intersect_rects(&thumb_area, &l.grid), &dirty);
            draw_bitmap(mdc, &thumb_clip, ix, iy, dw, dh, f.tw, f.th, &f.thumb);

            // 勾选框：右上角圆角小方块（选中 Apple 蓝实心 + 白对勾）
            let cb = RECT {
                left: card.right - 50,
                top: card.top + 20,
                right: card.right - 20,
                bottom: card.top + 50,
            };
            if sel {
                round_fill(mdc, &cb, 9, mix_color(C_BLUE, C_BLUE_HOVER, card_hv));
                draw_check(mdc, &cb, C_CARD, 2.2);
            } else {
                round_fill(mdc, &cb, 9, mix_color(C_CARD, C_BLUE_BG, card_hv));
                round_stroke(mdc, &cb, 9, mix_color(C_BORDER, C_BLUE, card_hv), 1.0, false);
            }

            // 底栏：靠留白分层，序号深色、时长次要灰
            let mut fr = *card;
            fr.top = card.bottom - 44;
            fr.bottom = card.bottom - 10;
            fr.left += 20;
            fr.right -= 20;
            let mut idx = fr;
            idx.right = fr.left + 72;
            text(mdc, app.f_small, &format!("#{}", f.no), &idx, C_TEXT, false, true);
            let mut dur = fr;
            let dur_s = format!("{}ms", f.delay_ms);
            let dur_w = text_width(mdc, app.f_small, &dur_s);
            dur.left = fr.right - dur_w;
            dur.right = fr.right + 2;
            text(
                mdc,
                app.f_small,
                &dur_s,
                &dur,
                C_MUTED,
                false,
                true,
            );
        }

        }
        cur_clip = dirty;
        set_current_gdi_clip(&cur_clip);
        // 恢复网格绘制前的裁剪与状态（保留外层 dirty 裁剪）
        RestoreDC(mdc, grid_saved_dc);
        if has_g_state {
            if let Some(g) = active_gfx() { GdipRestoreGraphics(g, g_state); }
        }

        // ---- 右侧纵向滚动条（仅内容溢出时显示）
        if l.has_scroll && near(&l.scrollbar, 12) {
            round_fill(mdc, &l.scrollbar, 6, C_LINE);
            let thumb_active = app.drag_scroll || app.hover_thumb;
            let thumb_color = mix_color(C_BORDER, C_MUTED, if thumb_active { 1.0 } else { 0.0 });
            round_fill(mdc, &l.thumb, 6, thumb_color);
        }

        // ---- 导出格式下拉列表（白底 rounded-2xl 浮层 + 轻阴影）
        if app.combo_open && !l.combo_items.is_empty() {
            let panel = RECT {
                left: l.combo.left - 4,
                top: l.combo_items[0].top - 6,
                right: l.combo.right + 4,
                bottom: l.combo_items[l.combo_items.len() - 1].bottom + 6,
            };
            soft_shadow(mdc, &panel, 14, 1.2, &cur_clip);
            round_fill(mdc, &panel, 14, C_CARD);

            for (i, r) in l.combo_items.iter().enumerate() {
                let picked = app.fmt == ExportFormat::ALL[i];
                let item_hv = hv_of(Action::ComboPick(i));
                let bg_t = if picked { 1.0 } else { item_hv };
                if bg_t > 0.01 {
                    round_fill(mdc, r, 10, mix_color(C_CARD, C_BLUE_BG, bg_t * 0.8));
                }
                let mut tr = *r;
                tr.left += 16;
                text(
                    mdc,
                    app.f_small,
                    ExportFormat::ALL[i].label(),
                    &tr,
                    if picked {
                        C_BLUE
                    } else {
                        C_TEXT
                    },
                    false,
                    true,
                );
                if picked {
                    let mut cr = *r;
                    cr.left = cr.right - 34;
                    cr.right -= 10;
                    draw_check(mdc, &cr, C_BLUE, 1.8);
                }
            }
        }

        // ---- 左下角导出目录选择器（可自选 / 历史下拉 / 悬停显示完整路径）
        let dir_box = l.dir_box;
        let label_rect = RECT {
            left: l.grid.left,
            top: dir_box.top,
            right: dir_box.left - 8,
            bottom: dir_box.bottom,
        };
        if near(&dir_box, 40) || near(&label_rect, 4) {
        let dir_scaled = scale_rect(&dir_box, sc_of(Action::DirBox));
        text(mdc, app.f_small, "导出目录：", &label_rect, C_MUTED, false, true);

        let box_hv = if app.dir_menu_open { 1.0 } else { hv_of(Action::DirBox) };
        soft_shadow(mdc, &dir_scaled, R_BTN, 0.45, &cur_clip);
        round_fill(mdc, &dir_scaled, R_BTN, mix_color(C_CARD, C_CARD_HOVER, box_hv));
        let out_text = app.out_dir.display().to_string();
        let out_shown = ellipsize_path(mdc, app.f_small, &out_text, DIR_PATH_W);
        let path_rect = RECT {
            left: dir_scaled.left + 18,
            top: dir_scaled.top,
            right: dir_scaled.left + 10 + DIR_PATH_W,
            bottom: dir_scaled.bottom,
        };
        text(mdc, app.f_small, &out_shown, &path_rect, C_TEXT, false, true);
        let chev_color = mix_color(C_MUTED, C_BLUE, box_hv);
        chevron(
            mdc,
            dir_scaled.right - 22,
            (dir_scaled.top + dir_scaled.bottom) / 2,
            4,
            chev_color,
            app.dir_menu_open,
        );
        }

        // 目录下拉面板：展开/收起动画（底部锚定高度揭示，内容保持原尺寸不压缩，裁剪到当前面板高度）
        let menu_t = app.dir_menu_progress_at(frame_now);
        if menu_t > 0.0 {
            let pl = compute_layout(
                cw,
                ch,
                n,
                app.scroll,
                app.combo_open,
                true,
                app.recent_dirs.len(),
            );
            let panel_final = pl.dir_panel;
            if near(&panel_final, 40) {
                let full_h = (panel_final.bottom - panel_final.top).max(0);
                let cur_h = (full_h as f32 * menu_t.clamp(0.0, 1.0)).round() as i32;
                let cur_panel = RECT {
                    left: panel_final.left,
                    top: panel_final.bottom - cur_h,
                    right: panel_final.right,
                    bottom: panel_final.bottom,
                };
                if cur_h > 0 {
                    soft_shadow(mdc, &cur_panel, 14, 1.2, &cur_clip);
                    round_fill(mdc, &cur_panel, 14, C_CARD);

                    let clip_r = intersect_rects(&cur_panel, &cur_clip);
                    let panel_dc_saved = SaveDC(mdc);
                    let mut pg_state: u32 = 0;
                    let has_pg = if let Some(g) = active_gfx() {
                        GdipSaveGraphics(g, &mut pg_state) == 0
                    } else {
                        false
                    };
                    IntersectClipRect(mdc, clip_r.left, clip_r.top, clip_r.right.max(clip_r.left), clip_r.bottom.max(clip_r.top));
                    if let Some(g) = active_gfx() {
                        GdipSetClipRectI(
                            g,
                            clip_r.left,
                            clip_r.top,
                            (clip_r.right - clip_r.left).max(0),
                            (clip_r.bottom - clip_r.top).max(0),
                            CombineModeIntersect,
                        );
                    }
                    let outer_clip = cur_clip;
                    cur_clip = clip_r;
                    set_current_gdi_clip(&cur_clip);

                    for i in 0..pl.dir_rows.len() {
                        let row = pl.dir_rows[i];
                        let item_hv = hv_of(Action::DirPick(i));
                        let del_hover = app.hover_dir_delete == Some(i);
                        if item_hv > 0.01 || del_hover {
                            round_fill(mdc, &row, 10, mix_color(C_CARD, C_BLUE_BG, item_hv.max(0.6 * if del_hover { 1.0 } else { 0.0 })));
                        }
                        let full = app
                            .recent_dirs
                            .get(i)
                            .map(|p| p.display().to_string())
                            .unwrap_or_default();
                        let shown = ellipsize_path(mdc, app.f_small, &full, DIR_PATH_W);
                        let tr = RECT {
                            left: row.left + 14,
                            top: row.top,
                            right: row.left + 8 + DIR_PATH_W,
                            bottom: row.bottom,
                        };
                        text(
                            mdc,
                            app.f_small,
                            &shown,
                            &tr,
                            mix_color(C_TEXT, C_BLUE, item_hv),
                            false,
                            true,
                        );
                        let d = pl.dir_deletes[i];
                        round_fill(mdc, &d, R_PILL, if del_hover { C_RED } else { C_PILL });
                        draw_cross(mdc, &d, if del_hover { C_CARD } else { C_MUTED }, 1.6);
                    }

                    let pick_hv = hv_of(Action::DirBrowse);
                    if pick_hv > 0.01 {
                        round_fill(mdc, &pl.dir_pick, 10, mix_color(C_CARD, C_BLUE_BG, pick_hv));
                    }
                    let mut pick_r = pl.dir_pick;
                    pick_r.left += 14;
                    text(
                        mdc,
                        app.f_small,
                        "选择文件夹…",
                        &pick_r,
                        mix_color(C_TEXT, C_BLUE, pick_hv),
                        false,
                        true,
                    );

                    cur_clip = outer_clip;
                    set_current_gdi_clip(&cur_clip);
                    if has_pg {
                        if let Some(g) = active_gfx() {
                            GdipRestoreGraphics(g, pg_state);
                        }
                    }
                    if panel_dc_saved != 0 {
                        RestoreDC(mdc, panel_dc_saved);
                    }
                }
            }
        }

        // 悬停路径时在气泡里显示完整路径（悬停删除按钮时不显示）
        let tip: Option<String> = if app.hover_dir_delete.is_some() {
            None
        } else if let Some(i) = app.hover_dir_item {
            app.recent_dirs.get(i).map(|p| p.display().to_string())
        } else if app.hover_dir_box {
            Some(app.out_dir.display().to_string())
        } else {
            None
        };
        if let Some(full) = tip {
            let max_w = (cw - 32).max(160);
            let tw = (text_width(mdc, app.f_small, &full) + 24).min(max_w);
            let anchor_top = if app.dir_menu_open {
                l.dir_panel.top
            } else {
                l.dir_box.top
            };
            let ty = (anchor_top - 34).max(8);
            let tx = l.dir_box.left.clamp(8, (cw - tw - 8).max(8));
            let tip_rect = RECT {
                left: tx,
                top: ty,
                right: tx + tw,
                bottom: ty + 28,
            };
            if near(&tip_rect, 26) {
                soft_shadow(mdc, &tip_rect, R_PILL, 0.6, &cur_clip);
                round_fill(mdc, &tip_rect, R_PILL, C_DARK);
                let mut tr = tip_rect;
                tr.left += 14;
                tr.right -= 14;
                text(mdc, app.f_small, &full, &tr, C_CARD, false, true);
            }
        }

        // ---- 气泡提示
        if let Some((msg, ok)) = app.bubble_view() {
            let msg = msg.to_string();
            let tw = text_width(mdc, app.f_body, &msg) + 52;
            let bx = (cw - tw) / 2;
            let br = RECT {
                left: bx,
                top: 22,
                right: bx + tw,
                bottom: 66,
            };
            soft_shadow(mdc, &br, R_PILL, 0.8, &cur_clip);
            round_fill(mdc, &br, R_PILL, if ok { C_DARK } else { C_RED });
            let gp = RECT {
                left: br.left + 18,
                top: br.top + 9,
                right: br.left + 40,
                bottom: br.bottom - 9,
            };
            if ok {
                draw_check(mdc, &gp, C_CARD, 2.3);
            } else {
                draw_cross(mdc, &gp, C_CARD, 2.1);
            }
            let mut tr = br;
            tr.left += 44;
            text(mdc, app.f_body, &msg, &tr, C_CARD, false, true);
        }
    }

    RestoreDC(mdc, saved_dc);
    drop(gfx_guard);
    if dirty.right > dirty.left && dirty.bottom > dirty.top {
        // mdc 在整个 dirty 外接矩形上被重画；上屏也必须覆盖同一矩形（不受 BeginPaint 非矩形更新区空洞裁剪），
        // 否则外接矩形内未上屏的像素会与屏幕产生永久分叉（矩形残块/补丁）。
        let scr_saved = SaveDC(hdc);
        if scr_saved != 0 {
            ExtSelectClipRgn(hdc, std::ptr::null_mut(), RGN_COPY);
        }
        BitBlt(
            hdc,
            dirty.left,
            dirty.top,
            dirty.right - dirty.left,
            dirty.bottom - dirty.top,
            mdc,
            dirty.left,
            dirty.top,
            SRCCOPY,
        );
        if scr_saved != 0 {
            RestoreDC(hdc, scr_saved);
        }
    }
    drop(app);
    EndPaint(hwnd, &ps);
}


/// 简笔「图片」图标：圆角外框 + 太阳 + 山（GDI+ 抗锯齿矢量绘制）。
unsafe fn picture_icon(hdc: HDC, cx: i32, cy: i32, size: i32, color: u32) {
    let Some(g) = active_gfx() else {
        return;
    };
    let half_w = size / 2;
    let half_h = size * 3 / 8;
    let frame = RECT {
        left: cx - half_w,
        top: cy - half_h,
        right: cx + half_w,
        bottom: cy + half_h,
    };
    round_stroke(hdc, &frame, 10, color, 2.4, false);

    // 太阳
    let sx = frame.left + size / 4;
    let sy = frame.top + size / 4;
    let sr = (size / 9).max(2);
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    if GdipCreateSolidFill(to_argb(color, 255), &mut brush) == 0 {
        GdipFillEllipseI(g, brush as *mut GpBrush, sx - sr, sy - sr, sr * 2, sr * 2);
        GdipDeleteBrush(brush as *mut GpBrush);
    }

    // 山
    let up = frame.bottom - (size / 12).max(4);
    let p1 = ((frame.left + size / 10) as f32, up as f32);
    let p2 = ((cx - size / 12) as f32, (up - size / 2 + size / 10) as f32);
    let p3 = ((frame.right - size / 10) as f32, up as f32);
    let mut path: *mut GpPath = std::ptr::null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path) == 0 {
        GdipAddPathLine(path, p1.0, p1.1, p2.0, p2.1);
        GdipAddPathLine(path, p2.0, p2.1, p3.0, p3.1);
        GdipAddPathLine(path, p3.0, p3.1, p1.0, p1.1);
        GdipClosePathFigure(path);
        let mut brush: *mut GpSolidFill = std::ptr::null_mut();
        if GdipCreateSolidFill(to_argb(color, 255), &mut brush) == 0 {
            GdipFillPath(g, brush as *mut GpBrush, path);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
        GdipDeletePath(path);
    }
}

/// Apple 胶囊按钮：主按钮 #0071e3（悬停 #0077ed）白字；次级白胶囊浅阴影，悬停整片加深。
/// hover 为 0..=1 过渡强度，press 为中心缩放系数（active:scale）。
unsafe fn button(
    hdc: HDC,
    font: *mut c_void,
    r: &RECT,
    label: &str,
    primary: bool,
    hover: f32,
    press: f32,
    clip: &RECT,
) {
    let h = hover.clamp(0.0, 1.0);
    let r = &scale_rect(r, press);
    if primary {
        soft_shadow(hdc, r, R_BTN, 0.7 + 0.3 * h, clip);
        round_fill(hdc, r, R_BTN, mix_color(C_BLUE, C_BLUE_HOVER, h));
        text(hdc, font, label, r, C_CARD, true, true);
    } else {
        soft_shadow(hdc, r, R_BTN, 0.45, clip);
        round_fill(hdc, r, R_BTN, mix_color(C_CARD, C_CARD_HOVER, h));
        text(hdc, font, label, r, C_TEXT, true, true);
    }
}

fn fmt_size(b: u64) -> String {
    if b >= 1024 * 1024 {
        format!("{:.1} MB", b as f64 / 1048576.0)
    } else {
        format!("{:.1} KB", b as f64 / 1024.0)
    }
}

// ---------------------------------------------------------------- 输入

fn hit_action(l: &Layout, x: i32, y: i32) -> Action {
    if l.dir_menu_open {
        for (i, d) in l.dir_deletes.iter().enumerate() {
            if hit(d, x, y) {
                return Action::DirDelete(i);
            }
        }
        for (i, r) in l.dir_rows.iter().enumerate() {
            if hit(r, x, y) {
                return Action::DirPick(i);
            }
        }
        if hit(&l.dir_pick, x, y) {
            return Action::DirBrowse;
        }
        if hit(&l.dir_panel, x, y) {
            return Action::None;
        }
    }
    if hit(&l.dir_box, x, y) {
        return Action::DirBox;
    }
    if !l.combo_items.is_empty() {
        for (i, r) in l.combo_items.iter().enumerate() {
            if hit(r, x, y) {
                return Action::ComboPick(i);
            }
        }
    }
    if hit(&l.zone, x, y) {
        return Action::Zone;
    }
    if hit(&l.clear, x, y) {
        return Action::Clear;
    }
    if hit(&l.select_all, x, y) {
        return Action::SelectAll;
    }
    if hit(&l.select_none, x, y) {
        return Action::SelectNone;
    }
    if hit(&l.combo, x, y) {
        return Action::Combo;
    }
    if hit(&l.download, x, y) {
        return Action::Download;
    }
    if hit(&l.zip, x, y) {
        return Action::Zip;
    }
    if let Some(i) = l.card_index_at(x, y) {
        return Action::Card(i);
    }
    Action::None
}

/// 控件动画（颜色渐变 / 按压缩放）可能影响的包围矩形（未外扩阴影余量）。
fn rect_for_action(l: &Layout, a: Action) -> Option<RECT> {
    match a {
        Action::None => None,
        Action::Zone => Some(l.zone),
        Action::Clear => Some(l.clear),
        Action::SelectAll => Some(l.select_all),
        Action::SelectNone => Some(l.select_none),
        Action::Combo => Some(l.combo),
        Action::Download => Some(l.download),
        Action::Zip => Some(l.zip),
        Action::Card(i) if i < l.card_count => Some(l.card_rect(i)),
        Action::ComboPick(i) => l.combo_items.get(i).copied(),
        Action::DirBox => Some(l.dir_box),
        Action::DirPick(i) => l.dir_rows.get(i).copied(),
        Action::DirDelete(i) => l.dir_deletes.get(i).copied(),
        Action::DirBrowse => Some(l.dir_pick),
        Action::Card(_) => None,
    }
}

/// 仅让指定控件的局部区域失效重绘（外扩 34px 覆盖阴影外扩与缩放余量），避免悬停动画全屏重绘。
unsafe fn invalidate_actions(hwnd: HWND, l: &Layout, actions: &[Action]) {
    let mut union: Option<RECT> = None;
    for &a in actions {
        if let Some(r) = rect_for_action(l, a) {
            let padded = RECT {
                left: r.left - 34,
                top: r.top - 34,
                right: r.right + 34,
                bottom: r.bottom + 34,
            };
            union = Some(match union {
                None => padded,
                Some(u) => RECT {
                    left: u.left.min(padded.left),
                    top: u.top.min(padded.top),
                    right: u.right.max(padded.right),
                    bottom: u.bottom.max(padded.bottom),
                },
            });
        }
    }
    match union {
        Some(u) => {
            InvalidateRect(hwnd, &u, 0);
        }
        None => {} // 无目标动作时不触发全屏失效
    }
}

/// 计算指定开合状态下应显示的目录路径 tooltip 矩形（与 paint 内公式一致，用于局部精确失效）。
fn dir_tip_rect_for(app: &App, cw: i32, ch: i32, menu_open: bool, cur_layout: &Layout) -> Option<RECT> {
    let full = if app.hover_dir_delete.is_some() {
        return None;
    } else if let Some(i) = app.hover_dir_item {
        app.recent_dirs.get(i).map(|p| p.display().to_string())
    } else if app.hover_dir_box {
        Some(app.out_dir.display().to_string())
    } else {
        None
    }?;
    let mdc = app.back.as_ref().map(|b| b.dc())?;
    if app.f_small.is_null() {
        return None;
    }
    let max_w = (cw - 32).max(160);
    let tw = (text_width(mdc, app.f_small, &full) + 24).min(max_w);
    let anchor_top = if menu_open {
        compute_layout(cw, ch, app.frames.len(), app.scroll, app.combo_open, true, app.recent_dirs.len()).dir_panel.top
    } else {
        cur_layout.dir_box.top
    };
    let ty = (anchor_top - 34).max(8);
    let tx = cur_layout.dir_box.left.clamp(8, (cw - tw - 8).max(8));
    Some(RECT { left: tx, top: ty, right: tx + tw, bottom: ty + 28 })
}

/// 目录选择器 + 下拉面板（最大可能高度）+ 气泡提示（新旧锚点）的局部失效外接矩形（非全窗）。
fn dir_ui_dirty_rect(app: &App, cw: i32, ch: i32) -> RECT {
    let pl = compute_layout(
        cw,
        ch,
        app.frames.len(),
        app.scroll,
        false,
        true,
        MAX_RECENT_DIRS,
    );
    let mut r = RECT {
        left: (pl.dir_box.left - 140).max(0),
        top: (pl.dir_panel.top - 64).max(0),
        right: (pl.dir_box.right + 36).min(cw),
        bottom: (pl.dir_box.bottom + 34).min(ch),
    };
    if app.hover_dir_box || app.hover_dir_item.is_some() {
        if let Some(b) = app.back.as_ref() {
            if !app.f_small.is_null() {
                let mdc = b.dc();
                let mut tw_max = text_width(mdc, app.f_small, &app.out_dir.display().to_string());
                for p in &app.recent_dirs {
                    tw_max = tw_max.max(text_width(mdc, app.f_small, &p.display().to_string()));
                }
                let max_w = (cw - 32).max(160);
                let tw = (tw_max + 24).min(max_w);
                let t_left = ((cw - tw - 8).max(8).min(pl.dir_box.left)) - 26;
                let t_right = pl.dir_box.left + tw + 26;
                r.left = r.left.min(t_left.max(0));
                r.right = r.right.max(t_right.min(cw));
            }
        }
    }
    r
}

unsafe fn client_size(hwnd: HWND) -> (i32, i32) {
    let mut r: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut r);
    (r.right, r.bottom)
}

/// 点击滚动条：命中滑块进入拖拽；命中轨道上/下空白按一页翻页。返回是否已消费该点击。
unsafe fn on_scrollbar_down(hwnd: HWND, x: i32, y: i32) -> bool {
    let (cw, ch) = client_size(hwnd);
    let mut app = app().lock().unwrap();
    let l = compute_layout(
        cw,
        ch,
        app.frames.len(),
        app.scroll,
        app.combo_open,
        app.dir_menu_open,
        app.recent_dirs.len(),
    );
    if !l.has_scroll || !hit(&l.scrollbar, x, y) {
        return false;
    }
    if hit(&l.thumb, x, y) {
        app.drag_scroll = true;
        app.drag_start_y = y;
        app.drag_start_scroll = app.scroll;
        SetCapture(hwnd);
    } else {
        let view_h = l.grid.bottom - l.grid.top;
        let next = if y < l.thumb.top {
            app.scroll - view_h
        } else {
            app.scroll + view_h
        };
        app.scroll = next.clamp(0, l.scroll_max);
    }
    InvalidateRect(hwnd, std::ptr::null(), 0);
    true
}

unsafe fn on_click(hwnd: HWND, x: i32, y: i32) {
    let action;
    {
        let mut app = app().lock().unwrap();
        // 后台任务进行中：忽略一切点击，防止重复进入
        if app.busy {
            return;
        }
        action = hit_action(&app.layout, x, y);

        if app.combo_open && !matches!(action, Action::ComboPick(_) | Action::Combo) {
            app.combo_open = false;
        }
        if app.dir_menu_open
            && !matches!(
                action,
                Action::DirPick(_) | Action::DirDelete(_) | Action::DirBrowse | Action::DirBox
            )
        {
            app.set_dir_menu(false);
        }

        match action {
            Action::Zone => {}
            Action::Card(i) => {
                let now = if let Some(f) = app.frames.get_mut(i) {
                    f.sel = !f.sel;
                    Some(f.sel)
                } else {
                    None
                };
                if let Some(sel) = now {
                    if sel {
                        app.selected_count += 1;
                    } else {
                        app.selected_count = app.selected_count.saturating_sub(1);
                    }
                }
            }
            Action::Clear => app.reset(),
            Action::SelectAll => {
                app.frames.iter_mut().for_each(|f| f.sel = true);
                app.selected_count = app.frames.len();
            }
            Action::SelectNone => {
                app.frames.iter_mut().for_each(|f| f.sel = false);
                app.selected_count = 0;
            }
            Action::Combo => {
                app.combo_open = !app.combo_open;
                app.set_dir_menu(false);
            }
            Action::ComboPick(i) => {
                app.fmt = ExportFormat::ALL[i];
                app.combo_open = false;
            }
            Action::DirBox => {
                let next = !app.dir_menu_open;
                app.set_dir_menu(next);
                app.combo_open = false;
            }
            Action::DirPick(i) => {
                if let Some(dir) = app.recent_dirs.get(i).cloned() {
                    app.remember_dir(dir);
                }
                app.set_dir_menu(false);
            }
            Action::DirDelete(i) => {
                if i < app.recent_dirs.len() {
                    app.recent_dirs.remove(i);
                    save_prefs(&app.out_dir, &app.recent_dirs);
                }
                // 下拉保持打开，方便继续管理；悬停状态清零以免索引失效
                app.hover_dir_item = None;
                app.hover_dir_delete = None;
                app.hover_dir_pick = false;
            }
            Action::DirBrowse => {
                app.set_dir_menu(false);
            }
            Action::Download => {
                app.busy = true;
                app.say("正在导出，请稍候…", true);
            }
            Action::Zip => {
                app.busy = true;
                app.say("正在打包，请稍候…", true);
            }
            Action::None => {}
        }
    }

    match action {
        Action::Zone => {
            // 文件对话框必须在 UI 线程弹出，解码再交给后台线程
            let files = pick_files(hwnd);
            if !files.is_empty() {
                on_files_received(hwnd, files);
            }
        }
        Action::DirBrowse => {
            // 目录选择对话框也必须在 UI 线程弹出
            if let Some(dir) = pick_folder(hwnd) {
                let mut app = app().lock().unwrap();
                app.remember_dir(dir);
                app.set_dir_menu(false);
            }
        }
        Action::Download => {
            spawn_worker(hwnd, WM_APP_EXPORT_DONE, || do_export(true));
        }
        Action::Zip => {
            spawn_worker(hwnd, WM_APP_EXPORT_DONE, || do_export(false));
        }
        _ => {}
    }

    {
        let mut app = app().lock().unwrap();
        let (cw, ch) = client_size(hwnd);
        let l = compute_layout(
            cw,
            ch,
            app.frames.len(),
            app.scroll,
            app.combo_open,
            app.dir_menu_open,
            app.recent_dirs.len(),
        );
        app.layout = l.clone();
        let need_dir_local = matches!(
            action,
            Action::DirBox | Action::DirPick(_) | Action::DirDelete(_) | Action::Combo | Action::ComboPick(_)
        ) || app.dir_anim_active
            || app.dir_menu_progress_at(anim_now()) > 0.0;
        if need_dir_local {
            let r = dir_ui_dirty_rect(&app, cw, ch);
            InvalidateRect(hwnd, &r, 0);
        }
        match action {
            Action::DirBox | Action::DirPick(_) | Action::DirDelete(_) => {
                let r = dir_ui_dirty_rect(&app, cw, ch);
                InvalidateRect(hwnd, &r, 0);
            }
            Action::Combo | Action::ComboPick(_) => {
                let lo = compute_layout(
                    cw,
                    ch,
                    app.frames.len(),
                    app.scroll,
                    true,
                    app.dir_menu_open,
                    app.recent_dirs.len(),
                );
                let mut r = l.combo;
                for ir in &lo.combo_items {
                    r.left = r.left.min(ir.left);
                    r.top = r.top.min(ir.top);
                    r.right = r.right.max(ir.right);
                    r.bottom = r.bottom.max(ir.bottom);
                }
                r.left -= 36;
                r.top -= 36;
                r.right += 36;
                r.bottom += 36;
                InvalidateRect(hwnd, &r, 0);
            }
            Action::Card(_) => {
                if let Some(cr) = rect_for_action(&l, action) {
                    let pr = RECT { left: cr.left - 34, top: cr.top - 34, right: cr.right + 34, bottom: cr.bottom + 34 };
                    InvalidateRect(hwnd, &pr, 0);
                }
                let mut dr = l.download;
                dr.left -= 34;
                dr.top -= 34;
                dr.right += 34;
                dr.bottom += 34;
                InvalidateRect(hwnd, &dr, 0);
            }
            Action::SelectAll | Action::SelectNone => {
                InvalidateRect(hwnd, &l.grid, 0);
                let mut dr = l.download;
                dr.left -= 34;
                dr.top -= 34;
                dr.right += 34;
                dr.bottom += 34;
                InvalidateRect(hwnd, &dr, 0);
            }
            _ => {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
        }
        if app.bubble.is_some() {
            SetTimer(hwnd, 2, 2200, None);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_SETCURSOR => {
            if (lp & 0xFFFF) as u32 == HTCLIENT {
                let interactive = {
                    let app = app().lock().unwrap();
                    app.hover_action != Action::None
                        || app.hover_thumb
                        || app.hover_dir_item.is_some()
                        || app.hover_dir_delete.is_some()
                        || app.hover_dir_pick
                };
                if interactive {
                    let hcur = LoadCursorW(std::ptr::null_mut(), IDC_HAND);
                    SetCursor(hcur);
                    return 1;
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_CANCELMODE => {
            let need_timer = {
                let mut app = app().lock().unwrap();
                if app.press_action != Action::None && app.press_release.is_none() {
                    app.press_from = app.press_scale_at(app.press_action, anim_now());
                    app.press_release = Some(anim_now());
                    true
                } else {
                    false
                }
            };
            if need_timer {
                SetTimer(hwnd, TIMER_HOVER, 16, None);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            // 按压阻尼反馈（active:scale）：仅改变绘制缩放，不改变原有点击触发时机与逻辑
            let mut started_press = false;
            let mut pressed_act = Action::None;
            {
                let mut app = app().lock().unwrap();
                if app.busy {
                } else {
                    let (cw, ch) = client_size(hwnd);
                    let l = compute_layout(
                        cw,
                        ch,
                        app.frames.len(),
                        app.scroll,
                        app.combo_open,
                        app.dir_menu_open,
                        app.recent_dirs.len(),
                    );
                    let action = hit_action(&l, x, y);
                    if action != Action::None {
                        app.press_action = action;
                        app.press_dip = match action {
                            Action::Card(_) | Action::Zone => 0.02, // active:scale-[0.98]
                            _ => 0.04, // active:scale-[0.96]
                        };
                        app.press_since = anim_now();
                        app.press_release = None;
                        started_press = true;
                        pressed_act = action;
                    }
                }
            }
            if started_press {
                SetTimer(hwnd, TIMER_HOVER, 16, None);
            }
            // 滚动条先消费点击；未命中再走常规控件/卡片逻辑
            if !on_scrollbar_down(hwnd, x, y) {
                on_click(hwnd, x, y);
            }
            if started_press {
                // 立即局部重绘按压反馈（只失效被按控件局部矩形，不全屏重绘）
                let l_now = {
                    let mut st = app().lock().unwrap();
                    let (cw, ch) = client_size(hwnd);
                    st.layout = compute_layout(
                        cw,
                        ch,
                        st.frames.len(),
                        st.scroll,
                        st.combo_open,
                        st.dir_menu_open,
                        st.recent_dirs.len(),
                    );
                    st.layout.clone()
                };
                invalidate_actions(hwnd, &l_now, &[pressed_act]);
                UpdateWindow(hwnd);
            }
            0
        }
        WM_LBUTTONUP => {
            let mut app = app().lock().unwrap();
            if app.drag_scroll {
                app.drag_scroll = false;
                ReleaseCapture();
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_MOUSEMOVE => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let mut invalid_rects: Vec<RECT> = Vec::new();
            let mut hover_pair: Option<(Action, Action, Action, Layout)> = None;
            let mut grid_dirty = false;
            {
                let mut app = app().lock().unwrap();
                let (cw, ch) = client_size(hwnd);
                let l = compute_layout(
                    cw,
                    ch,
                    app.frames.len(),
                    app.scroll,
                    app.combo_open,
                    app.dir_menu_open,
                    app.recent_dirs.len(),
                );

                if !app.mouse_tracked {
                    let mut tme: TRACKMOUSEEVENT = std::mem::zeroed();
                    tme.cbSize = std::mem::size_of::<TRACKMOUSEEVENT>() as u32;
                    tme.dwFlags = TME_LEAVE;
                    tme.hwndTrack = hwnd;
                    if TrackMouseEvent(&mut tme) != 0 {
                        app.mouse_tracked = true;
                    }
                }

                // 拖拽滑块：按滑块在轨道上的位移比例换算滚动位置
                if app.drag_scroll {
                    let track_h = (l.scrollbar.bottom - l.scrollbar.top).max(1);
                    let thumb_h = (l.thumb.bottom - l.thumb.top).max(1);
                    let max_track = (track_h - thumb_h).max(1);
                    let dy = y - app.drag_start_y;
                    let frac = dy as f32 / max_track as f32;
                    let next = (app.drag_start_scroll + (frac * l.scroll_max as f32) as i32)
                        .clamp(0, l.scroll_max);
                    if next != app.scroll {
                        app.scroll = next;
                        grid_dirty = true;
                    }
                }

                // 悬停控件：驱动 500ms cubic-bezier(0.25,0.1,0.25,1) 渐入与渐出动画
                let action = hit_action(&l, x, y);
                if action != app.hover_action {
                    let prev = app.hover_action;
                    app.set_hover(action);
                    let leave_now = app.leave_action;
                    hover_pair = Some((prev, action, leave_now, l.clone()));
                    SetTimer(hwnd, TIMER_HOVER, 16, None);
                }
                // 滑块悬停高亮
                let ht = l.has_scroll && hit(&l.thumb, x, y);
                if ht != app.hover_thumb {
                    app.hover_thumb = ht;
                    invalid_rects.push(l.scrollbar);
                }

                // 导出目录选择器的悬停状态
                let mut h_dir_box = hit(&l.dir_box, x, y);
                let mut h_dir_item = None;
                let mut h_dir_delete = None;
                let mut h_dir_pick = false;
                if app.dir_menu_open {
                    if let Some((i, _)) = l
                        .dir_deletes
                        .iter()
                        .enumerate()
                        .find(|(_, r)| hit(r, x, y))
                    {
                        h_dir_delete = Some(i);
                    } else if let Some((i, _)) = l
                        .dir_rows
                        .iter()
                        .enumerate()
                        .find(|(_, r)| hit(r, x, y))
                    {
                        h_dir_item = Some(i);
                    } else {
                        h_dir_pick = hit(&l.dir_pick, x, y);
                    }
                    if h_dir_delete.is_some() || h_dir_item.is_some() || h_dir_pick {
                        h_dir_box = false;
                    }
                }
                if h_dir_box != app.hover_dir_box
                    || h_dir_item != app.hover_dir_item
                    || h_dir_delete != app.hover_dir_delete
                    || h_dir_pick != app.hover_dir_pick
                {
                    let row_dirty_old = app.hover_dir_item.and_then(|i| l.dir_rows.get(i).copied());
                    let del_row_old = app.hover_dir_delete.and_then(|i| l.dir_rows.get(i).copied());
                    let old_pick_dirty = app.hover_dir_pick;
                    let tip_old = if app.back.is_some() && !app.f_small.is_null() {
                        dir_tip_rect_for(&app, cw, ch, app.dir_menu_open, &l)
                    } else {
                        None
                    };
                    app.hover_dir_box = h_dir_box;
                    app.hover_dir_item = h_dir_item;
                    app.hover_dir_delete = h_dir_delete;
                    app.hover_dir_pick = h_dir_pick;
                    let tip_new = if app.back.is_some() && !app.f_small.is_null() {
                        dir_tip_rect_for(&app, cw, ch, app.dir_menu_open, &l)
                    } else {
                        None
                    };
                    let pad = |mut r: RECT, p: i32| {
                        r.left -= p; r.top -= p; r.right += p; r.bottom += p;
                        r
                    };
                    if let Some(rr) = row_dirty_old { invalid_rects.push(pad(rr, 4)); }
                    if let Some(rr) = del_row_old { invalid_rects.push(pad(rr, 4)); }
                    if let Some(i) = h_dir_item {
                        if let Some(rr) = l.dir_rows.get(i) {
                            invalid_rects.push(pad(*rr, 4));
                        }
                    }
                    if old_pick_dirty || h_dir_pick {
                        invalid_rects.push(pad(l.dir_pick, 4));
                    }
                    if let Some(d) = h_dir_delete {
                        if let Some(rr) = l.dir_rows.get(d) { invalid_rects.push(pad(*rr, 4)); }
                    }
                    if let Some(tr) = tip_old { invalid_rects.push(pad(tr, 26)); }
                    if let Some(tr) = tip_new { invalid_rects.push(pad(tr, 26)); }
                    if app.back.is_none() || app.f_small.is_null() {
                        // 无法精确计算 tooltip 宽度时回退到目录局部条带
                        invalid_rects.push(RECT {
                            left: (l.dir_box.left - 140).max(0),
                            top: (if l.dir_menu_open { l.dir_panel.top } else { l.dir_box.top } - 64).max(0),
                            right: (l.dir_box.right + 40).min(cw),
                            bottom: (l.dir_box.bottom + 20).min(ch),
                        });
                    }
                }
            }
            for r in &invalid_rects {
                InvalidateRect(hwnd, r, 0);
            }
            if grid_dirty {
                let g = app().lock().unwrap().layout.grid;
                InvalidateRect(hwnd, &g, 0);
            }
            if let Some((prev, next, leave_now, l)) = hover_pair {
                invalidate_actions(hwnd, &l, &[prev, next, leave_now]);
            }
            0
        }
        WM_MOUSELEAVE => {
            let mut invalidate_actions_list = false;
            let mut l_snap = None;
            let mut prev_hover = Action::None;
            let mut other_dirty = false;
            let l_for_dir;
            {
                let mut app = app().lock().unwrap();
                app.mouse_tracked = false;
                if app.hover_action != Action::None {
                    prev_hover = app.hover_action;
                    app.set_hover(Action::None);
                    SetTimer(hwnd, TIMER_HOVER, 16, None);
                    invalidate_actions_list = true;
                    l_snap = Some(app.layout.clone());
                }
                if app.hover_thumb {
                    app.hover_thumb = false;
                    other_dirty = true;
                }
                if app.hover_dir_box
                    || app.hover_dir_item.is_some()
                    || app.hover_dir_delete.is_some()
                    || app.hover_dir_pick
                {
                    app.hover_dir_box = false;
                    app.hover_dir_item = None;
                    app.hover_dir_delete = None;
                    app.hover_dir_pick = false;
                    other_dirty = true;
                }
                l_for_dir = app.layout.clone();
            }
            if other_dirty {
                let (r, sb) = {
                    let app = app().lock().unwrap();
                    let (cw, ch) = client_size(hwnd);
                    (dir_ui_dirty_rect(&app, cw, ch), l_for_dir.scrollbar)
                };
                InvalidateRect(hwnd, &r, 0);
                InvalidateRect(hwnd, &sb, 0);
            }
            if invalidate_actions_list {
                if let Some(l) = l_snap {
                    let leaves = {
                        let app = app().lock().unwrap();
                        let mut v = vec![prev_hover, app.leave_action];
                        for e in &app.extra_leaves { v.push(e.0); }
                        v
                    };
                    invalidate_actions(hwnd, &l, &leaves);
                }
            }
            0
        }
        WM_MOUSEWHEEL => {
            let mut delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
            // 合并消息队列中积压的滚轮消息，防止连续快速滚动时事件堆积、松手后仍在滞后滚动
            let mut extra: MSG = std::mem::zeroed();
            while PeekMessageW(&mut extra, hwnd, WM_MOUSEWHEEL, WM_MOUSEWHEEL, PM_REMOVE) != 0 {
                delta += ((extra.wParam >> 16) & 0xFFFF) as i16 as i32;
            }
            let mut next_grid: Option<RECT> = None;
            {
                let mut app = app().lock().unwrap();
                // 累积高精度滚轮 / 触控板的小步进余量，向上滚动 delta > 0 时内容上移 => scroll 减小
                let total = app.wheel_carry + delta;
                let raw_steps = total / 120;
                app.wheel_carry = total - raw_steps * 120;
                let steps = raw_steps.clamp(-8, 8);
                let (cw, ch) = client_size(hwnd);
                let l = compute_layout(
                    cw,
                    ch,
                    app.frames.len(),
                    app.scroll,
                    app.combo_open,
                    app.dir_menu_open,
                    app.recent_dirs.len(),
                );
                let next = (app.scroll - steps * 48).clamp(0, l.scroll_max);
                if next != app.scroll {
                    app.scroll = next;
                    next_grid = Some(l.grid);
                }
            }
            // 滚轮只重绘网格区域（上传区、工具条与底栏完全不动）
            if let Some(g) = next_grid {
                InvalidateRect(hwnd, &g, 0);
            }
            0
        }
        // ---- 拖放（OLE IDropTarget 回调过来的消息）
        crate::droptarget::WM_APP_DROP => {
            // 外壳已经把文件放进待办列表，这里取出并解码
            if let Some(files) = crate::droptarget::take_pending_drop() {
                on_files_received(hwnd, files);
            }
            0
        }
        crate::droptarget::WM_APP_DRAG_LEAVE => {
            let changed = {
                let mut app = app().lock().unwrap();
                let was = app.drag_over;
                app.drag_over = false;
                was
            };
            if changed {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        crate::droptarget::WM_APP_DRAG_OVER => {
            // 鼠标正拖着文件悬停在窗口上：高亮上传区（状态未变不重绘，DragOver 会高频重复到达）
            let changed = {
                let mut app = app().lock().unwrap();
                let was = app.drag_over;
                app.drag_over = true;
                !was
            };
            if changed {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_KEYDOWN => {
            let key = wp as u16;
            if key == VK_ESCAPE {
                let changed = {
                    let mut app = app().lock().unwrap();
                    let was = app.dir_menu_open || app.combo_open;
                    app.set_dir_menu(false);
                    app.combo_open = false;
                    was
                };
                if changed {
                    SetTimer(hwnd, TIMER_HOVER, 16, None);
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                0
            } else if key == VK_V && GetKeyState(VK_CONTROL as i32) < 0 {
                // Ctrl+V 粘贴剪贴板里的图片
                on_paste(hwnd);
                0
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_TIMER => {
            if wp == 2 {
                let mut app = app().lock().unwrap();
                // 后台任务进行中：保留提示气泡，等完成消息再清除
                if !app.busy {
                    app.bubble = None;
                    KillTimer(hwnd, 2);
                }
                InvalidateRect(hwnd, std::ptr::null(), 0);
            } else if wp == TIMER_HOVER {
                let now = anim_now();
                let (done, l_now, anim_actions, dir_rect) = {
                    let mut app = app().lock().unwrap();
                    // 记录本帧开始时的 press_action：收尾清零的那一帧也必须重绘该按钮回弹到 1.0
                    let pressing = app.press_action;
                    if app.press_action != Action::None {
                        match app.press_release {
                            None => {
                                let held = now.saturating_duration_since(app.press_since).as_secs_f32();
                                let lbtn_up = GetKeyState(VK_LBUTTON as i32) >= 0;
                                if (lbtn_up && held >= 0.09) || held >= 1.2 {
                                    app.press_from = app.press_scale_at(app.press_action, now);
                                    app.press_release = Some(now);
                                }
                            }
                            Some(t0) => {
                                if now.saturating_duration_since(t0).as_secs_f32() >= 0.25 {
                                    app.press_action = Action::None;
                                    app.press_release = None;
                                }
                            }
                        }
                    }
                    // 清理已到期的渐出项，其动作并入本帧最终重绘（精确画回 hover=0 初始色）
                    let mut finished_leaves: Vec<Action> = Vec::new();
                    if app.leave_action != Action::None
                        && now.saturating_duration_since(app.leave_since).as_secs_f32() >= 0.5
                    {
                        finished_leaves.push(app.leave_action);
                        app.leave_action = Action::None;
                    }
                    let mut keep_leaves = Vec::new();
                    for e in std::mem::take(&mut app.extra_leaves) {
                        if now.saturating_duration_since(e.2).as_secs_f32() >= 0.5 {
                            finished_leaves.push(e.0);
                        } else {
                            keep_leaves.push(e);
                        }
                    }
                    app.extra_leaves = keep_leaves;

                    let hover_busy = (app.hover_action != Action::None
                        && now.saturating_duration_since(app.hover_since).as_secs_f32() < 0.5)
                        || app.leave_action != Action::None
                        || !app.extra_leaves.is_empty();
                    let mut actions = vec![app.hover_action, app.leave_action, pressing];
                    for e in &app.extra_leaves {
                        actions.push(e.0);
                    }
                    for a in finished_leaves {
                        actions.push(a);
                    }

                    let (cw, ch) = client_size(hwnd);
                    let mut dir_rect: Option<RECT> = None;
                    if app.dir_anim_active {
                        // 用当前最大高度覆盖动画全过程面板外框与目录框局部区域
                        let pl = compute_layout(
                            cw,
                            ch,
                            app.frames.len(),
                            app.scroll,
                            false,
                            true,
                            app.recent_dirs.len(),
                        );
                        dir_rect = Some(RECT {
                            left: (pl.dir_panel.left - 32).max(0),
                            top: (pl.dir_panel.top - 32).max(0),
                            right: (pl.dir_box.right + 32).min(cw),
                            bottom: (pl.dir_box.bottom + 32).min(ch),
                        });
                        if app.dir_menu_finished(now) {
                            app.dir_anim_active = false;
                        }
                    }
                    let dir_running = app.dir_anim_active;
                    (
                        !(hover_busy || app.press_action != Action::None || dir_running),
                        app.layout.clone(),
                        actions,
                        dir_rect,
                    )
                };
                if done {
                    KillTimer(hwnd, TIMER_HOVER);
                }
                invalidate_actions(hwnd, &l_now, &anim_actions);
                if let Some(dr) = dir_rect {
                    InvalidateRect(hwnd, &dr, 0);
                }
            }
            0
        }
        WM_APP_LOAD_DONE | WM_APP_EXPORT_DONE => {
            // 世代号比对：过期任务的迟到消息直接丢弃，
            // 避免旧结果覆盖新任务的结果（详见 next_task_epoch 的说明）。
            let epoch = wp as u64;
            {
                let mut app = app().lock().unwrap();
                if epoch != app.task_epoch {
                    // 过期消息：不复位 busy（busy 属于当前任务），直接忽略
                    return 0;
                }
                app.busy = false;
                if app.bubble.is_some() {
                    SetTimer(hwnd, 2, 2200, None);
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------------------------------------------------------------- 入口

/// 启动图形界面（阻塞直到窗口关闭）。
pub fn run() {
    let files: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    run_with_files(files)
}

/// 启动图形界面，并在启动时直接打开给定文件（阻塞直到窗口关闭）。
pub fn run_with_files(files: Vec<PathBuf>) {
    unsafe {
        // 声明 Per-Monitor V2 DPI 感知：避免高缩放比例下整窗被系统位图拉伸导致边缘/文字发虚
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinst = GetModuleHandleW(std::ptr::null());
        let class_name = wide("WapngSplitWindow");
        // 加载应用图标（标题栏 / 任务栏）：资源 ID 1 需用 MAKEINTRESOURCEW(1)
        let icon = LoadIconW(hinst, 1 as *const u16);
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: icon,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        // 注册窗口类失败（例如类名已被占用）时给出可见提示，而不是静默继续。
        if RegisterClassW(&wc) == 0 {
            let err = GetLastError();
            fatal_msg(
                "窗口类注册失败",
                &format!("GetLastError = {err}。请关闭同名残留进程后重试。"),
            );
            return;
        }

        let title = wide(&format!(
            "WebP / APNG 动画帧分解工具 {}",
            crate::DISPLAY_VERSION
        ));
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1240,
            940,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            // v1.0 在这里直接 return，用户只看到「双击后什么都没发生」。
            // 现在给出明确提示（含 GetLastError），并同时做环境诊断。
            let err = GetLastError();
            let mut detail = format!("GetLastError = {err}。");
            if let Some(note) = injection_note() {
                detail.push_str(&note);
            }
            fatal_msg("无法创建主窗口", &detail);
            return;
        }
        // 注册 OLE 拖放目标。
        //
        // 只调 DragAcceptFiles 是不够的：那是**旧式**拖放路径的开关，
        // 而 Windows 外壳（资源管理器 / 浏览器）拖文件进来走的是 OLE 协议，
        // 它会去找窗口注册的 IDropTarget。找不到就显示**禁止**光标。
        //
        // 这里同时保留 DragAcceptFiles：它覆盖「从本进程内/旧式路径拖入」
        // 以及拖到 exe 图标上的场景，两者互不冲突。
        DragAcceptFiles(hwnd, 1);
        if !crate::droptarget::register_drop_target(hwnd, crate::droptarget::on_files_dropped) {
            // 注册失败不该让程序起不来，但要让人知道拖放可能不工作
            if let Ok(mut app) = app().lock() {
                app.say("拖放功能注册失败（本机可能禁用了 OLE 拖放），请改用点击选择文件", false);
            }
        }

        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);

        // 环境诊断：检测到已注入的覆盖层 DLL 时，在界面上给出可读提示。
        // 这只做只读观测，不卸载、不修改、不屏蔽任何系统文件。
        if let Some(note) = injection_note() {
            if let Ok(mut app) = app().lock() {
                app.say(note, false);
            }
        }

        // 支持把文件拖到 exe 图标上（或命令行传路径）直接打开
        let args: Vec<PathBuf> = files;
        if !args.is_empty() {
            on_files_received(hwnd, args);
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[allow(dead_code)]
fn _unused(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// 优化前的缩略图实现，用于逐字节核对优化后的 `make_thumb` 输出一致。
    fn make_thumb_ref(rgba: &[u8], w: u32, h: u32) -> (u32, u32, Vec<u8>) {
        let max_w = 212.0f32;
        let max_h = 220.0f32;
        let scale = (max_w / w as f32).min(max_h / h as f32).min(1.0);
        let tw = ((w as f32 * scale).round() as u32).max(1);
        let th = ((h as f32 * scale).round() as u32).max(1);
        let mut out = vec![0u8; (tw * th * 4) as usize];
        let sx = w as f32 / tw as f32;
        let sy = h as f32 / th as f32;
        for y in 0..th {
            for x in 0..tw {
                let x0 = (x as f32 * sx) as u32;
                let y0 = (y as f32 * sy) as u32;
                let x1 = (((x + 1) as f32 * sx).ceil() as u32).min(w);
                let y1 = (((y + 1) as f32 * sy).ceil() as u32).min(h);
                let (mut r, mut g, mut b, mut a, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
                for yy in y0..y1.max(y0 + 1).min(h) {
                    for xx in x0..x1.max(x0 + 1).min(w) {
                        let o = ((yy * w + xx) * 4) as usize;
                        r += rgba[o] as u32;
                        g += rgba[o + 1] as u32;
                        b += rgba[o + 2] as u32;
                        a += rgba[o + 3] as u32;
                        n += 1;
                    }
                }
                let n = n.max(1);
                let o = ((y * tw + x) * 4) as usize;
                let a = (a / n) as u32;
                let inv = 255 - a;
                out[o] = ((b / n) as u32 * a / 255 + inv) as u8;
                out[o + 1] = ((g / n) as u32 * a / 255 + inv) as u8;
                out[o + 2] = ((r / n) as u32 * a / 255 + inv) as u8;
                out[o + 3] = 255;
            }
        }
        (tw, th, out)
    }

    #[test]
    fn make_thumb_fast_matches_reference() {
        let cases: [(u32, u32); 5] = [(37, 53), (300, 200), (1080, 1440), (8, 8), (1, 1)];
        for (w, h) in cases {
            let mut rgba = vec![0u8; (w * h * 4) as usize];
            let mut s = 123456789u32;
            for px in rgba.chunks_exact_mut(4) {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                px[0] = s as u8;
                px[1] = (s >> 8) as u8;
                px[2] = (s >> 16) as u8;
                px[3] = (s >> 24) as u8;
            }
            let got = make_thumb(&rgba, w, h);
            let want = make_thumb_ref(&rgba, w, h);
            assert_eq!((got.0, got.1), (want.0, want.1), "w={w} h={h} 尺寸不一致");
            assert_eq!(got.2, want.2, "w={w} h={h} 缩略图像素不一致");
        }
    }

    #[test]
    fn card_layout_helpers_match_rects() {
        let mut l = Layout::default();
        l.grid = RECT {
            left: 24,
            top: 428,
            right: 1216,
            bottom: 900,
        };
        l.cols = 4;
        l.card_count = 37;
        l.scroll = 640;
        for i in 0..37usize {
            let r = l.card_rect(i);
            let cx = (r.left + r.right) / 2;
            let cy = (r.top + r.bottom) / 2;
            assert_eq!(l.card_index_at(cx, cy), Some(i), "i={i}");
            assert_eq!(l.card_index_at(r.right + 5, cy), None, "间隙不应命中 i={i}");
        }
        let vis: Vec<usize> = l.visible_cards().collect();
        let expected: Vec<usize> = (0..37)
            .filter(|&i| {
                let r = l.card_rect(i);
                !(r.bottom < l.grid.top || r.top > l.grid.bottom)
            })
            .collect();
        assert_eq!(vis, expected);
    }

    #[test]
    fn recent_dirs_dedup_and_limit() {
        let mut recent = Vec::new();
        for i in 0..7 {
            push_recent(&mut recent, PathBuf::from(format!("C:/dir{i}")));
        }
        assert_eq!(recent.len(), MAX_RECENT_DIRS);
        assert_eq!(recent[0], PathBuf::from("C:/dir6"));
        assert_eq!(recent[4], PathBuf::from("C:/dir2"));
        push_recent(&mut recent, PathBuf::from("C:/dir3"));
        assert_eq!(recent.len(), MAX_RECENT_DIRS);
        assert_eq!(recent[0], PathBuf::from("C:/dir3"));
        assert_eq!(
            recent
                .iter()
                .filter(|p| p.as_path() == Path::new("C:/dir3"))
                .count(),
            1
        );
    }

    #[test]
    fn parse_prefs_keeps_current_and_limits_recent() {
        let content = "C:/current\nC:/a\nC:/b\nC:/a\nC:/c\nC:/d\nC:/e\nC:/f\n\n";
        let (cur, recent) = parse_prefs(content, PathBuf::from("C:/default"));
        assert_eq!(cur, PathBuf::from("C:/current"));
        assert_eq!(
            recent,
            vec![
                PathBuf::from("C:/a"),
                PathBuf::from("C:/b"),
                PathBuf::from("C:/c"),
                PathBuf::from("C:/d"),
                PathBuf::from("C:/e"),
            ]
        );
        let (cur2, recent2) = parse_prefs("", PathBuf::from("C:/default"));
        assert_eq!(cur2, PathBuf::from("C:/default"));
        assert!(recent2.is_empty());
    }

    #[test]
    fn dir_dropdown_layout_keeps_path_width_uniform() {
        let l = compute_layout(1240, 940, 3, 0, false, true, MAX_RECENT_DIRS);
        assert!(l.dir_menu_open);
        assert_eq!(l.dir_rows.len(), MAX_RECENT_DIRS);
        assert_eq!(l.dir_deletes.len(), MAX_RECENT_DIRS);
        for (row, del) in l.dir_rows.iter().zip(l.dir_deletes.iter()) {
            // 下拉行路径文字宽度与主框统一，右侧留出 6px 间隙给删除按钮
            assert_eq!(row.left + 8 + DIR_PATH_W, del.left - 6);
            assert!(hit(
                row,
                row.left + 8 + DIR_PATH_W / 2,
                (row.top + row.bottom) / 2
            ));
        }
        // 主框内路径文本宽度与下拉行一致，右侧保留箭头空间
        assert!(l.dir_box.right - (l.dir_box.left + 10 + DIR_PATH_W) >= 30);
        // 面板在主框上方，最后一行是“选择文件夹…”
        assert!(l.dir_panel.bottom < l.dir_box.top);
        assert!(l.dir_rows.last().unwrap().bottom < l.dir_pick.top);
        assert_eq!(l.dir_pick.bottom, l.dir_panel.bottom - DIR_PANEL_PAD);

        // 命中：删除按钮优先于整行；主框与“选择文件夹…”各自独立
        let x_del = (l.dir_deletes[0].left + l.dir_deletes[0].right) / 2;
        let y_del = (l.dir_deletes[0].top + l.dir_deletes[0].bottom) / 2;
        assert_eq!(hit_action(&l, x_del, y_del), Action::DirDelete(0));
        let x_row = l.dir_rows[0].left + 20;
        let y_row = (l.dir_rows[0].top + l.dir_rows[0].bottom) / 2;
        assert_eq!(hit_action(&l, x_row, y_row), Action::DirPick(0));
        let x_pick = (l.dir_pick.left + l.dir_pick.right) / 2;
        let y_pick = (l.dir_pick.top + l.dir_pick.bottom) / 2;
        assert_eq!(hit_action(&l, x_pick, y_pick), Action::DirBrowse);
        let x_box = (l.dir_box.left + l.dir_box.right) / 2;
        let y_box = (l.dir_box.top + l.dir_box.bottom) / 2;
        assert_eq!(hit_action(&l, x_box, y_box), Action::DirBox);
    }

    #[test]
    fn apple_palette_and_easing_follow_spec() {
        assert_eq!(C_PAGE, rgb(0xf5, 0xf5, 0xf7));
        assert_eq!(C_CARD, rgb(0xff, 0xff, 0xff));
        assert_eq!(C_BLUE, rgb(0x00, 0x71, 0xe3));
        assert_eq!(C_BLUE_HOVER, rgb(0x00, 0x77, 0xed));
        assert_eq!(C_RED, rgb(0xff, 0x3b, 0x30));

        assert!((ease_apple(0.0) - 0.0).abs() < 1e-6);
        assert!((ease_apple(1.0) - 1.0).abs() < 1e-6);
        // cubic-bezier(0.25,0.1,0.25,1) 是减速曲线而非 linear：前段快、单调递增
        assert!(ease_apple(0.25) > 0.35);
        let mut prev = 0.0;
        for i in 1..=100 {
            let v = ease_apple(i as f32 / 100.0);
            assert!(v >= prev - 1e-6 && (0.0..=1.0).contains(&v));
            prev = v;
        }

        let r = RECT { left: 10, top: 20, right: 210, bottom: 120 };
        for (dip, target) in [(0.04f32, 0.96f32), (0.02f32, 0.98f32)] {
            let s = scale_rect(&r, 1.0 - dip);
            assert!(((s.right - s.left) as f32 - 200.0 * target).abs() <= 1.5);
            assert!(((s.top + s.bottom) - (r.top + r.bottom)).abs() <= 2);
        }
    }

    #[test]
    fn hover_and_press_states_settle() {
        let mut app = App::new();
        app.set_hover(Action::SelectAll);
        assert!((0.0..=1.0).contains(&app.hover_value(Action::SelectAll)));
        app.hover_since = Instant::now() - std::time::Duration::from_millis(600);
        assert!((app.hover_value(Action::SelectAll) - 1.0).abs() < 1e-5);

        app.set_hover(Action::None);
        assert!((app.hover_value(Action::SelectAll) - 1.0).abs() < 0.2);
        app.leave_since = Instant::now() - std::time::Duration::from_millis(600);
        assert!(app.hover_value(Action::SelectAll) < 1e-5);

        app.press_action = Action::Download;
        app.press_dip = 0.04;
        app.press_since = Instant::now() - std::time::Duration::from_millis(200);
        let held = app.press_scale(Action::Download);
        assert!(held < 0.965 && held > 0.95, "按住应缩放到约 0.96，实际 {held}");
        app.press_from = held;
        app.press_release = Some(Instant::now() - std::time::Duration::from_millis(300));
        assert!((app.press_scale(Action::Download) - 1.0).abs() < 1e-5);
    }

    /// 绘制热点性能基准（cargo test --release --lib bench_draw_hotspots -- --ignored --nocapture --test-threads=1）
    #[test]
    #[ignore]
    fn bench_draw_hotspots() {
        let _lock = UI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            use std::time::Duration;
            let hinst = GetModuleHandleW(std::ptr::null());
            let class_name = wide("WapngBenchWindow");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class_name.as_ptr(),
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0, 0, 1240, 940,
                std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            UpdateWindow(hwnd);

            // 大图缩略图（接近 212×220 上限），模拟用户上传大尺寸素材的负载
            let rgba = vec![150u8; 1200 * 1200 * 4];
            {
                let mut app = app().lock().unwrap();
                app.reset();
                for i in 0..40 {
                    let (tw, th, thumb) = make_thumb(&rgba, 1200, 1200);
                    app.frames.push(Frame {
                        no: i + 1,
                        delay_ms: 80,
                        w: 1200,
                        h: 1200,
                        rgba: Arc::from(rgba.clone()),
                        thumb,
                        tw,
                        th,
                        sel: false,
                    });
                }
            }
            UpdateWindow(hwnd);
            let rounds = 40;

            // 1) 全量重绘（含 BitBlt 上屏）
            let t0 = Instant::now();
            for _ in 0..rounds {
                InvalidateRect(hwnd, std::ptr::null(), 0);
                UpdateWindow(hwnd);
            }
            let full_ms = t0.elapsed().as_secs_f64() * 1000.0 / rounds as f64;

            // 2) 按钮悬停动画（局部重绘）
            let l = app().lock().unwrap().layout.clone();
            let idx_ms;
            let t1 = Instant::now();
            for step in 0..rounds {
                {
                    let mut app = app().lock().unwrap();
                    app.hover_action = Action::SelectAll;
                    app.hover_since = Instant::now() - Duration::from_millis(step as u64 * 12);
                }
                invalidate_actions(hwnd, &l, &[Action::SelectAll]);
                UpdateWindow(hwnd);
            }
            idx_ms = t1.elapsed().as_secs_f64() * 1000.0 / rounds as f64;

            // 3) 导出目录框悬停（局部重绘，含 tooltip）
            let t2 = Instant::now();
            for step in 0..rounds {
                {
                    let mut app = app().lock().unwrap();
                    app.hover_action = Action::DirBox;
                    app.hover_dir_box = true;
                    app.hover_since = Instant::now() - Duration::from_millis(step as u64 * 12);
                }
                invalidate_actions(hwnd, &l, &[Action::DirBox]);
                UpdateWindow(hwnd);
            }
            let dir_ms = t2.elapsed().as_secs_f64() * 1000.0 / rounds as f64;

            // 4) 滚轮滚动（网格局部重绘）
            let grid = l.grid;
            let t3 = Instant::now();
            for step in 0..rounds {
                {
                    let mut app = app().lock().unwrap();
                    app.scroll = (step as i32 * 48).clamp(0, l.scroll_max);
                    app.hover_dir_box = false;
                    app.hover_action = Action::None;
                }
                InvalidateRect(hwnd, &grid, 0);
                UpdateWindow(hwnd);
            }
            let wheel_ms = t3.elapsed().as_secs_f64() * 1000.0 / rounds as f64;

            println!(
                "E2E paint: full={full_ms:.2}ms ({:.0}fps) | btn_hover_partial={idx_ms:.3}ms ({:.0}fps) | dir_hover_partial={dir_ms:.3}ms ({:.0}fps) | wheel_grid_partial={wheel_ms:.2}ms ({:.0}fps)",
                1000.0 / full_ms,
                1000.0 / idx_ms.max(0.001),
                1000.0 / dir_ms.max(0.001),
                1000.0 / wheel_ms.max(0.001),
            );

            {
                let mut app = app().lock().unwrap();
                app.reset();
                app.hover_action = Action::None;
                app.hover_dir_box = false;
            }
            DestroyWindow(hwnd);
        }
    }

    #[test]
    fn grid_clip_bounds_gdi_and_gdiplus() {
        unsafe {
            let scr = GetDC(std::ptr::null_mut());
            // 32bpp DIBSection 内存 DC，便于精确回读像素
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = 400;
            bmi.bmiHeader.biHeight = -900;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;
            let mdc = CreateCompatibleDC(scr);
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(mdc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let prev_bmp = SelectObject(mdc, bmp as HGDIOBJ);
            let _gfx = GfxGuard::new(mdc).expect("gdiplus");

            let page = RECT { left: 0, top: 0, right: 400, bottom: 900 };
            let dirty = page;
            IntersectClipRect(mdc, dirty.left, dirty.top, dirty.right, dirty.bottom);
            if let Some(g) = active_gfx() {
                GdipSetClipRectI(g, dirty.left, dirty.top, 400, 900, CombineModeReplace);
            }
            if let Some(br) = cached_brush(C_PAGE) {
                FillRect(mdc, &dirty, br as HBRUSH);
            }

            let l = compute_layout(1066, 900, 20, 0, false, false, 0);
            let grid = l.grid; // top ~460, bottom ~844
            let grid_saved_dc = SaveDC(mdc);
            let mut g_state: u32 = 0;
            let has_g_state = if let Some(g) = active_gfx() {
                GdipSaveGraphics(g, &mut g_state) == 0
            } else { false };

            IntersectClipRect(mdc, grid.left, grid.top, grid.right, grid.bottom);
            if let Some(g) = active_gfx() {
                GdipSetClipRectI(g, grid.left, grid.top, grid.right - grid.left, grid.bottom - grid.top, CombineModeIntersect);
            }

            // 纯蓝缩略图（BGRA：B=255,G=0,R=0,A=255）
            let tw = 220u32;
            let th = 220u32;
            let mut blue = Vec::new();
            for _ in 0..(tw * th) { blue.extend_from_slice(&[255, 0, 0, 255]); }

            // 画第一行正常卡片 + 第二行底部超出 grid.bottom 的卡片
            for i in 0..8 {
                let card = l.card_rect(i);
                soft_shadow(mdc, &card, R_CARD, 0.85, &grid);
                round_fill(mdc, &card, R_CARD, C_CARD);
                let ta = RECT { left: card.left + 8, top: card.top + 10, right: card.right - 8, bottom: card.bottom - 52 };
                let ix = (ta.left + ta.right - tw as i32) / 2;
                let iy = (ta.top + ta.bottom - th as i32) / 2;
                let tc = intersect_rects(&ta, &grid);
                draw_bitmap(mdc, &tc, ix, iy, tw as i32, th as i32, tw, th, &blue);
            }

            RestoreDC(mdc, grid_saved_dc);
            if has_g_state {
                if let Some(g) = active_gfx() { GdipRestoreGraphics(g, g_state); }
            }
            drop(_gfx);
            GdiFlush();

            // 扫描 grid.bottom + 4 以下（在 dir_box 上方）是否有蓝色缩略图像素
            let buf = std::slice::from_raw_parts(bits as *const u8, 400 * 900 * 4);
            let mut blue_below = 0;
            let mut first_y = -1;
            for y in (grid.bottom + 4)..890 {
                for x in 0..400 {
                    let o = ((y * 400 + x) * 4) as usize;
                    if buf[o] == 255 && buf[o + 1] == 0 && buf[o + 2] == 0 {
                        blue_below += 1;
                        if first_y < 0 { first_y = y; }
                    }
                }
            }
            // 同时检查 grid 内确实有蓝色像素被画出（证明测试真的执行了绘制）
            let mut blue_inside = 0;
            for y in (grid.top + 4)..grid.bottom {
                for x in 0..400 {
                    let o = ((y * 400 + x) * 4) as usize;
                    if buf[o] == 255 && buf[o + 1] == 0 && buf[o + 2] == 0 { blue_inside += 1; }
                }
            }
            SelectObject(mdc, prev_bmp);
            DeleteObject(bmp);
            DeleteDC(mdc);
            ReleaseDC(std::ptr::null_mut(), scr);
            println!("GRID CLIP CHECK: grid.top={} bottom={} blue_inside={blue_inside} blue_below_grid_bottom={blue_below} first_below_y={first_y}", grid.top, grid.bottom);
            assert!(blue_inside > 1000, "绘制未发生（测试无效）");
            assert_eq!(blue_below, 0, "缩略图穿透了网格底部裁剪！first_below_y={first_y}");
        }
    }

    static UI_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct TestClockGuard;

    impl TestClockGuard {
        fn new(start: Instant) -> Self {
            TEST_ANIM_NOW.with(|c| c.set(Some(start)));
            Self
        }
        fn advance_ms(&self, ms: u64) -> Instant {
            TEST_ANIM_NOW.with(|c| {
                let next = c.get().unwrap() + std::time::Duration::from_millis(ms);
                c.set(Some(next));
                next
            })
        }
    }

    impl Drop for TestClockGuard {
        fn drop(&mut self) {
            TEST_ANIM_NOW.with(|c| c.set(None));
        }
    }

    unsafe fn ui_test_window(class: &str) -> HWND {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class_name = wide(class);
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW, lpfnWndProc: Some(wndproc),
            cbClsExtra: 0, cbWndExtra: 0, hInstance: hinst,
            hIcon: std::ptr::null_mut(), hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(), lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0, class_name.as_ptr(), class_name.as_ptr(), WS_OVERLAPPEDWINDOW,
            0, 0, 1240, 940, std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null(),
        );
        assert!(!hwnd.is_null());
        SetWindowPos(hwnd, std::ptr::null_mut(), 20, 20, 1240, 940, 0x0040);
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        hwnd
    }

    unsafe fn seed_test_frames(n: usize) {
        let mut st = app().lock().unwrap();
        st.reset();
        st.combo_open = false;
        st.dir_menu_open = false;
        st.dir_anim_from = 0.0;
        st.dir_anim_active = false;
        st.set_hover(Action::None);
        st.leave_action = Action::None;
        st.extra_leaves.clear();
        st.press_action = Action::None;
        st.press_release = None;
        st.scroll = 0;
        let (tw, th) = (200u32, 180u32);
        for i in 0..n {
            let mut bgra = Vec::with_capacity((tw * th * 4) as usize);
            let col = [
                (200u8.wrapping_add((i as u8).wrapping_mul(13))) % 230 + 20,
                (120u8.wrapping_add((i as u8).wrapping_mul(29))) % 230 + 20,
                (60u8.wrapping_add((i as u8).wrapping_mul(47))) % 230 + 20,
            ];
            for _ in 0..(tw * th) {
                bgra.extend_from_slice(&[col[2], col[1], col[0], 255]);
            }
            st.frames.push(Frame {
                no: i as u32 + 1,
                delay_ms: 40,
                w: tw,
                h: th,
                rgba: Arc::from(vec![0u8; (tw * th * 4) as usize]),
                thumb: bgra,
                tw,
                th,
                sel: false,
            });
        }
        st.selected_count = 0;
    }

    unsafe fn capture_hdc_bits(src_dc: HDC, w: i32, h: i32) -> Vec<u8> {
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let tmp_dc = CreateCompatibleDC(src_dc);
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(tmp_dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        let prev = SelectObject(tmp_dc, bmp as HGDIOBJ);
        BitBlt(tmp_dc, 0, 0, w, h, src_dc, 0, 0, SRCCOPY);
        let slice = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
        SelectObject(tmp_dc, prev);
        DeleteObject(bmp);
        DeleteDC(tmp_dc);
        slice
    }

    unsafe fn capture_screen(hwnd: HWND) -> Vec<u8> {
        let (cw, ch) = client_size(hwnd);
        let dc = GetDC(hwnd);
        let v = capture_hdc_bits(dc, cw, ch);
        ReleaseDC(hwnd, dc);
        v
    }

    fn pixel_diff_count(a: &[u8], b: &[u8], w: i32, h: i32) -> (usize, (i32, i32, i32, i32)) {
        let mut n = 0usize;
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for y in 0..h {
            for x in 0..w {
                let o = ((y * w + x) * 4) as usize;
                let d = (a[o] as i32 - b[o] as i32).abs()
                    .max((a[o + 1] as i32 - b[o + 1] as i32).abs())
                    .max((a[o + 2] as i32 - b[o + 2] as i32).abs());
                if d > 0 {
                    n += 1;
                    x0 = x0.min(x); x1 = x1.max(x); y0 = y0.min(y); y1 = y1.max(y);
                }
            }
        }
        (n, (x0, y0, x1, y1))
    }

    /// 归纳法逐步核验：局部重绘后 screen == mdc == 当前冻结时钟下的全量参考图；随后留下全量结果作为下一步初值。
    unsafe fn assert_step_matches_full(hwnd: HWND, ctx: &str) {
        UpdateWindow(hwnd);
        let (cw, ch) = client_size(hwnd);
        let scr = capture_screen(hwnd);
        let mdc = {
            let st = app().lock().unwrap();
            capture_hdc_bits(st.back.as_ref().unwrap().dc(), cw, ch)
        };
        let (ms_diff, ms_box) = pixel_diff_count(&scr, &mdc, cw, ch);
        assert_eq!(ms_diff, 0, "[{ctx}] 屏幕像素与后缓冲 mdc 不一致: diff={ms_diff} bbox={ms_box:?}");

        InvalidateRect(hwnd, std::ptr::null(), 0);
        UpdateWindow(hwnd);
        let full_scr = capture_screen(hwnd);
        let (diff, bbox) = pixel_diff_count(&scr, &full_scr, cw, ch);
        assert_eq!(diff, 0, "[{ctx}] 局部重绘屏幕结果与全量重绘不一致: diff={diff} bbox={bbox:?}");
    }

    fn btn_sample_points(l: &Layout) -> Vec<(i32, i32)> {
        let mut pts = Vec::new();
        for r in [&l.select_all, &l.select_none, &l.combo, &l.download, &l.zip, &l.dir_box] {
            let cy = (r.top + r.bottom) / 2;
            pts.push((r.left + 8, cy));
            pts.push((r.right - 8, cy));
            pts.push((r.left + 10, r.top + 6));
            pts.push((r.right - 10, r.bottom - 6));
        }
        pts
    }

    #[test]
    fn hover_leave_fast_sweep_restores_exact_pixels() {
        let _lock = UI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let clock = TestClockGuard::new(Instant::now());
            let hwnd = ui_test_window("WapngHoverExactTest");
            seed_test_frames(36);
            {
                let mut st = app().lock().unwrap();
                st.hover_action = Action::None;
                st.leave_action = Action::None;
                st.extra_leaves.clear();
                st.press_action = Action::None;
                st.press_release = None;
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            assert_step_matches_full(hwnd, "initial");
            let (cw, _ch) = client_size(hwnd);
            let l0 = app().lock().unwrap().layout.clone();
            let pts = btn_sample_points(&l0);
            let base_scr = capture_screen(hwnd);
            let base_colors: Vec<u32> = pts.iter().map(|&(x, y)| {
                let o = ((y * cw + x) * 4) as usize;
                u32::from_le_bytes([base_scr[o], base_scr[o + 1], base_scr[o + 2], 0])
            }).collect();

            // 1) 高频快速扫过多个按钮（每 16ms 换一个目标，单槽 leave_action 会被反复覆盖）
            let sweep = [
                Action::SelectAll, Action::SelectNone, Action::Combo, Action::Download,
                Action::Zip, Action::Combo, Action::SelectAll, Action::Download,
                Action::SelectNone, Action::Zip, Action::Combo, Action::SelectAll,
            ];
            for round in 0..3 {
                for (i, &target) in sweep.iter().enumerate() {
                    clock.advance_ms(16);
                    let (x, y) = {
                        let st = app().lock().unwrap();
                        let r = rect_for_action(&st.layout, target).unwrap();
                        ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
                    };
                    SendMessageW(hwnd, WM_MOUSEMOVE, 0, (((y as i64) << 16) | (x as i64)) as LPARAM);
                    SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
                    // 每几步直接追加一次相邻按钮与空白区移动而不立即 UpdateWindow，制造多矩形非矩形失效区
                    if i % 3 == 2 {
                        let (nx, ny) = (x + 30, y + 90);
                        SendMessageW(hwnd, WM_MOUSEMOVE, 0, (((ny as i64) << 16) | (nx as i64)) as LPARAM);
                    }
                    assert_step_matches_full(hwnd, &format!("sweep round={round} i={i} target={target:?}"));
                }
            }

            // 2) 移入按钮后立刻移出窗口（leave_action 尚处于渐出起始阶段）
            for _ in 0..4 {
                let (x, y) = {
                    let st = app().lock().unwrap();
                    let r = st.layout.download;
                    ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
                };
                SendMessageW(hwnd, WM_MOUSEMOVE, 0, (((y as i64) << 16) | (x as i64)) as LPARAM);
                clock.advance_ms(24);
                SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
                assert_step_matches_full(hwnd, "re-enter hover");
                // 移到非按钮区域再立刻 WM_MOUSELEAVE
                SendMessageW(hwnd, WM_MOUSEMOVE, 0, (((350i64) << 16) | (20i64)) as LPARAM);
                SendMessageW(hwnd, WM_MOUSELEAVE, 0, 0);
                clock.advance_ms(16);
                SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
                assert_step_matches_full(hwnd, "fast leave");
            }

            // 3) 推进 600ms 让所有过渡走完，检查所有按钮颜色精确回到初始值、动画状态清空
            for _ in 0..40 {
                clock.advance_ms(16);
                SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
                UpdateWindow(hwnd);
            }
            assert_step_matches_full(hwnd, "settled final");
            let final_scr = capture_screen(hwnd);
            for (i, &(x, y)) in pts.iter().enumerate() {
                let o = ((y * cw + x) * 4) as usize;
                let c = u32::from_le_bytes([final_scr[o], final_scr[o + 1], final_scr[o + 2], 0]);
                let exp = base_colors[i];
                assert_eq!(c, exp, "按钮采样点 ({x},{y}) 未恢复初始底色: got {c:#x}, expected {exp:#x}");
            }
            {
                let st = app().lock().unwrap();
                assert_eq!(st.hover_action, Action::None);
                assert_eq!(st.leave_action, Action::None);
                assert!(st.extra_leaves.is_empty());
                assert_eq!(st.press_action, Action::None);
            }
            KillTimer(hwnd, TIMER_HOVER);
            DestroyWindow(hwnd);
        }
    }

    #[test]
    fn dir_menu_press_and_expand_collapse_animation() {
        let _lock = UI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let clock = TestClockGuard::new(Instant::now());
            let hwnd = ui_test_window("WapngDirMenuAnimTest");
            let orig_dirs = app().lock().unwrap().recent_dirs.clone();
            seed_test_frames(48);
            {
                let mut st = app().lock().unwrap();
                st.recent_dirs = vec![
                    PathBuf::from("C:\\Users\\Madlife\\Pictures\\Export_A"),
                    PathBuf::from("D:\\Projects\\webp-frames\\Output_Dir_B"),
                    PathBuf::from("C:\\Temp\\PNG"),
                    PathBuf::from("E:\\Archive\\2026\\Selected\\Frames\\VeryLongExportFolderName"),
                ];
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            assert_step_matches_full(hwnd, "initial");
            let closed_layout = app().lock().unwrap().layout.clone();
            let dir_box = closed_layout.dir_box;
            let (bx, by) = ((dir_box.left + dir_box.right) / 2, (dir_box.top + dir_box.bottom) / 2);
            let lp = (((by as i64) & 0xFFFF) << 16) | ((bx as i64) & 0xFFFF);

            // 移到目录框并悬停稳定（开启路径 tooltip）
            SendMessageW(hwnd, WM_MOUSEMOVE, 0, lp as LPARAM);
            clock.advance_ms(600);
            SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
            assert_step_matches_full(hwnd, "hover dir_box");

            // 逐帧驱动一次完整打开，检查按压即时响应与展开动画终态
            SendMessageW(hwnd, WM_LBUTTONDOWN, 1, lp as LPARAM);
            {
                let st = app().lock().unwrap();
                assert_eq!(st.press_action, Action::DirBox, "按下目录框应立即进入按压状态");
                assert!(st.dir_menu_open, "点击目录框应立即切换菜单打开逻辑状态");
            }
            assert_step_matches_full(hwnd, "dir_box ldown immediate");
            SendMessageW(hwnd, WM_LBUTTONUP, 0, lp as LPARAM);
            for f in 1..=26 {
                clock.advance_ms(16);
                SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
                assert_step_matches_full(hwnd, &format!("open expand frame {f}"));
            }
            {
                let st = app().lock().unwrap();
                assert!(st.dir_menu_open);
                assert!(!st.dir_anim_active, "展开动画结束后 active 标志应清零");
                assert!((st.dir_menu_progress_at(anim_now()) - 1.0).abs() < 1e-6);
                assert_eq!(st.press_action, Action::None, "按压结束后 press_action 应清空");
                assert!((st.press_scale_at(Action::DirBox, anim_now()) - 1.0).abs() < 1e-6);
                // 动画结束后几何位置/尺寸与静态打开 layout 完全一致
                let l_static = compute_layout(
                    1224, 901, st.frames.len(), st.scroll, false, true, st.recent_dirs.len(),
                );
                assert_eq!(st.layout.dir_panel.left, l_static.dir_panel.left);
                assert_eq!(st.layout.dir_panel.top, l_static.dir_panel.top);
                assert_eq!(st.layout.dir_panel.right, l_static.dir_panel.right);
                assert_eq!(st.layout.dir_panel.bottom, l_static.dir_panel.bottom);
                // 命中测试语义保持：菜单打开时点击面板区域命中原有动作
                let row0 = l_static.dir_rows[0];
                assert_eq!(hit_action(&st.layout, row0.left + 30, (row0.top + row0.bottom) / 2), Action::DirPick(0));
            }

            // 收起动画（点击目录框关闭）+ 快速连续打断序列
            SendMessageW(hwnd, WM_LBUTTONDOWN, 1, lp as LPARAM);
            SendMessageW(hwnd, WM_LBUTTONUP, 0, lp as LPARAM);
            for f in 0..40 {
                clock.advance_ms(32);
                SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
                assert_step_matches_full(hwnd, &format!("interrupt/collapse frame {f}"));
                let is_open = app().lock().unwrap().dir_menu_open;
                if (f == 1 || f == 3) && !is_open {
                    // 收起中途再次点击打开
                    SendMessageW(hwnd, WM_LBUTTONDOWN, 1, lp as LPARAM);
                    SendMessageW(hwnd, WM_LBUTTONUP, 0, lp as LPARAM);
                    assert_step_matches_full(hwnd, &format!("re-open interrupt at frame {f}"));
                } else if f == 5 && is_open {
                    // 再次点击关闭（重复快速点击）
                    SendMessageW(hwnd, WM_LBUTTONDOWN, 1, lp as LPARAM);
                    SendMessageW(hwnd, WM_LBUTTONUP, 0, lp as LPARAM);
                    assert_step_matches_full(hwnd, "re-close interrupt at f=5");
                }
            }

            // 最终收起稳定：菜单关闭、几何与样式完全回到未打开基准、无动画残留
            for _ in 0..30 {
                clock.advance_ms(16);
                SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
                UpdateWindow(hwnd);
            }
            assert_step_matches_full(hwnd, "closed settled");
            {
                let st = app().lock().unwrap();
                assert!(!st.dir_menu_open);
                assert!(!st.dir_anim_active);
                assert!((st.dir_menu_progress_at(anim_now())).abs() < 1e-6);
                // 关闭且动画结束后，目录面板区域命中语义与未打开一致（不误拦卡片点击）
                let l_closed = compute_layout(1224, 901, st.frames.len(), st.scroll, false, false, st.recent_dirs.len());
                let mid_panel_y = (l_closed.dir_box.top - 40).max(l_closed.grid.top + 5);
                let expected_hit = hit_action(&l_closed, st.layout.dir_box.left + 40, mid_panel_y);
                assert_eq!(hit_action(&st.layout, st.layout.dir_box.left + 40, mid_panel_y), expected_hit);
            }
            // Escape 关闭（鼠标静止不动，验证定时器被正确启动并完整收起）
            SendMessageW(hwnd, WM_MOUSEMOVE, 0, lp as LPARAM);
            clock.advance_ms(600);
            SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
            SendMessageW(hwnd, WM_LBUTTONDOWN, 1, lp as LPARAM);
            SendMessageW(hwnd, WM_LBUTTONUP, 0, lp as LPARAM);
            for _ in 0..16 {
                clock.advance_ms(16);
                SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
            }
            SendMessageW(hwnd, WM_KEYDOWN, VK_ESCAPE as WPARAM, 0);
            for f in 0..14 {
                clock.advance_ms(16);
                SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
                assert_step_matches_full(hwnd, &format!("escape close frame {f}"));
            }
            assert!(!app().lock().unwrap().dir_menu_open);
            assert!(!app().lock().unwrap().dir_anim_active);

            // 再次打开后在菜单行文本 / 删除按钮 / 目录框之间连续移动悬停（不点击写盘按钮）
            SendMessageW(hwnd, WM_LBUTTONDOWN, 1, lp as LPARAM);
            SendMessageW(hwnd, WM_LBUTTONUP, 0, lp as LPARAM);
            clock.advance_ms(200);
            SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
            assert_step_matches_full(hwnd, "reopened before row hover");
            for step in 0..24 {
                let (mx, my) = {
                    let st = app().lock().unwrap();
                    match step % 4 {
                        0 => {
                            let r = st.layout.dir_rows[step % st.layout.dir_rows.len()];
                            (r.left + 60, (r.top + r.bottom) / 2)
                        }
                        1 => {
                            let r = st.layout.dir_deletes[(step / 4) % st.layout.dir_deletes.len()];
                            ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
                        }
                        2 => {
                            let r = st.layout.dir_box;
                            (r.left + 80, (r.top + r.bottom) / 2)
                        }
                        _ => (bx, by),
                    }
                };
                SendMessageW(hwnd, WM_MOUSEMOVE, 0, (((my as i64) << 16) | (mx as i64)) as LPARAM);
                clock.advance_ms(16);
                SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
                assert_step_matches_full(hwnd, &format!("menu row hover sweep step={step}"));
            }

            // 10 次密集连续点击目录框（间隔 16~48ms，无停顿连续打断开合），全程逐帧零像素差
            for c in 0..10 {
                SendMessageW(hwnd, WM_LBUTTONDOWN, 1, lp as LPARAM);
                SendMessageW(hwnd, WM_LBUTTONUP, 0, lp as LPARAM);
                assert_step_matches_full(hwnd, &format!("rapid click down {c}"));
                let delay = 16 + (c as u64 % 3) * 16;
                for t in (16..=delay).step_by(16) {
                    clock.advance_ms(t);
                    SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
                    assert_step_matches_full(hwnd, &format!("rapid click {c} tick +{t}ms"));
                }
            }
            for _ in 0..40 {
                clock.advance_ms(16);
                SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
            }
            assert_step_matches_full(hwnd, "after 10 rapid clicks settled");

            // 鼠标移出后按钮与目录框底色均恢复初始未悬停色
            SendMessageW(hwnd, WM_MOUSELEAVE, 0, 0);
            clock.advance_ms(600);
            SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
            assert_step_matches_full(hwnd, "leave after close");
            let final_scr = capture_screen(hwnd);
            let (cw, _ch) = client_size(hwnd);
            {
                let mut st = app().lock().unwrap();
                st.hover_action = Action::None;
                st.leave_action = Action::None;
                st.extra_leaves.clear();
                st.press_action = Action::None;
                st.press_release = None;
            }
            let base_init = {
                InvalidateRect(hwnd, std::ptr::null(), 0);
                UpdateWindow(hwnd);
                capture_screen(hwnd)
            };
            let (init_diff, _) = pixel_diff_count(&final_scr, &base_init, cw, client_size(hwnd).1);
            assert_eq!(init_diff, 0, "关闭菜单并移开鼠标后画面未精确回到初始未悬停状态");

            {
                let mut st = app().lock().unwrap();
                st.recent_dirs = orig_dirs;
                st.set_dir_menu(false);
                st.dir_anim_active = false;
                st.dir_anim_from = 0.0;
            }
            KillTimer(hwnd, TIMER_HOVER);
            DestroyWindow(hwnd);
        }
    }

    /// 连续多步局部重绘（全程不重置后缓冲）累积后的屏幕像素，必须与同状态全量重绘一致。
    #[test]
    fn no_reset_accumulated_partial_matches_full() {
        let _lock = UI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let hwnd = ui_test_window("WapngNoResetAccumTest");
            // 固定种子生成确定性交互序列（仅使用不写盘的内存安全动作）
            let steps: Vec<(u64, u32, i32, i32)> = {
                seed_test_frames(40);
                let mut seed: u64 = 0x9e3779b97f4a7c15;
                let mut v = Vec::new();
                for i in 0..180 {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    let kind = ((seed >> 32) % 10) as u32;
                    let dt = 8 + ((seed >> 40) % 48) as u64;
                    let (x, y) = {
                        let st = app().lock().unwrap();
                        let l = &st.layout;
                        let pool = [
                            l.select_all, l.select_none, l.combo, l.download, l.zip, l.dir_box, l.clear,
                        ];
                        match kind {
                            0..=3 => {
                                let r = pool[((seed >> 48) as usize) % pool.len()];
                                ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
                            }
                            4 => (l.dir_box.left + 30 + (i % 6) as i32 * 50, l.dir_box.top - 20),
                            5 => {
                                let r = l.card_rect((i % l.card_count.max(1)) as usize);
                                (r.left + 40, r.top + 30)
                            }
                            6 => {
                                if st.dir_menu_open && !l.dir_rows.is_empty() {
                                    let r = l.dir_rows[i % l.dir_rows.len()];
                                    (r.left + 40, (r.top + r.bottom) / 2)
                                } else {
                                    (l.dir_box.left + 60, l.dir_box.top + 10)
                                }
                            }
                            _ => (l.grid.left + 15, l.zone.top + 40),
                        }
                    };
                    v.push((dt, kind, x, y));
                }
                v
            };

            let run_prefix = |count: usize| -> (usize, (i32, i32, i32, i32)) {
                let base_t = Instant::now();
                {
                    let mut st = app().lock().unwrap();
                    st.dir_menu_open = false;
                    st.dir_anim_from = 0.0;
                    st.dir_anim_active = false;
                    st.combo_open = false;
                    st.scroll = 0;
                    st.set_hover(Action::None);
                    st.leave_action = Action::None;
                    st.extra_leaves.clear();
                    st.press_action = Action::None;
                    st.press_release = None;
                }
                let clock = TestClockGuard::new(base_t);
                seed_test_frames(40);
                InvalidateRect(hwnd, std::ptr::null(), 0);
                UpdateWindow(hwnd);

                for &(dt, kind, x, y) in steps.iter().take(count) {
                    clock.advance_ms(dt);
                    let lp = (((y as i64) & 0xFFFF) << 16) | ((x as i64) & 0xFFFF);
                    match kind {
                        0..=6 => {
                            SendMessageW(hwnd, WM_MOUSEMOVE, 0, lp as LPARAM);
                            SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
                        }
                        7 => {
                            SendMessageW(hwnd, WM_MOUSEMOVE, 0, lp as LPARAM);
                            let is_safe = {
                                let st = app().lock().unwrap();
                                matches!(hit_action(&st.layout, x, y), Action::DirBox | Action::SelectAll | Action::SelectNone)
                            };
                            if is_safe {
                                SendMessageW(hwnd, WM_LBUTTONDOWN, 1, lp as LPARAM);
                                SendMessageW(hwnd, WM_LBUTTONUP, 0, lp as LPARAM);
                            } else {
                                SendMessageW(hwnd, WM_MOUSELEAVE, 0, 0);
                            }
                        }
                        _ => {
                            SendMessageW(hwnd, WM_MOUSELEAVE, 0, 0);
                            SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
                        }
                    }
                    UpdateWindow(hwnd);
                }
                // 推进 640ms 让全部过渡进入饱和终态（此后插值不再随时间变化）
                for _ in 0..40 {
                    clock.advance_ms(16);
                    SendMessageW(hwnd, WM_TIMER, TIMER_HOVER as WPARAM, 0);
                    UpdateWindow(hwnd);
                }

                let (cw, ch) = client_size(hwnd);
                let part_scr = capture_screen(hwnd);
                let part_mdc = {
                    let st = app().lock().unwrap();
                    capture_hdc_bits(st.back.as_ref().unwrap().dc(), cw, ch)
                };
                drop(clock);
                InvalidateRect(hwnd, std::ptr::null(), 0);
                UpdateWindow(hwnd);
                let full_scr = capture_screen(hwnd);

                let (n1, _) = pixel_diff_count(&part_scr, &part_mdc, cw, ch);
                let (n2, b2) = pixel_diff_count(&part_scr, &full_scr, cw, ch);
                (n1 + n2, b2)
            };

            let (total_bad, tb) = run_prefix(steps.len());
            let mut info = format!("full run bad={total_bad} bbox={tb:?}");
            if total_bad > 0 {
                let (mut lo, mut hi) = (0usize, steps.len());
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let (b, _) = run_prefix(mid);
                    if b > 0 { hi = mid; } else { lo = mid + 1; }
                }
                info = format!("{info}; first failing prefix={lo}/{} last_step={:?}", steps.len(), steps[lo.saturating_sub(1)]);
            }
            {
                let mut st = app().lock().unwrap();
                st.dir_menu_open = false;
                st.dir_anim_active = false;
                st.dir_anim_from = 0.0;
                st.hover_action = Action::None;
                st.leave_action = Action::None;
                st.extra_leaves.clear();
                st.press_action = Action::None;
                st.press_release = None;
            }
            KillTimer(hwnd, TIMER_HOVER);
            DestroyWindow(hwnd);
            assert_eq!(total_bad, 0, "不重置后缓冲的多步局部重绘累积结果与全量不一致: {info}");
        }
    }

    #[test]
    fn localized_repaint_matches_full_repaint() {
        let _lock = UI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe fn capture_dib(back_dc: HDC, w: i32, h: i32) -> Vec<u8> {
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;
            let tmp_dc = CreateCompatibleDC(back_dc);
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(tmp_dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let prev = SelectObject(tmp_dc, bmp as HGDIOBJ);
            BitBlt(tmp_dc, 0, 0, w, h, back_dc, 0, 0, SRCCOPY);
            let slice = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
            SelectObject(tmp_dc, prev);
            DeleteObject(bmp);
            DeleteDC(tmp_dc);
            slice
        }

        unsafe {
            use std::time::Duration;
            let hinst = GetModuleHandleW(std::ptr::null());
            let class_name = wide("WapngDiffBenchWindow");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0, cbWndExtra: 0, hInstance: hinst,
                hIcon: std::ptr::null_mut(), hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(), lpszMenuName: std::ptr::null(),
                lpszClassName: class_name.as_ptr(),
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                0, class_name.as_ptr(), class_name.as_ptr(), WS_OVERLAPPEDWINDOW,
                0, 0, 1240, 940, std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            UpdateWindow(hwnd);

            {
                let mut st = app().lock().unwrap();
                st.reset();
                for i in 0..87 {
                    let w = 1200u32;
                    let h = 900u32;
                    let mut rgba = vec![0u8; (w * h * 4) as usize];
                    let col = [[230u8, 40, 40], [30, 170, 50], [40, 90, 230], [230, 180, 20]][i % 4];
                    for (px_i, px) in rgba.chunks_exact_mut(4).enumerate() {
                        let px_x = px_i % w as usize;
                        let px_y = px_i / w as usize;
                        let c = if px_x / 30 == px_y / 30 { [255, 255, 255] } else { col };
                        px.copy_from_slice(&[c[0], c[1], c[2], 255]);
                    }
                    let (tw, th, thumb) = make_thumb(&rgba, w, h);
                    st.frames.push(Frame {
                        no: (i + 1) as u32, delay_ms: 0, w, h,
                        rgba: Arc::from(rgba), thumb, tw, th, sel: i % 3 == 0,
                    });
                }
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            UpdateWindow(hwnd);

            let (cw, ch) = client_size(hwnd);
            let rounds_list = [0i32, 900, 1800, 2700];
            let actions = [
                Action::None, Action::SelectAll, Action::SelectNone, Action::Download,
                Action::Zip, Action::Combo, Action::DirBox, Action::Card(0), Action::Card(4),
            ];
            let mut seed: u64 = 12345;
            let mut bad_cases = 0;

            for &base_scroll in &rounds_list {
                {
                    let mut st = app().lock().unwrap();
                    st.scroll = base_scroll;
                    st.combo_open = false;
                    st.dir_menu_open = false;
                    st.bubble = None;
                    st.hover_action = Action::None;
                    st.leave_action = Action::None;
                    st.press_action = Action::None;
                    st.hover_dir_box = false;
                    st.hover_dir_item = None;
                    st.hover_dir_delete = None;
                    st.hover_dir_pick = false;
                    st.set_hover(Action::None);
                }
                InvalidateRect(hwnd, std::ptr::null(), 0);
                UpdateWindow(hwnd);

                for _step in 0..30 {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    let act = actions[((seed >> 32) as usize) % actions.len()];
                    let (mx, my) = {
                        let st = app().lock().unwrap();
                        match rect_for_action(&st.layout, act) {
                            Some(r) => ((r.left + r.right) / 2, (r.top + r.bottom) / 2),
                            None => (30, 300),
                        }
                    };
                    SendMessageW(hwnd, WM_MOUSEMOVE, 0, (((my & 0xFFFF) as LPARAM) << 16) | ((mx & 0xFFFF) as LPARAM));
                    UpdateWindow(hwnd);
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    if (seed >> 32) % 3 == 0 {
                        let delta: u16 = if (seed >> 40) % 2 == 0 { 120 } else { (-120i16) as u16 };
                        SendMessageW(hwnd, WM_MOUSEWHEEL, (delta as WPARAM) << 16, 0);
                        UpdateWindow(hwnd);
                    }
                }

                // 固定 hover 到稳态后执行最后一次局部重绘
                let (la, leave_old, press_old, la_l) = {
                    let mut st = app().lock().unwrap();
                    if st.hover_action != Action::None {
                        st.hover_since = Instant::now() - Duration::from_secs(5);
                    }
                    let leave_old = st.leave_action;
                    let press_old = st.press_action;
                    st.leave_action = Action::None;
                    st.press_action = Action::None;
                    (st.hover_action, leave_old, press_old, st.layout.clone())
                };
                invalidate_actions(hwnd, &la_l, &[la, leave_old, press_old]);
                UpdateWindow(hwnd);

                let buf_partial = {
                    let st = app().lock().unwrap();
                    capture_dib(st.back.as_ref().unwrap().dc(), cw, ch)
                };
                InvalidateRect(hwnd, std::ptr::null(), 0);
                UpdateWindow(hwnd);
                let buf_full = {
                    let st = app().lock().unwrap();
                    capture_dib(st.back.as_ref().unwrap().dc(), cw, ch)
                };

                let mut diff = 0i32;
                let (mut x0, mut y0, mut x1, mut y1) = (cw, ch, 0, 0);
                for y in 0..ch {
                    for x in 0..cw {
                        let o = ((y * cw + x) * 4) as usize;
                        let d = (buf_partial[o] as i32 - buf_full[o] as i32).abs().max(
                            (buf_partial[o + 1] as i32 - buf_full[o + 1] as i32).abs().max(
                                (buf_partial[o + 2] as i32 - buf_full[o + 2] as i32).abs()
                            )
                        );
                        if d > 16 {
                            diff += 1;
                            x0 = x0.min(x); x1 = x1.max(x); y0 = y0.min(y); y1 = y1.max(y);
                        }
                    }
                }
                if diff > 0 {
                    bad_cases += 1;
                }
            }

            {
                let mut st = app().lock().unwrap();
                st.reset();
                st.set_hover(Action::None);
            }
            DestroyWindow(hwnd);
            assert_eq!(bad_cases, 0, "局部重绘累积结果与同状态全量重绘不一致（存在残留或错绘）");
        }
    }

   #[test]
    fn rect_for_action_maps_controls() {
        let l = compute_layout(1240, 940, 12, 0, false, false, 0);
        assert!(rect_for_action(&l, Action::None).is_none());
        for a in [
            Action::Zone, Action::Clear, Action::SelectAll, Action::SelectNone,
            Action::Combo, Action::Download, Action::Zip, Action::DirBox, Action::Card(0),
        ] {
            assert!(rect_for_action(&l, a).is_some(), "missing rect for {a:?}");
        }
        assert!(rect_for_action(&l, Action::Card(99)).is_none());
    }
}
