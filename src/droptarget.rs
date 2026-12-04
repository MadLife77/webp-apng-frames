//! 拖放接收：实现 OLE `IDropTarget`。
//!
//! # 为什么不直接用 `WM_DROPFILES`
//!
//! Windows 外壳（资源管理器、浏览器、其它应用）把文件拖到一个应用上时，
//! 走的是 **OLE 拖放协议**：外壳调用窗口注册的 `IDropTarget` 接口里的
//! `DragEnter / DragOver / Drop`，**不会**发 `WM_DROPFILES`。
//!
//! 这正是「鼠标拖到窗口上变成禁止标识符」的真正原因：
//! 窗口只调用了 `DragAcceptFiles`（旧式路径的开关），
//! 却**没有**注册 `IDropTarget`，外壳找不到能接收拖放的接口，
//! 于是把光标显示成禁止符。
//!
//! # 之前那版为什么不对
//!
//! 上一版代码定义了 `WM_DRAGENTER = 0x0213` / `WM_DRAGLEAVE = 0x0214`
//! 并在窗口过程里处理它们。这两个常量在 Windows 里**并不存在** ——
//! 真实取值是 `WM_NEXTMENU = 0x0213` 与 `WM_SIZING = 0x0214`（见 winuser.h）。
//! 也就是说那两条分支**劫持了「下一个菜单」和「正在调整窗口大小」消息**：
//! 既没让拖放工作，还破坏了窗口缩放。
//!
//! 本实现走标准 OLE 拖放：注册 `IDropTarget`，在 `DragEnter` 里返回
//! `DROPEFFECT_COPY`（光标显示复制箭头而非禁止符），在 `Drop` 里
//! 取出文件路径交给上层。

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};
use std::sync::Mutex;

use windows_sys::core::{IUnknown_Vtbl, GUID, HRESULT};
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL};
use windows_sys::Win32::System::Ole::{
    OleInitialize, OleUninitialize, RegisterDragDrop, RevokeDragDrop, DROPEFFECT_COPY,
    DROPEFFECT_NONE,
};
use windows_sys::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// `CF_HDROP`（剪贴板格式号，见 winuser.h）
const CF_HDROP: u16 = 15;

/// `S_OK`
const S_OK: HRESULT = 0;
/// `E_NOINTERFACE`
const E_NOINTERFACE: HRESULT = 0x8000_0402u32 as HRESULT;

/// `IID_IUnknown`
const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
/// `IID_IDropTarget` = 0000011e-0000-0000-C000-000000000046
const IID_IDROPTARGET: GUID = GUID::from_u128(0x0000011e_0000_0000_c000_000000000046);

/// 窗口侧回调：文件已放下。
pub type DropCallback = extern "system" fn(hwnd: HWND);

/// 自定义消息：拖放完成后通知窗口去取文件。
pub const WM_APP_DROP: u32 = WM_APP + 3;
/// 自定义消息：拖放离开窗口。
pub const WM_APP_DRAG_LEAVE: u32 = WM_APP + 4;
/// 自定义消息：鼠标正拖着文件悬停在窗口上。
pub const WM_APP_DRAG_OVER: u32 = WM_APP + 5;

/// `IDropTarget` 虚表。
///
/// 顺序必须严格按 COM 规范：`IUnknown` 的三个方法在前，
/// 然后是 `IDropTarget` 的四个方法。
#[repr(C)]
struct DropTargetVtbl {
    base: IUnknown_Vtbl,
    /// DragEnter(pDataObject, pDropEffect, pt, pEffect)
    drag_enter: unsafe extern "system" fn(
        this: *mut c_void,
        pdata: *mut c_void,
        peffect: *mut u32,
        pt: *const POINT,
        peffect_out: *mut u32,
    ) -> HRESULT,
    /// DragOver(pDropEffect, pt, pEffect)
    drag_over: unsafe extern "system" fn(
        this: *mut c_void,
        peffect: *mut u32,
        pt: *const POINT,
        peffect_out: *mut u32,
    ) -> HRESULT,
    /// DragLeave()
    drag_leave: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
    /// Drop(pDataObject, pDropEffect, pt, pEffect)
    /// （不能叫 `drop`：那会遮蔽 `std::mem::drop`）
    drop_files: unsafe extern "system" fn(
        this: *mut c_void,
        pdata: *mut c_void,
        peffect: *mut u32,
        pt: *const POINT,
        peffect_out: *mut u32,
    ) -> HRESULT,
}

