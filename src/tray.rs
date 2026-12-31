use super::*;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
};

#[cfg(windows)]
mod native;
#[cfg(target_os = "linux")]
#[path = "tray/linux.rs"]
mod native;
#[cfg(windows)]
mod panel;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CloseBehavior {
    #[default]
    Ask,
    Tray,
    Close,
}

impl CloseBehavior {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Tray => "tray",
            Self::Close => "close",
        }
    }
}

#[derive(Clone, Copy)]
enum Command {
    Restore,
    #[cfg(windows)]
    Panel(native::Anchor),
    #[cfg(windows)]
    Page(i32),
    Gateway,
    Exit,
    Unavailable,
}

#[derive(Default, Clone, Copy)]
struct Menu {
    en: bool,
    gateway: bool,
    active: bool,
    up: u64,
    down: u64,
}

impl Menu {
    fn gateway_label(self) -> &'static str {
        match (self.en, self.gateway) {
            (true, true) => "WebDAV running   ·   Stop",
            (true, false) => "WebDAV stopped   ·   Start",
            (false, true) => "WebDAV 监听已开启   ·   关闭",
            (false, false) => "WebDAV 监听已关闭   ·   开启",
        }
    }

    fn speed_label(self) -> String {
        if self.active {
            format!("↑ {}/s    ↓ {}/s", bytes(self.up), bytes(self.down))
        } else if self.en {
            "No active transfers".into()
        } else {
            "当前无任务".into()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prompt {
    Choose,
    Confirm,
}

pub(super) struct Tray {
    main: AnyWindowHandle,
    icon: Option<native::Icon>,
    #[cfg(windows)]
    panel: panel::Panel,
    hidden: Vec<AnyWindowHandle>,
    prompt: Option<Prompt>,
    remember: bool,
    error: bool,
}

impl Tray {
    pub(super) fn new(w: &Window, cx: &Cx) -> Self {
        let owner = cx.weak_entity();
        w.on_window_should_close(cx, move |window, cx| {
            owner
                .update(cx, |s, cx| s.request_close(window, cx))
                .unwrap_or(true)
        });
        Self {
            main: w.window_handle(),
            icon: None,
            #[cfg(windows)]
            panel: panel::Panel::default(),
            hidden: vec![],
            prompt: None,
            remember: false,
            error: false,
        }
    }

    pub(super) fn asking(&self) -> bool {
        self.prompt.is_some()
    }

    #[cfg(windows)]
    pub(super) fn start_background(&mut self, w: &Window) {
        match native::Icon::install(w) {
            Ok(icon) => self.icon = Some(icon),
            Err(_) => {
                native::auxiliary(w, true);
            }
        }
    }

    fn hide(&mut self, w: &Window, menu: Menu, cx: &mut Cx) -> Result<()> {
        if self.icon.is_none() {
            self.icon = Some(native::Icon::install(w)?);
        }
        let icon = self.icon.as_ref().unwrap();
        icon.update(menu);
        icon.hide(menu.en)?;
        #[cfg(target_os = "linux")]
        w.minimize_window();
        for other in cx
            .windows()
            .into_iter()
            .filter(|handle| *handle != self.main)
        {
            #[cfg(windows)]
            if self.panel.is_window(other) {
                continue;
            }
            if other
                .update(cx, |_, w, _| native::auxiliary(w, false))
                .unwrap_or(false)
            {
                self.hidden.push(other);
            }
        }
        Ok(())
    }

    fn show(&mut self, w: &Window, cx: &mut Cx) {
        for other in self.hidden.drain(..) {
            let _ = other.update(cx, |_, w, _| native::auxiliary(w, true));
        }
        if let Some(icon) = &self.icon {
            icon.restore(w);
        }
    }
}

fn active(status: Status) -> bool {
    matches!(status, Status::Queued | Status::Running | Status::Verifying)
}

impl Manager {
    fn menu(&self) -> Menu {
        Menu {
            en: self.c.settings.english,
            gateway: self.gateway.is_some(),
            active: self.jobs.iter().any(|j| active(j.status)),
            up: self.up,
            down: self.down,
        }
    }

    pub(super) fn poll_tray(&mut self, cx: &mut Cx) {
        #[cfg(windows)]
        self.tray.panel.sample(
            self.last_tick,
            [
                self.down as f32,
                self.up as f32,
                self.cpu as f32,
                self.rss as f32,
            ],
        );
        let Some(icon) = &self.tray.icon else { return };
        let Some(action) = icon.update(self.menu()) else {
            return;
        };
        self.defer_tray_command(action, cx);
    }

    fn defer_tray_command(&self, action: Command, cx: &mut Cx) {
        let main = self.tray.main;
        let owner = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, w, cx| {
                let _ = owner.update(cx, |s, cx| s.tray_command(action, w, cx));
            });
        });
    }

    fn tray_command(&mut self, action: Command, w: &mut Window, cx: &mut Cx) {
        match action {
            Command::Restore => self.tray.show(w, cx),
            #[cfg(windows)]
            Command::Panel(anchor) => self.tray.panel.toggle(anchor, cx),
            #[cfg(windows)]
            Command::Page(page) => {
                self.tray.show(w, cx);
                if self.form.is_none() && !self.tray.asking() {
                    self.go(page);
                    self.focus.focus(w, cx);
                }
            }
            Command::Unavailable => {
                self.tray.show(w, cx);
                self.tray.icon.take();
                self.error(anyhow::anyhow!("通知区域不可用，已恢复主窗口"));
            }
            Command::Gateway => {
                if self.form.is_none() && !self.tray.asking() {
                    self.dispatch("gateway", w, cx);
                }
                if self.form.is_some() || self.tray.asking() || self.failure {
                    self.tray.show(w, cx);
                }
            }
            Command::Exit => {
                self.tray.remember = false;
                if self.try_exit(false, w, cx) {
                    w.remove_window();
                }
            }
        }
        cx.notify();
    }

    // Let Windows finish a direct close. Button and tray actions remove the GPUI
    // window explicitly, without sending another WM_CLOSE or restarting the prompt.
    fn request_close(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        if self.tray.asking() {
            return false;
        }
        self.tray.remember = false;
        self.tray.error = false;
        match self.c.settings.close_behavior {
            CloseBehavior::Ask => self.ask_close(Prompt::Choose, w, cx),
            CloseBehavior::Tray => self.minimize_to_tray(w, cx),
            CloseBehavior::Close => return self.try_exit(false, w, cx),
        }
        false
    }

    fn ask_close(&mut self, prompt: Prompt, w: &mut Window, cx: &mut Cx) {
        self.popup = None;
        self.column_menu = false;
        self.tray.prompt = Some(prompt);
        self.focus.focus(w, cx);
        cx.notify();
    }

    pub(super) fn cancel_close(&mut self, w: &mut Window, cx: &mut Cx) {
        self.tray.prompt = None;
        self.tray.remember = false;
        if let Some((_, first)) = self.form.as_ref().and_then(|f| f.fields.first()) {
            first.update(cx, |input, cx| input.focus(w, cx));
        } else {
            self.focus.focus(w, cx);
        }
        cx.notify();
    }

    fn remember_close(&mut self, behavior: CloseBehavior) {
        if self.tray.remember {
            self.c.settings.close_behavior = behavior;
            self.save();
            self.tray.remember = false;
        }
    }

    fn minimize_to_tray(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Err(e) = self.tray.hide(w, self.menu(), cx) {
            self.error(e);
            self.tray.error = true;
            self.ask_close(Prompt::Choose, w, cx);
            return;
        }
        self.remember_close(CloseBehavior::Tray);
        self.cancel_close(w, cx);
    }

    fn try_exit(&mut self, confirmed: bool, w: &mut Window, cx: &mut Cx) -> bool {
        if !confirmed && (self.pending > 0 || self.queue.jobs().iter().any(|j| active(j.status))) {
            self.tray.show(w, cx);
            self.ask_close(Prompt::Confirm, w, cx);
            return false;
        }
        self.remember_close(CloseBehavior::Close);
        self.stop_services();
        true
    }

    pub(super) fn stop_services(&mut self) {
        self.tray.icon.take();
        self.queue.shutdown();
        self.drives.clear();
        self.gateway.take();
    }

    pub(super) fn close_overlay(&self, cx: &Cx) -> Div {
        let en = self.c.settings.english;
        let p = self.pal(cx);
        let confirm = self.tray.prompt == Some(Prompt::Confirm);
        let (title, body) = match (en, confirm) {
            (false, false) => (
                "关闭窗口",
                "关闭程序，还是最小化到通知区域？在后台运行时，传输任务和 WebDAV 服务会继续。",
            ),
            (true, false) => (
                "Close window",
                "Quit or minimize to the system tray? Transfers and WebDAV continue in the background.",
            ),
            (false, true) => (
                "任务正在进行",
                "退出会停止当前任务和 WebDAV 服务，传输队列和已有断点将保留。确定要退出吗？",
            ),
            (true, true) => (
                "Tasks in progress",
                "Quitting stops current tasks and WebDAV. The transfer queue and existing resume data will be kept. Quit now?",
            ),
        };
        let mut card = col()
            .w(px(460.))
            .p_5()
            .gap_4()
            .rounded_lg()
            .shadow_lg()
            .bg(rgb(p.panel))
            .child(strong(title, 17., p.fg))
            .child(div().text_size(px(14.)).text_color(rgb(p.fg)).child(body));
        if !confirm {
            card = card.child(
                Checkbox::new("close-remember")
                    .checked(self.tray.remember)
                    .label(if en {
                        "Remember my choice"
                    } else {
                        "记住我的选择"
                    })
                    .on_click(cx.listener(|s, checked, _, cx| {
                        s.tray.remember = *checked;
                        cx.notify();
                    })),
            );
            if self.tray.error {
                card = card.child(txt(
                    if en {
                        "System tray unavailable. The window remains open."
                    } else {
                        "通知区域不可用，已保留主窗口。"
                    },
                    13.,
                    p.red,
                ));
            }
        }
        let actions = row()
            .gap_2()
            .child(
                Button::new("close-exit")
                    .label(match (en, confirm) {
                        (false, true) => "停止任务并退出",
                        (false, false) => "关闭程序",
                        (true, true) => "Stop tasks and quit",
                        (true, false) => "Quit",
                    })
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if s.try_exit(confirm, w, cx) {
                            w.remove_window();
                        }
                    })),
            )
            .child(spacer())
            .child(
                Button::new("close-cancel")
                    .label(if en { "Cancel" } else { "取消" })
                    .on_click(cx.listener(|s, _, w, cx| s.cancel_close(w, cx))),
            )
            .when(!confirm, |d| {
                d.child(
                    Button::new("close-tray")
                        .primary()
                        .label(if en {
                            "Minimize to tray"
                        } else {
                            "最小化到通知区域"
                        })
                        .on_click(cx.listener(|s, _, w, cx| s.minimize_to_tray(w, cx))),
                )
            });
        row()
            .absolute()
            .inset_0()
            .occlude()
            .justify_center()
            .bg(rgba(0x0b142864))
            .child(card.child(actions))
    }
}
