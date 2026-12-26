//! A single Windows GPUI popup, created on demand, reused until the manager closes.
//! Only the main view samples the process and owns the queue and the gateway.
use super::*;
use gpui_kit::component::tooltip::Tooltip;
use std::collections::VecDeque;

#[cfg(test)]
mod tests;

const WIDTH: i32 = 364;
const HEIGHT: i32 = 444;
const SAMPLES: usize = 30;

#[derive(Default)]
pub(super) struct Panel {
    handle: Option<WindowHandle<Flyout>>,
    opening: bool,
    tick: i64,
    history: VecDeque<[f32; 4]>,
}

impl Panel {
    pub(super) fn sample(&mut self, tick: i64, values: [f32; 4]) {
        if tick == self.tick {
            return;
        }
        if tick < self.tick || tick - self.tick > 2 {
            self.history.clear();
        }
        self.tick = tick;
        if self.history.len() == SAMPLES {
            self.history.pop_front();
        }
        self.history.push_back(values);
    }

    pub(super) fn is_window(&self, handle: AnyWindowHandle) -> bool {
        self.handle
            .is_some_and(|h| AnyWindowHandle::from(h) == handle)
    }

    pub(super) fn toggle(&mut self, anchor: native::Anchor, cx: &mut Cx) {
        if self.opening {
            return;
        }
        if let Some(h) = self.handle
            && let Ok(Ok(())) = h.update(cx, |s, w, cx| s.toggle(anchor, w, cx))
        {
            return;
        }
        self.opening = true;
        let owner = cx.entity();
        let opts = options(cx);
        let opened = cx.open_window(opts, move |w, cx| cx.new(|cx| Flyout::new(&owner, w, cx)));
        cx.spawn(async move |owner, cx| {
            let result = opened.await;
            let _ = owner.update(cx, |manager, cx| {
                let panel = &mut manager.tray.panel;
                panel.opening = false;
                let result = result.and_then(|handle| {
                    panel.handle = Some(handle);
                    handle.update(cx, |s, w, cx| s.toggle(anchor, w, cx))?
                });
                if result.is_err()
                    && let Some(icon) = &manager.tray.icon
                {
                    icon.fallback();
                }
            });
        })
        .detach();
    }
}

fn options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(
            None,
            size(px(WIDTH as f32), px(HEIGHT as f32)),
            cx,
        )),
        kind: WindowKind::PopUp,
        titlebar: None,
        focus: false,
        show: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    }
}

struct Flyout {
    owner: WeakEntity<Manager>,
    focus: FocusHandle,
    shown: bool,
    dismissed: Option<Instant>,
}