/// `IDataObject` 虚表（这里只用到 `GetData`）。
#[repr(C)]
struct DataObjectVtbl {
    base: IUnknown_Vtbl,
    get_data: unsafe extern "system" fn(
        this: *mut c_void,
        pformatetc: *const FORMATETC,
        pstgm: *mut STGMEDIUM,
    ) -> HRESULT,
}

/// 拖放目标实例（带引用计数）。
#[repr(C)]
struct DropTargetImpl {
    lp_vtbl: *const DropTargetVtbl,
    ref_count: u32,
}

/// 全局状态：COM 回调没有额外上下文，只能用静态变量传递。
///
/// 用 @@AtomicUsize@@ 存函数指针 / 句柄，避免 `static mut` 的别名问题
/// （Rust 2024 起 `static_mut_refs` 是硬错误）。
static DROP_CALLBACK: AtomicUsize = AtomicUsize::new(0);
static DROP_HWND: AtomicIsize = AtomicIsize::new(0);
/// 是否由本模块成功调用了 @@OleInitialize@@（决定是否要 @@OleUninitialize@@）。
static OLE_INITIALIZED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// 等待窗口处理的文件列表（只在 UI 线程读写，用 Mutex 保护）。
static PENDING_DROP: Mutex<Option<Vec<PathBuf>>> = Mutex::new(None);

static DROP_TARGET_VTBL: DropTargetVtbl = DropTargetVtbl {
    base: IUnknown_Vtbl {
        QueryInterface: query_interface,
        AddRef: add_ref,
        Release: release,
    },
    drag_enter: drag_enter,
    drag_over: drag_over,
    drag_leave: drag_leave,
    drop_files: drop_files,
};

/// 取当前注册的窗口句柄。
fn current_hwnd() -> HWND {
    DROP_HWND.load(Ordering::Relaxed) as HWND
}

/// 取当前注册的回调。
fn current_callback() -> Option<DropCallback> {
    let p = DROP_CALLBACK.load(Ordering::Relaxed);
    if p == 0 {
        None
    } else {
        // SAFETY: 存进去的是同一个函数指针，取回来类型一致
        Some(unsafe { std::mem::transmute::<usize, DropCallback>(p) })
    }
}

/// 比较两个 `GUID` 是否相同（windows-sys 的 GUID 没实现 PartialEq）。
fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1
        && a.data2 == b.data2
        && a.data3 == b.data3
        && a.data4 == b.data4
}

unsafe extern "system" fn query_interface(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe {
        if out.is_null() {
            return E_NOINTERFACE;
        }
        *out = std::ptr::null_mut();
        if iid.is_null() {
            return E_NOINTERFACE;
        }
        if guid_eq(&*iid, &IID_IUNKNOWN) || guid_eq(&*iid, &IID_IDROPTARGET) {
            *out = this;
            add_ref(this);
            return S_OK;
        }
        E_NOINTERFACE
    }
}

unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    unsafe {
        let obj = this as *mut DropTargetImpl;
        (*obj).ref_count += 1;
        (*obj).ref_count
    }
}

unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    unsafe {
        let obj = this as *mut DropTargetImpl;
        (*obj).ref_count -= 1;
        let left = (*obj).ref_count;
        if left == 0 {
            std::mem::drop(Box::from_raw(obj));
        }
        left
    }
}

