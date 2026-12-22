//! GDI 对象的 RAII 封装。
//!
//! 背景：本项目 v1.0 曾出现「DC 里残留错误的 GDI 对象，后续绘制/删除触发访问冲突」。
//! 根因是 SelectObject 的选入顺序与还原顺序不一致 —— 取回的旧对象必须严格逆序
//! 还原，而且被还原的对象在还原之前不能被 DeleteObject 删除。
//!
//! 这里把「选入 -> 还原 -> 删除」封装成 RAII 守卫：
//!   - 选入顺序由调用处决定，守卫按逆序（后进先出）自动还原；
//!   - 还原发生在 Drop 里且早于 DeleteObject，保证旧对象先回到 DC；
//!   - DeleteObject 只在对象已不在 DC 中时才执行。

use windows_sys::Win32::Graphics::Gdi::*;

/// GDI 对象创建失败时的哨兵值（HGDI_ERROR）。
/// windows-sys 没有该常量，按 Win32 约定定义为 -1。
const HGDI_ERROR: HGDIOBJ = usize::MAX as HGDIOBJ;

/// 判断一个 GDI 句柄是否无效。
#[inline]
pub fn is_invalid(obj: HGDIOBJ) -> bool {
    obj.is_null() || obj == HGDI_ERROR
}

/// GDI 选入守卫：持有一个被选入 DC 的 GDI 对象，并记住原来的对象。
/// Drop 时先还原旧对象、再删除新对象，避免 DC 残留错误对象。
pub struct Selected {
    hdc: HDC,
    /// 本守卫选入的对象，Drop 时删除；为空表示不删除（库存对象）。
    owned: HGDIOBJ,
    /// 选入前 DC 里的旧对象，还原时放回。
    previous: HGDIOBJ,
}

impl Selected {
    /// 把 obj 选入 hdc 并返回守卫。
    /// obj 必须由调用者拥有（随后会被 DeleteObject）。
    /// 选入失败时返回 Err，此时 obj 仍归调用者所有。
    pub unsafe fn new(hdc: HDC, obj: HGDIOBJ) -> Result<Self, ()> {
        let previous = SelectObject(hdc, obj);
        if is_invalid(previous) {
            return Err(());
        }
        Ok(Self {
            hdc,
            owned: obj,
            previous,
        })
    }

    /// 选入一个不属于本守卫、也不应被删除的对象（如 GetStockObject 的库存对象）。
    pub unsafe fn new_borrowed(hdc: HDC, obj: HGDIOBJ) -> Result<Self, ()> {
        let previous = SelectObject(hdc, obj);
        if is_invalid(previous) {
            return Err(());
        }
        Ok(Self {
            hdc,
            owned: std::ptr::null_mut(),
            previous,
        })
    }
}

impl Drop for Selected {
    fn drop(&mut self) {
        unsafe {
            // 先把旧对象放回 DC —— DC 必须先回到选入前的状态。
            if !self.previous.is_null() {
                SelectObject(self.hdc, self.previous);
            }
            // 只有当新对象已不在 DC 中时才能删除。
            if !self.owned.is_null() {
                DeleteObject(self.owned);
            }
        }
    }
}

/// 可删除的实心画刷守卫。
pub struct SolidBrush(HGDIOBJ);

impl std::fmt::Debug for SolidBrush {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SolidBrush").field("handle", &self.0).finish()
    }
}

impl SolidBrush {
    /// 新建实心画刷。创建失败返回 Err。
    pub fn new(color: u32) -> Result<Self, ()> {
        let br = unsafe { CreateSolidBrush(color) };
        if is_invalid(br) {
            return Err(());
        }
        Ok(Self(br))
    }

    /// 取出原始画刷句柄（供 FillRect 等直接接受 HBRUSH 的 API 使用）。
    pub fn as_raw(&self) -> HGDIOBJ {
        self.0
    }

    /// 选入 DC，返回守卫。失败时把画刷原样退回。
    pub unsafe fn select(self, hdc: HDC) -> Result<Selected, Self> {
        match Selected::new(hdc, self.0) {
            Ok(s) => {
                // 所有权已转移给 Selected（它负责 DeleteObject）。
                std::mem::forget(self);
                Ok(s)
            }
            Err(()) => Err(self),
        }
    }
}

impl Drop for SolidBrush {
    fn drop(&mut self) {
        // 未被 select 消费（例如直接交给 FillRect 用完就丢）时在此删除，避免句柄泄漏。
        if !self.0.is_null() {
            unsafe { DeleteObject(self.0) };
        }
    }
}

/// 可删除的画笔守卫。
pub struct GdiPen(HGDIOBJ);

impl std::fmt::Debug for GdiPen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GdiPen").field("handle", &self.0).finish()
    }
}

impl GdiPen {
    /// 新建画笔。创建失败返回 Err。
    pub fn new(style: i32, width: i32, color: u32) -> Result<Self, ()> {
        let pen = unsafe { CreatePen(style, width, color) };
        if is_invalid(pen) {
            return Err(());
        }
        Ok(Self(pen))
    }

