//! The subclass only handles shell notifications. GPUI receives the user's choice
//! on the next tick, outside the nested Win32 menu loop.
use super::{Command, Menu};
use anyhow::{Result, bail, ensure};
use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::Cell, ptr};
use windows_sys::{
    Win32::{
        Foundation::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

const CALLBACK: u32 = WM_APP + 0x265;
const ID: usize = 1;

// The app has one shell icon on its main UI thread. The callback never owns a
// pointer to GPUI state, including during Explorer restart or window teardown.
thread_local! {
    static MENU: Cell<Menu> = Cell::default();
    static COMMAND: Cell<Option<Command>> = const { Cell::new(None) };
}

fn hwnd(window: &Window) -> Result<HWND> {
    let handle =
        HasWindowHandle::window_handle(window).map_err(|_| anyhow::anyhow!("无法获取窗口句柄"))?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        bail!("无法获取窗口句柄");
    };
    Ok(handle.hwnd.get() as HWND)
}

fn copy_text(dst: &mut [u16], s: &str) {
    for (unit, value) in dst.iter_mut().zip(s.encode_utf16()) {
        *unit = value;
    }
    dst[dst.len() - 1] = 0;
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ID as u32,
        ..Default::default()
    }
}

fn add(hwnd: HWND) -> bool {
    let mut icon = data(hwnd);
    icon.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    icon.uCallbackMessage = CALLBACK;
    copy_text(&mut icon.szTip, "ModelScope Manager");
    // LoadIconW returns a shared resource. Icon #1 is embedded by manager.rc.
    unsafe {
        let instance = GetWindowLongPtrW(hwnd, GWLP_HINSTANCE) as HINSTANCE;
        icon.hIcon = LoadIconW(instance, 1usize as _);
        if icon.hIcon.is_null() {
            icon.hIcon = LoadIconW(ptr::null_mut(), IDI_APPLICATION);
        }
        !icon.hIcon.is_null() && Shell_NotifyIconW(NIM_ADD, &icon) != 0
    }
}

fn popup(hwnd: HWND, state: Menu) -> Option<Command> {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt) == 0 {
            return None;
        }
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        let item = |id, flags, text: &str| {
            let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
            AppendMenuW(menu, flags, id, wide.as_ptr());
        };
        item(
            1,
            MF_STRING | if state.gateway { MF_CHECKED } else { 0 },
            state.gateway_label(),
        );
        item(0, MF_GRAYED, &state.speed_label());
        item(0, MF_SEPARATOR, "");
        item(
            2,
            MF_STRING,
            if state.en {
                "Show ModelScope Manager"
            } else {
                "显示 ModelScope Manager"
            },
        );
        item(3, MF_STRING, if state.en { "Quit" } else { "退出" });
        SetForegroundWindow(hwnd);
        let selected = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            ptr::null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        match selected {
            1 => Some(Command::Gateway),
            2 => Some(Command::Restore),
            3 => Some(Command::Exit),
            _ => None,
        }
    }
}

unsafe extern "system" fn shell_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    created: usize,
) -> LRESULT {
    if msg == CALLBACK && wp == ID {
        let action = match lp as u32 {
            WM_LBUTTONDBLCLK | NIN_BALLOONUSERCLICK => Some(Command::Restore),
            WM_RBUTTONUP => popup(hwnd, MENU.get()),
            _ => None,
        };
        if action.is_some() {
            COMMAND.set(action);
        }
        return 0;
    }
    if msg as usize == created && !add(hwnd) {
        // Do not strand a hidden window if the shell cannot restore its icon.
        COMMAND.set(Some(Command::Unavailable));
    }
    if msg == WM_NCDESTROY {
        unsafe {
            RemoveWindowSubclass(hwnd, Some(shell_proc), id);
        }
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

pub(super) struct Icon(HWND);

impl Icon {
    pub(super) fn install(window: &Window) -> Result<Self> {
        let hwnd = hwnd(window)?;
        let created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        ensure!(
            created != 0
                && unsafe {
                    SetWindowSubclass(hwnd, Some(shell_proc), CALLBACK as usize, created as usize)
                        != 0
                },
            "无法监听通知区域消息"
        );
        COMMAND.set(None);
        let icon = Self(hwnd);
        ensure!(add(hwnd), "无法添加通知区域图标");
        Ok(icon)
    }

    pub(super) fn update(&self, menu: Menu) -> Option<Command> {
        MENU.set(menu);
        COMMAND.take()
    }

    pub(super) fn hide(&self, en: bool) -> Result<()> {
        let mut info = data(self.0);
        info.uFlags = NIF_INFO;
        info.dwInfoFlags = NIIF_INFO;
        info.Anonymous.uTimeout = 3000;
        copy_text(&mut info.szInfoTitle, "ModelScope Manager");
        copy_text(
            &mut info.szInfo,
            if en {
                "Transfers continue in the background. Double-click the tray icon to return."
            } else {
                "程序仍在通知区域运行，传输任务不会中断。双击图标可恢复窗口。"
            },
        );
        // Confirm the notification icon still exists before hiding the main window.
        ensure!(
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &info) != 0 } || add(self.0),
            "通知区域不可用"
        );
        ensure!(
            unsafe { ShowWindowAsync(self.0, SW_HIDE) != 0 },
            "无法隐藏窗口"
        );
        Ok(())
    }

    pub(super) fn restore(&self, window: &Window) {
        unsafe {
            ShowWindowAsync(
                self.0,
                if IsIconic(self.0) != 0 {
                    SW_RESTORE
                } else {
                    SW_SHOW
                },
            );
        }
        window.activate_window();
    }
}

pub(super) fn auxiliary(window: &Window, show: bool) -> bool {
    let Ok(hwnd) = hwnd(window) else { return false };
    unsafe {
        (show || IsWindowVisible(hwnd) != 0)
            && ShowWindowAsync(hwnd, if show { SW_SHOWNA } else { SW_HIDE }) != 0
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        unsafe {
            RemoveWindowSubclass(self.0, Some(shell_proc), CALLBACK as usize);
            Shell_NotifyIconW(NIM_DELETE, &data(self.0));
        }
        COMMAND.set(None);
    }
}