/// 从 `IDataObject` 取 CF_HDROP 数据。
///
/// 返回的 `HDROP` 交给调用方用 `DragFinish` 释放。
unsafe fn hdrop_from_data_object(pdata: *mut c_void) -> Option<HDROP> {
    unsafe {
        if pdata.is_null() {
            return None;
        }
        let vtbl = *(pdata as *const *const DataObjectVtbl);
        let get_data = (*vtbl).get_data;
        let formatetc = FORMATETC {
            cfFormat: CF_HDROP,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT,
            lindex: -1,
            tymed: TYMED_HGLOBAL as u32,
        };
        let mut stg: STGMEDIUM = std::mem::zeroed();
        let hr = get_data(
            pdata,
            &formatetc as *const FORMATETC,
            &mut stg as *mut STGMEDIUM,
        );
        if hr < 0 {
            return None;
        }
        let hglobal = stg.u.hGlobal;
        if hglobal.is_null() {
            return None;
        }
        Some(hglobal as HDROP)
    }
}

/// 探测数据对象里有没有文件（决定光标显示复制还是禁止）。
unsafe fn has_files(pdata: *mut c_void) -> bool {
    unsafe {
        let Some(hdrop) = hdrop_from_data_object(pdata) else {
            return false;
        };
        let count = DragQueryFileW(hdrop, 0xFFFFFFFF, std::ptr::null_mut(), 0);
        DragFinish(hdrop);
        count != 0 && count != u32::MAX
    }
}

