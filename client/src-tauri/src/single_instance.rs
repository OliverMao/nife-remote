//! 单实例：不产生任何文件。
//!
//! Windows 用命名互斥量（内核对象），进程退出时自动释放，不会留下锁文件。
//! 重启程序前要先 [`release`] 放手里的锁：`app.restart()` 会先拉起新进程、后退出旧进程，
//! 锁不提前释放的话新进程会以为"已经有一个在运行"。

use std::sync::Mutex;

/// 本次运行持有的锁：放在静态里，[`release`] 才放手得了（进程退出时也会自动释放）
static GUARD: Mutex<Option<Guard>> = Mutex::new(None);

/// 已经有一个在运行（托盘里）：弹一句说明再退出。
///
/// 不做这个的话，双击图标会"什么都不发生"（看起来像闪退）—— 单实例的互斥量让新进程直接返回，
/// 用户看不到任何提示，就以为程序坏了。
pub fn show_already_running() {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
    use windows::core::HSTRING;
    let text = HSTRING::from(tr!(
        "Nife Remote 已经在运行：看屏幕右下角的托盘图标。",
        "Nife Remote is already running: look for its icon in the notification area."
    ));
    unsafe {
        MessageBoxW(
            None,
            &text,
            &HSTRING::from("Nife Remote"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

pub struct Guard {
    _handle: Owned,
}

/// `HANDLE` 是裸指针包装、默认不是 Send/Sync；锁只在进程生命周期里用，包一层即可
/// （和 `winsvc::service` 里的 `Owned` 同一个办法）
struct Owned(windows::Win32::Foundation::HANDLE);
unsafe impl Send for Owned {}
unsafe impl Sync for Owned {}

impl Drop for Guard {
    fn drop(&mut self) {
        // 关掉句柄才真正释放命名互斥量（进程退出时系统也会释放，这里是提前放）
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self._handle.0);
        }
    }
}

/// 拿到单实例锁。`false`：已经有一个在运行（见 [`show_already_running`]）
pub fn acquire() -> bool {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::w;

    unsafe {
        let Some(handle) = CreateMutexW(None, true, w!("Local\\Nife Remote.SingleInstance")).ok()
        else {
            return false;
        };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return false;
        }
        *GUARD.lock().unwrap() = Some(Guard { _handle: Owned(handle) });
        true
    }
}

/// 提前释放单实例锁（重启程序前用，见 `crate::restart_app`）
pub fn release() {
    if let Some(guard) = GUARD.lock().unwrap().take() {
        drop(guard);
    }
}