    /// 选入 DC，返回守卫。失败时把画笔原样退回。
    pub unsafe fn select(self, hdc: HDC) -> Result<Selected, Self> {
        match Selected::new(hdc, self.0) {
            Ok(s) => {
                std::mem::forget(self);
                Ok(s)
            }
            Err(()) => Err(self),
        }
    }
}

impl Drop for GdiPen {
    fn drop(&mut self) {
        // 未被 select 消费时在此删除，避免句柄泄漏。
        if !self.0.is_null() {
            unsafe { DeleteObject(self.0) };
        }
    }
}

/// 取得 NULL_BRUSH（库存对象，不可删除）。
pub unsafe fn null_brush() -> HGDIOBJ {
    GetStockObject(NULL_BRUSH as i32) as HGDIOBJ
}

/// 取得 NULL_PEN（库存对象，不可删除）。
pub unsafe fn null_pen() -> HGDIOBJ {
    GetStockObject(NULL_PEN as i32) as HGDIOBJ
}

/// 字体守卫：把字体选入 DC，Drop 时还原。字体不删除（由 App 持有并复用）。
pub struct SelectedFont {
    hdc: HDC,
    previous: HGDIOBJ,
}

impl SelectedFont {
    /// 把字体选入 hdc，返回守卫。
    pub unsafe fn new(hdc: HDC, font: HGDIOBJ) -> Result<Self, ()> {
        let previous = SelectObject(hdc, font);
        if is_invalid(previous) {
            return Err(());
        }
        Ok(Self { hdc, previous })
    }
}

impl Drop for SelectedFont {
    fn drop(&mut self) {
        unsafe {
            if !self.previous.is_null() {
                SelectObject(self.hdc, self.previous);
            }
        }
    }
}

/// 位图守卫：位图被选入内存 DC，Drop 时先还原再删除。
/// 这是 v1.0 的泄漏点之一：位图若不还原就 DeleteObject，DC 里会残留野指针。
pub struct SelectedBitmap {
    hdc: HDC,
    bitmap: HGDIOBJ,
    previous: HGDIOBJ,
}

impl SelectedBitmap {
    /// 新建兼容 DC + 位图，并把位图选入 DC。
    /// 返回 (内存 DC, 位图守卫)；调用方绘制完成后 Drop 守卫并 DeleteDC。
    pub unsafe fn new(hdc: HDC, width: i32, height: i32) -> Result<(HDC, Self), ()> {
        if width <= 0 || height <= 0 {
            return Err(());
        }
        let mdc = CreateCompatibleDC(hdc);
        if mdc.is_null() {
            return Err(());
        }
        let bmp = CreateCompatibleBitmap(hdc, width, height);
        if is_invalid(bmp) {
            DeleteDC(mdc);
            return Err(());
        }
        let previous = SelectObject(mdc, bmp);
        if is_invalid(previous) {
            DeleteObject(bmp);
            DeleteDC(mdc);
            return Err(());
        }
        Ok((
            mdc,
            Self {
                hdc: mdc,
                bitmap: bmp,
                previous,
            },
        ))
    }

    /// 取得被选入的位图句柄（用于 BitBlt 源）。
    pub fn bitmap(&self) -> HGDIOBJ {
        self.bitmap
    }
}

impl Drop for SelectedBitmap {
    fn drop(&mut self) {
        unsafe {
            if !self.previous.is_null() {
                SelectObject(self.hdc, self.previous);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
        }
    }
}

/// 可跨帧复用的双缓冲后缓冲（内存 DC + 兼容位图）。
///
/// 只在窗口尺寸变化时重建，避免每次 `WM_PAINT` 都创建/销毁一张整窗位图。
pub struct BackBuffer {
    hdc: HDC,
    bitmap: HGDIOBJ,
    previous: HGDIOBJ,
    width: i32,
    height: i32,
}

impl BackBuffer {
    /// 新建内存 DC 与兼容位图，并把位图选入 DC。
    pub unsafe fn new(wnd_hdc: HDC, width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let hdc = CreateCompatibleDC(wnd_hdc);
        if hdc.is_null() {
            return None;
        }
        let bitmap = CreateCompatibleBitmap(wnd_hdc, width, height);
        if is_invalid(bitmap) {
            DeleteDC(hdc);
            return None;
        }
        let previous = SelectObject(hdc, bitmap);
        if is_invalid(previous) {
            DeleteObject(bitmap);
            DeleteDC(hdc);
            return None;
        }
        Some(Self {
            hdc,
            bitmap,
            previous,
            width,
            height,
        })
    }

    pub fn dc(&self) -> HDC {
        self.hdc
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }
}

impl Drop for BackBuffer {
    fn drop(&mut self) {
        unsafe {
            if !self.previous.is_null() {
                SelectObject(self.hdc, self.previous);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            DeleteDC(self.hdc);
        }
    }
}

/// 当前进程的 GDI 对象数与 USER 对象数（GetGuiResources）。
/// 用于回归测试断言「反复重绘 / 反复加载不会泄漏 GDI 资源」。
pub fn gui_resource_counts() -> (u32, u32) {
    unsafe {
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS, GR_USEROBJECTS,
        };
        let h = GetCurrentProcess();
        let gdi = GetGuiResources(h, GR_GDIOBJECTS);
        let user = GetGuiResources(h, GR_USEROBJECTS);
        (gdi, user)
    }
}