/// 从 `HDROP` 里取出所有文件路径。
unsafe fn dropped_files(hdrop: HDROP) -> Vec<PathBuf> {
    unsafe {
        let mut out = Vec::new();
        let mut index = 0u32;
        loop {
            let len = DragQueryFileW(hdrop, index, std::ptr::null_mut(), 0);
            if len == 0 || len == u32::MAX {
                break;
            }
            let mut buf = vec![0u16; len as usize + 1];
            let got = DragQueryFileW(hdrop, index, buf.as_mut_ptr(), buf.len() as u32);
            if got == 0 || got == u32::MAX {
                index += 1;
                continue;
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            if end > 0 {
                out.push(PathBuf::from(String::from_utf16_lossy(&buf[..end])));
            }
            index += 1;
        }
        out
    }
}

unsafe extern "system" fn drag_enter(
    _this: *mut c_void,
    pdata: *mut c_void,
    _peffect: *mut u32,
    _pt: *const POINT,
    peffect_out: *mut u32,
) -> HRESULT {
    unsafe {
        if peffect_out.is_null() {
            return E_NOINTERFACE;
        }
        // 返回「复制」=> 光标显示复制箭头，而不是禁止符
        *peffect_out = if has_files(pdata) {
            DROPEFFECT_COPY
        } else {
            DROPEFFECT_NONE
        };
        // 通知窗口：鼠标正拖着文件悬停在窗口上（用于高亮上传区）
        let hwnd = current_hwnd();
        if !hwnd.is_null() {
            PostMessageW(hwnd, WM_APP_DRAG_OVER, 0, 0);
        }
        S_OK
    }
}

unsafe extern "system" fn drag_over(
    _this: *mut c_void,
    _peffect: *mut u32,
    _pt: *const POINT,
    peffect_out: *mut u32,
) -> HRESULT {
    unsafe {
        if peffect_out.is_null() {
            return E_NOINTERFACE;
        }
        *peffect_out = DROPEFFECT_COPY;
        S_OK
    }
}

unsafe extern "system" fn drag_leave(_this: *mut c_void) -> HRESULT {
    unsafe {
        let hwnd = current_hwnd();
        if !hwnd.is_null() {
            PostMessageW(hwnd, WM_APP_DRAG_LEAVE, 0, 0);
        }
    }
    S_OK
}

unsafe extern "system" fn drop_files(
    _this: *mut c_void,
    pdata: *mut c_void,
    _peffect: *mut u32,
    _pt: *const POINT,
    _peffect_out: *mut u32,
) -> HRESULT {
    unsafe {
        let hwnd = current_hwnd();
        let Some(hdrop) = hdrop_from_data_object(pdata) else {
            return S_OK;
        };
        let files = dropped_files(hdrop);
        // HDROP 是外壳给的，必须释放，否则每次拖放泄漏一个 shell 对象
        DragFinish(hdrop);

        if hwnd.is_null() || files.is_empty() {
            return S_OK;
        }
        if let Ok(mut slot) = PENDING_DROP.lock() {
            *slot = Some(files);
        }
        if let Some(cb) = current_callback() {
            cb(hwnd);
        }
        S_OK
    }
}

/// 窗口侧回调：拖放完成，通知窗口处理待办列表。
pub extern "system" fn on_files_dropped(hwnd: HWND) {
    unsafe {
        PostMessageW(hwnd, WM_APP_DROP, 0, 0);
    }
}

/// 注册窗口的拖放目标。返回 true 表示注册成功。
pub unsafe fn register_drop_target(hwnd: HWND, cb: DropCallback) -> bool {
    unsafe {
        // RegisterDragDrop 的**前置条件**是调用线程已经进入 OLE/COM 单元。
        // 之前程序从未调用 OleInitialize，所以注册其实一直失败 ——
        // 窗口因此没有 IDropTarget，外壳只能显示「禁止」光标。
        // RPC_E_CHANGED_MODE (0x80010106) 表示别的组件已按另一种模式初始化过，
        // 这种情况也算可用（CoInitializeEx 通常已被调用）。
        let ole_hr = OleInitialize(std::ptr::null());
        OLE_INITIALIZED.store(ole_hr >= 0, Ordering::Relaxed);

        DROP_CALLBACK.store(cb as usize, Ordering::Relaxed);
        DROP_HWND.store(hwnd as isize, Ordering::Relaxed);

        let obj = Box::new(DropTargetImpl {
            lp_vtbl: &DROP_TARGET_VTBL,
            ref_count: 1,
        });
        let raw = Box::into_raw(obj) as *mut c_void;
        let hr = RegisterDragDrop(hwnd, raw);
        REGISTERED.store(raw as usize, Ordering::Relaxed);
        if hr < 0 {
            // 注册失败：回收对象，避免泄漏
            std::mem::drop(Box::from_raw(raw as *mut DropTargetImpl));
            return false;
        }
        true
    }
}

/// 注销拖放目标。
pub unsafe fn unregister_drop_target(hwnd: HWND) {
    unsafe {
        RevokeDragDrop(hwnd);
        DROP_HWND.store(0, Ordering::Relaxed);
        DROP_CALLBACK.store(0, Ordering::Relaxed);
        REGISTERED.store(0, Ordering::Relaxed);
        if OLE_INITIALIZED.swap(false, Ordering::Relaxed) {
            OleUninitialize();
        }
    }
}

/// 取走待处理的文件列表。
pub fn take_pending_drop() -> Option<Vec<PathBuf>> {
    PENDING_DROP.lock().ok().and_then(|mut s| s.take())
}

/// 已注册对象的裸指针（供协议层自测用）。
static REGISTERED: AtomicUsize = AtomicUsize::new(0);

/// 取回已注册的 @@IDropTarget@@ 裸指针（返回 @@None@@ 表示没注册成功）。
///
/// 用途：自动化测试可以直接按 COM 虚表调用 @@DragEnter / Drop@@，
/// 从而**不依赖人工鼠标拖拽**也能验证真实的外壳拖放路径。
pub fn registered_drop_target() -> Option<*mut c_void> {
    let p = REGISTERED.load(Ordering::Relaxed);
    if p == 0 {
        None
    } else {
        Some(p as *mut c_void)
    }
}
