//! Capture the taskbar position in the shell callback. GPUI opens and updates
//! the flyout outside that callback on its next tick.
use super::{Command, Menu};
use anyhow::{Result, bail, ensure};
use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::Cell, ptr};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        UI::{HiDpi::*, Shell::*, WindowsAndMessaging::*},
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

#[derive(Clone, Copy)]
pub(super) struct Anchor {
    point: POINT,
    work: RECT,
    overflow: Option<RECT>,
    dpi: u32,
}

impl Anchor {
    fn current() -> Option<Self> {
        unsafe {
            let mut point = POINT::default();
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetCursorPos(&mut point) == 0 {
                // The shell message still has a screen position if this
                // desktop no longer owns the pointer (e.g. session change).
                let pos = GetMessagePos();
                point.x = pos as i16 as i32;
                point.y = (pos >> 16) as i16 as i32;
            }
            let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return None;
            }
            let (mut dpi, mut y) = (96, 96);
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut y);

            // Position above the entire hidden-icons popup, not the selected
            // icon inside it. Explorer may dismiss that popup before our tick.
            let root = GetAncestor(WindowFromPoint(point), GA_ROOT);
            let mut name = [0; 96];
            let len = GetClassNameW(root, name.as_mut_ptr(), name.len() as i32);
            let mut rect = RECT::default();
            let overflow = (matches!(
                String::from_utf16_lossy(&name[..len as usize]).as_str(),
                "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland"
            ) && GetWindowRect(root, &mut rect) != 0)
                .then_some(rect);
            Some(Self {
                point,
                work: info.rcWork,
                dpi,
                overflow,
            })
        }
    }

    fn placement(self, width: i32, height: i32) -> (i32, i32, i32, i32) {
        let scale = |size| (size * self.dpi as i32 + 48) / 96;
        let (w, h, gap) = (scale(width), scale(height), scale(10));
        let (work, pt) = (self.work, self.point);
        let left = work.left + gap;
        let top = work.top + gap;
        let right = (work.right - gap - w).max(left);
        let bottom = (work.bottom - gap - h).max(top);
        let mut x = pt.x - w / 2;
        let mut y = if pt.y <= work.top { top } else { bottom };
        if let Some(rect) = self.overflow {
            let above = rect.top - gap - h;
            let below = rect.bottom + gap;
            if above >= top {
                y = above;
            } else if below <= bottom {
                y = below;
            } else {
                x = if rect.left - w - gap >= left {
                    rect.left - w - gap
                } else {
                    rect.right + gap
                };
            }
        } else if pt.x < work.left || pt.x >= work.right {
            y = pt.y - h / 2;
        }
        (x.clamp(left, right), y.clamp(top, bottom), w, h)
    }

    pub(super) fn show(self, w: &Window, width: i32, height: i32) -> Result<()> {
        let hwnd = hwnd(w)?;
        let (x, y, width, height) = self.placement(width, height);
        unsafe {
            // GPUI creates an overlapped tool window. Win32 adds a caption
            // frame even with no title bar, reducing the popup's client area.
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            SetWindowLongPtrW(hwnd, GWL_STYLE, ((style & !WS_CAPTION) | WS_POPUP) as isize);
            let corners = DWMWCP_ROUND;
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&corners as *const i32).cast(),
                size_of::<i32>() as u32,
            );
            ensure!(
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    width,
                    height,
                    SWP_SHOWWINDOW | SWP_NOOWNERZORDER | SWP_FRAMECHANGED
                ) != 0,
                "无法显示通知区域面板"
            );
            // A DPI change at unchanged physical size can skip WM_SIZE. GPUI
            // then keeps the hidden popup's logical size from the old DPI.
            let mut client = RECT::default();
            if GetClientRect(hwnd, &mut client) != 0 {
                let scale = GetDpiForWindow(hwnd) as f32 / 96.;
                let logical = w.bounds().size;
                if (logical.width.as_f32() * scale).round() as i32 != client.right
                    || (logical.height.as_f32() * scale).round() as i32 != client.bottom
                {
                    let dimensions = client.right | (client.bottom << 16);
                    SendMessageW(hwnd, WM_SIZE, SIZE_RESTORED as usize, dimensions as isize);
                }
            }
            SetForegroundWindow(hwnd);
        }
        Ok(())
    }
}

pub(super) fn dismiss(w: &Window) {
    if let Ok(hwnd) = hwnd(w) {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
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
            WM_RBUTTONUP => Anchor::current()
                .map(Command::Panel)
                .or_else(|| popup(hwnd, MENU.get())),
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

    pub(super) fn fallback(&self) {
        COMMAND.set(popup(self.0, MENU.get()));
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

#[cfg(test)]
pub(super) fn simulate_dpi_change(w: &Window) -> Anchor {
    let anchor = Anchor::current().unwrap();
    let handle = hwnd(w).unwrap();
    unsafe {
        let dpi = GetDpiForWindow(handle) as usize;
        let mut rect = RECT::default();
        GetWindowRect(handle, &mut rect);
        let change = |dpi: usize| {
            SendMessageW(
                handle,
                WM_DPICHANGED,
                dpi | dpi << 16,
                &rect as *const RECT as isize,
            );
        };
        change(dpi * 2);
        let mut client = RECT::default();
        GetClientRect(handle, &mut client);
        SendMessageW(
            handle,
            WM_SIZE,
            0,
            (client.right | client.bottom << 16) as isize,
        );
        change(dpi);
    }
    anchor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_clear_of_overflow_and_tracks_secondary_monitor_dpi() {
        let mut anchor = Anchor {
            point: POINT { x: -66, y: 993 },
            work: RECT {
                left: -1920,
                top: 0,
                right: 0,
                bottom: 1020,
            },
            overflow: None,
            dpi: 144,
        };
        let (x, y, w, h) = anchor.placement(364, 444);
        assert_eq!((w, h), (546, 666));
        assert_eq!((x + w, y + h), (-15, 1005));
        anchor.overflow = Some(RECT {
            left: -350,
            top: 790,
            right: -10,
            bottom: 1010,
        });
        let (x, y, w, h) = anchor.placement(364, 444);
        assert_eq!((x + w, y + h), (-15, 775));
        anchor.point = POINT { x: -1910, y: -10 };
        anchor.overflow = None;
        assert_eq!(anchor.placement(364, 444), (-1905, 15, 546, 666));
    }
}