impl Flyout {
    fn new(owner: &Entity<Manager>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_release_in(owner, w, |_, _, w, _| w.remove_window())
            .detach();
        cx.observe(owner, |s, _, cx| {
            if s.shown {
                cx.notify();
            }
        })
        .detach();
        cx.observe_window_activation(w, |s, w, _| {
            if s.shown && !w.is_window_active() {
                s.dismiss(w);
            }
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        Self {
            owner: owner.downgrade(),
            focus,
            shown: false,
            dismissed: None,
        }
    }

    fn toggle(
        &mut self,
        anchor: native::Anchor,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if self.shown {
            self.dismiss(w);
        } else if !self
            .dismissed
            .is_some_and(|t| t.elapsed() < Duration::from_millis(300))
        {
            // A second right-click can deactivate the popup before Explorer
            // sends its button-up message. Do not immediately reopen it.
            anchor.show(w, WIDTH, HEIGHT)?;
            self.shown = true;
            w.bounds_changed(cx);
            self.focus.focus(w, cx);
            cx.notify();
        }
        Ok(())
    }

    fn dismiss(&mut self, w: &Window) {
        self.shown = false;
        self.dismissed = Some(Instant::now());
        native::dismiss(w);
    }

    fn action(id: &'static str, command: Command, cx: &Context<Self>) -> Stateful<Div> {
        row()
            .id(id)
            .debug_selector(move || id.into())
            .cursor_pointer()
            .rounded(px(6.))
            .on_click(cx.listener(move |s, _, w, cx| {
                s.dismiss(w);
                let _ = s
                    .owner
                    .update(cx, |m, cx| m.defer_tray_command(command, cx));
            }))
    }
}

fn graph(values: Vec<f32>, color: u32, scale: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |area, _, w, _| {
            let peak = values.iter().copied().fold(scale.max(1.), f32::max);
            let last = area.right();
            let bottom = area.bottom() - px(1.5);
            let step = area.size.width / values.len().saturating_sub(1).max(1) as f32;
            let first = last - step * values.len().saturating_sub(1) as f32;
            let mut fill = PathBuilder::fill();
            let mut line = PathBuilder::stroke(px(1.5));
            fill.move_to(point(first, bottom));
            for (i, value) in values.iter().enumerate() {
                let y = bottom - (area.size.height - px(3.)) * (value / peak).clamp(0., 1.);
                let at = point(first + step * i as f32, y);
                if i == 0 {
                    line.move_to(at);
                } else {
                    line.line_to(at);
                }
                fill.line_to(at);
            }
            fill.line_to(point(last, bottom));
            fill.close();
            if let Ok(path) = fill.build() {
                w.paint_path(path, rgba((color << 8) | 0x27));
            }
            if let Ok(path) = line.build() {
                w.paint_path(path, rgb(color));
            }
        },
    )
    .w_full()
    .h(px(27.))
}

fn queue(manager: &Manager, p: Palette, en: bool) -> Div {
    let mut jobs: Vec<_> = manager
        .jobs
        .iter()
        .filter(|j| !j.status.finished())
        .collect();
    jobs.sort_by_key(|j| {
        (
            j.status == Status::Paused,
            j.status == Status::Queued,
            std::cmp::Reverse(j.speed),
        )
    });
    let mut content = col().w_full().child(
        row()
            .h(px(28.))
            .gap_2()
            .child(txt(if en { "Transfers" } else { "传输任务" }, 12., p.muted))
            .child(spacer())
            .child(txt(jobs.len().to_string(), 12., p.muted))
            .child(ico("chevron-right", 13., p.muted)),
    );
    if jobs.is_empty() {
        return content.child(
            row()
                .h(px(62.))
                .gap_2()
                .justify_center()
                .child(ico("inbox", 18., p.muted))
                .child(txt(
                    if en {
                        "No active transfers"
                    } else {
                        "当前无传输任务"
                    },
                    13.,
                    p.muted,
                )),
        );
    }
    for j in jobs.into_iter().take(2) {
        let (icon, color) = match j.direction {
            Direction::Download => ("arrow-down", p.accent),
            Direction::Upload => ("arrow-up", p.green),
            Direction::Import => ("cloud-download", p.accent),
        };
        let status = match j.status {
            Status::Paused => if en { "Paused" } else { "已暂停" }.to_owned(),
            Status::Queued => if en { "Queued" } else { "等待中" }.to_owned(),
            Status::Verifying => if en { "Verifying" } else { "校验中" }.to_owned(),
            _ => format!("{}/s", bytes(j.speed)),
        };
        content = content.child(
            row()
                .h(px(31.))
                .gap_2()
                .child(ico(icon, 15., color))
                .child(
                    txt(basename(&j.remote).to_owned(), 13., p.fg)
                        .min_w_0()
                        .flex_1(),
                )
                .child(strong(status, 12., p.fg).flex_none()),
        );
    }
    content
}

impl Render for Flyout {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let m = owner.read(cx);
        let p = m.pal(cx);
        let en = m.c.settings.english;
        let dark = cx.theme().is_dark();
        let tr = |zh: &'static str, en_text: &'static str| if en { en_text } else { zh };
        let colors = if dark {
            [0x4cdaff, 0x4ee0a1, 0xff85a8, 0xab9aff]
        } else {
            [0x007caa, 0x008258, 0xc43063, 0x6950bf]
        };
        let tile = |i: usize, icon: &'static str, title: &'static str, value: String| {
            let color = colors[i];
            let values = m.tray.panel.history.iter().map(|row| row[i]).collect();
            col()
                .h(px(91.))
                .flex_1()
                .min_w_0()
                .rounded(px(7.))
                .overflow_hidden()
                .bg(rgb(p.hover))
                .border_1()
                .border_color(rgb(p.line))
                .child(
                    row()
                        .pl(px(11.))
                        .mt(px(9.))
                        .gap(px(6.))
                        .child(ico(icon, 14., color))
                        .child(txt(title, 12., p.muted)),
                )
                .child(strong(value, 19., p.fg).ml(px(11.)).mt(px(2.)))
                .child(spacer())
                .child(graph(values, color, if i == 2 { 100. } else { 1. }))
        };
        let gateway = m.gateway.as_ref();
        let status = gateway.map_or_else(
            || tr("已停止", "Stopped").to_owned(),
            |g| format!("{} · {}", tr("运行中", "Running"), g.port()),
        );
        let icon_button = |id, command, icon, title: &'static str| {
            Self::action(id, command, cx)
                .size(px(34.))
                .justify_center()
                .hover(move |d| d.bg(rgb(p.light)))
                .tooltip(move |w, cx| Tooltip::new(title).build(w, cx))
                .child(ico(icon, 16., p.fg))
        };
        col()
            .size_full()
            .track_focus(&self.focus)
            .font_family(m.c.settings.font.clone())
            .text_size(px(13.))
            .text_color(rgb(p.fg))
            .bg(rgb(p.panel))
            .border_1()
            .border_color(rgb(p.line))
            .rounded(px(8.))
            .overflow_hidden()
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    s.dismiss(w);
                    cx.stop_propagation();
                }
            }))
            .child(
                row()
                    .h(px(60.))
                    .px(px(16.))
                    .gap(px(11.))
                    .flex_none()
                    .child(
                        row()
                            .size(px(28.))
                            .rounded(px(8.))
                            .justify_center()
                            .bg(rgb(p.accent))
                            .child(ico("layers", 19., p.on_accent)),
                    )
                    .child(
                        col()
                            .child(strong("ModelScope Manager", 14., p.fg))
                            .child(txt(concat!("v", env!("CARGO_PKG_VERSION")), 12., p.muted)),
                    ),
            )
            .child(
                col()
                    .px(px(12.))
                    .gap(px(8.))
                    .flex_none()
                    .child(
                        row()
                            .gap(px(8.))
                            .child(tile(
                                0,
                                "arrow-down-to-line",
                                tr("下载", "Download"),
                                format!("{}/s", bytes(m.down)),
                            ))
                            .child(tile(
                                1,
                                "arrow-up-from-line",
                                tr("上传", "Upload"),
                                format!("{}/s", bytes(m.up)),
                            )),
                    )
                    .child(
                        row()
                            .gap(px(8.))
                            .child(tile(
                                2,
                                "cpu",
                                tr("进程 CPU", "App CPU"),
                                format!("{:.1}%", m.cpu),
                            ))
                            .child(tile(
                                3,
                                "memory-stick",
                                tr("进程内存", "App memory"),
                                bytes(m.rss),
                            )),
                    ),
            )
            .child(
                Self::action("tray-transfers", Command::Page(3), cx)
                    .mx(px(12.))
                    .mt(px(7.))
                    .px(px(5.))
                    .hover(move |d| d.bg(rgb(p.hover)))
                    .child(queue(m, p, en)),
            )
            .child(
                row()
                    .mx(px(12.))
                    .h(px(39.))
                    .gap_2()
                    .child(
                        Self::action("tray-dav", Command::Page(6), cx)
                            .px(px(5.))
                            .h(px(31.))
                            .gap_2()
                            .flex_1()
                            .hover(move |d| d.bg(rgb(p.hover)))
                            .child(ico(
                                "network",
                                15.,
                                if gateway.is_some() { p.green } else { p.muted },
                            ))
                            .child(txt("WebDAV", 13., p.fg))
                            .child(spacer())
                            .child(txt(
                                status,
                                12.,
                                if gateway.is_some() { p.green } else { p.muted },
                            )),
                    )
                    .child(
                        Self::action("tray-gateway", Command::Gateway, cx)
                            .h(px(27.))
                            .px_3()
                            .bg(rgb(p.hover))
                            .hover(move |d| d.bg(rgb(p.light)))
                            .child(strong(
                                if gateway.is_some() {
                                    tr("关闭", "Stop")
                                } else {
                                    tr("开启", "Start")
                                },
                                12.,
                                p.accent,
                            )),
                    ),
            )
            .child(spacer())
            .child(
                row()
                    .h(px(54.))
                    .rounded_b(px(7.))
                    .px(px(12.))
                    .gap_1()
                    .flex_none()
                    .bg(rgb(p.hover))
                    .border_t_1()
                    .border_color(rgb(p.line))
                    .child(
                        Self::action("tray-open", Command::Restore, cx)
                            .h(px(32.))
                            .px_3()
                            .gap_2()
                            .bg(rgb(p.accent))
                            .hover(move |d| d.opacity(0.88))
                            .child(ico("panel-top", 15., p.on_accent))
                            .child(strong(tr("打开主窗口", "Open manager"), 13., p.on_accent)),
                    )
                    .child(spacer())
                    .child(icon_button(
                        "tray-queue",
                        Command::Page(3),
                        "arrow-down-up",
                        tr("传输列表", "Transfers"),
                    ))
                    .child(icon_button(
                        "tray-settings",
                        Command::Page(0),
                        "settings",
                        tr("设置", "Settings"),
                    ))
                    .child(icon_button(
                        "tray-quit",
                        Command::Exit,
                        "log-out",
                        tr("退出", "Quit"),
                    )),
            )
    }
}
