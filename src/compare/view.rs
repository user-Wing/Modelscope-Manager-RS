use super::*;
use crate::view::file_icon;
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::component::{
    scroll::{Scrollbar, ScrollbarMode},
    tooltip::Tooltip,
};

fn color(kind: Diff, p: Palette) -> u32 {
    match kind {
        Diff::Same => p.muted,
        Diff::Different | Diff::Conflict => p.red,
        Diff::Left => p.accent,
        Diff::Right => p.green,
        Diff::Unknown => p.fg,
    }
}

impl Manager {
    fn comparison_side(&self, side: usize, cx: &Cx) -> Div {
        let p = self.pal(cx);
        let label = if side == 0 { "左侧" } else { "右侧" };
        let location = self.compare.ends[side]
            .as_ref()
            .map(Location::label)
            .unwrap_or_else(|| "请选择目录".into());
        let tip = location.clone();
        col()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(
                row()
                    .gap_2()
                    .child(strong(label, 13., p.accent))
                    .child(spacer())
                    .child(self.btn(
                        "本地",
                        "folder-open",
                        ["cmp-local-l", "cmp-local-r"][side],
                        false,
                        cx,
                    ))
                    .child(self.btn(
                        "云端",
                        "cloud",
                        ["cmp-cloud-l", "cmp-cloud-r"][side],
                        false,
                        cx,
                    )),
            )
            .child(
                row()
                    .gap_1()
                    .px_2()
                    .h(px(30.))
                    .bg(rgb(p.panel))
                    .border_1()
                    .border_color(rgb(p.line))
                    .rounded_md()
                    .id(("compare-path", side))
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .child(txt(location, 12., p.fg).flex_1().min_w_0()),
            )
    }

    fn compare_cell(&self, pos: usize, i: usize, s: usize, p: Palette, cx: &Cx) -> Stateful<Div> {
        let ui = &self.compare;
        let r = &ui.result.as_ref().unwrap().rows[i];
        let selected = ui.selection.contains(&i);
        let mut cell = row()
            .id((if s == 0 { "cmp-left" } else { "cmp-right" }, i))
            .debug_selector(|| format!("cmp-cell-{s}-{i}"))
            .flex_1()
            .h_full()
            .min_w_0()
            .px_2()
            .gap_1()
            .when(selected, |el| p.selected_row(el))
            .when(!selected, |el| el.hover(move |d| d.bg(rgb(p.hover))))
            .when(selected && ui.side == s, |el| {
                el.border_l_2().border_color(rgb(p.accent))
            })
            .on_click(cx.listener(move |m, e: &ClickEvent, w, cx| {
                m.focus.focus(w, cx);
                let ui = &mut m.compare;
                ui.side = s;
                if e.modifiers().shift {
                    ui.selection = ui.visible[pos.min(ui.anchor)..=pos.max(ui.anchor)]
                        .iter()
                        .copied()
                        .collect();
                } else if e.modifiers().control {
                    if !ui.selection.remove(&i) {
                        ui.selection.insert(i);
                    }
                    ui.anchor = pos;
                } else {
                    ui.selection = BTreeSet::from([i]);
                    ui.anchor = pos;
                }
                if e.click_count() == 2 {
                    m.dispatch("cmp-open", w, cx)
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |m, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    m.focus.focus(w, cx);
                    let ui = &mut m.compare;
                    ui.side = s;
                    ui.sync_menu = false;
                    if !ui.selection.contains(&i) {
                        ui.selection = BTreeSet::from([i]);
                        ui.anchor = pos;
                    }
                    m.popup = Some(e.position);
                    cx.notify();
                }),
            );
        if let Some(f) = &r.sides[s] {
            let (icon, fg) = file_icon(f, p);
            let label = if ui.filter == 0 && self.compare_query.read(cx).value().trim().is_empty() {
                basename(&f.path)
            } else {
                &f.path
            };
            let path = f.path.clone();
            let time = local_time(&f.last_modified);
            cell = cell
                .when(
                    self.popup.is_none() && ui.panel.is_none() && ui.picker.is_none(),
                    |c| c.tooltip(move |w, cx| Tooltip::new(path.clone()).build(w, cx)),
                )
                .when(
                    ui.filter == 0 && self.compare_query.read(cx).value().trim().is_empty(),
                    |cell| {
                        let depth = r.key.split('/').count().saturating_sub(
                            ui.folder.split('/').count() + usize::from(!ui.folder.is_empty()),
                        );
                        let key = r.key.clone();
                        let expanded = ui.expanded.contains(&key);
                        let marker = div()
                            .ml(px(depth.min(10) as f32 * 14.))
                            .w(px(16.))
                            .flex_none();
                        if !f.is_dir {
                            return cell.child(marker);
                        }
                        cell.child(
                            marker
                                .id((if s == 0 { "expand-l" } else { "expand-r" }, i))
                                .debug_selector(|| format!("cmp-expand-{s}-{i}"))
                                .cursor_pointer()
                                .child(ico(
                                    if expanded {
                                        "chevron-down"
                                    } else {
                                        "chevron-right"
                                    },
                                    15.,
                                    p.fg,
                                ))
                                .on_click(cx.listener(move |m, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    let ui = &mut m.compare;
                                    if !ui.expanded.remove(&key) {
                                        ui.expanded.insert(key.clone());
                                    }
                                    let scroll = ui.scroll.clone();
                                    let selected = std::mem::take(&mut ui.selection);
                                    m.filter_comparison(cx);
                                    let ui = &mut m.compare;
                                    ui.scroll = scroll;
                                    ui.selection = ui
                                        .visible
                                        .iter()
                                        .copied()
                                        .filter(|i| selected.contains(i))
                                        .collect();
                                    ui.anchor = ui
                                        .visible
                                        .iter()
                                        .position(|i| ui.selection.contains(i))
                                        .unwrap_or(pos);
                                })),
                        )
                    },
                )
                .child(ico(icon, 15., fg))
                .child(
                    txt(
                        label,
                        12.,
                        if r.kind == Diff::Same {
                            p.fg
                        } else {
                            color(r.kind, p)
                        },
                    )
                    .min_w_0()
                    .flex_1(),
                )
                .child(
                    txt(
                        if f.is_dir {
                            String::new()
                        } else {
                            bytes(f.size)
                        },
                        11.,
                        p.muted,
                    )
                    .w(px(72.))
                    .text_right(),
                )
                .child(
                    txt(time.chars().take(16).collect::<String>(), 11., p.muted)
                        .w(px(102.))
                        .text_right(),
                );
        }
        cell
    }

    pub(crate) fn compare_view(&self, cx: &Cx) -> Div {
        let p = self.pal(cx);
        let ui = &self.compare;
        let mut tools = row()
            .gap_1()
            .flex_none()
            .child(self.btn("", "arrow-up", "cmp-up", false, cx))
            .child(self.btn("根目录", "", "cmp-root", false, cx))
            .child(
                div()
                    .min_w(px(85.))
                    .flex_1()
                    .child(Input::new(&self.compare_query).cleanable(true)),
            );
        for (i, label) in ["全部", "差异", "仅左", "仅右", "一致", "待校验"]
            .iter()
            .enumerate()
        {
            tools = tools.child(
                txt(*label, 12., if ui.filter == i { p.on_accent } else { p.fg })
                    .id(("cmp-filter", i))
                    .debug_selector(|| format!("cmp-filter-{i}"))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(ui.filter == i, |e| e.bg(rgb(p.accent)))
                    .when(ui.filter != i, |e| e.hover(move |e| e.bg(rgb(p.hover))))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.focus.focus(w, cx);
                        s.compare.filter = i;
                        s.filter_comparison(cx);
                    })),
            );
        }
        let mut view = col()
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_2()
            .child(
                row()
                    .flex_none()
                    .gap_3()
                    .child(self.comparison_side(0, cx))
                    .child(self.comparison_side(1, cx)),
            )
            .child(tools.child(self.btn("同步", "folder-sync", "cmp-sync", true, cx)));
        let Some(result) = &ui.result else {
            return view.child(
                col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(ico("git-compare", 38., p.accent))
                    .child(strong(
                        if ui.loading {
                            "正在读取两侧目录…"
                        } else if ui.ends.iter().all(Option::is_some) {
                            "暂时无法比较，请查看底部状态或重新选择目录。"
                        } else {
                            "分别为左侧和右侧选择本地或云端目录"
                        },
                        15.,
                        p.fg,
                    ))
                    .child(txt(
                        "按相对路径对齐。双击进入目录，右键比较内容、复制或同步。",
                        12.,
                        p.muted,
                    )),
            );
        };
        let header = || {
            row()
                .flex_1()
                .min_w_0()
                .px_2()
                .gap_1()
                .child(txt("名称", 12., p.muted).flex_1())
                .child(txt("大小", 12., p.muted).w(px(72.)).text_right())
                .child(txt("已修改", 12., p.muted).w(px(102.)).text_right())
        };
        let [same, diff, left, right, unknown, conflict] = result.counts;
        view=view.child(row().flex_none().gap_2()
            .child(txt(format!("/{}",ui.folder),12.,p.fg).flex_1().min_w_0())
            .child(txt(format!("一致 {same}   不同 {diff}   仅左 {left}   仅右 {right}   待校验 {unknown}   冲突 {conflict}"),12.,p.muted))
            .child(self.btn(if ui.fold_case{"忽略大小写"}else{"区分大小写"},"","cmp-align",false,cx)))
            .child(row().flex_none().bg(rgb(p.hover)).pr(px(14.)).h(px(28.)).child(header()).child(txt("状态",12.,p.muted).w(px(64.)).text_center()).child(header()));
        let mut list = col()
            .relative()
            .flex_1()
            .min_h_0()
            .border_1()
            .border_color(rgb(p.line))
            .id("cmp-body")
            .debug_selector(|| "cmp-body".into())
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|s, e: &MouseDownEvent, w, cx| {
                    s.focus.focus(w, cx);
                    s.compare.selection.clear();
                    s.compare.sync_menu = false;
                    s.compare.side = usize::from(e.position.x > w.viewport_size().width / 2.);
                    s.popup = Some(e.position);
                    cx.notify();
                }),
            );
        if ui.visible.is_empty() {
            list = list.child(row().justify_center().flex_1().child(txt(
                "当前范围没有匹配项",
                13.,
                p.muted,
            )));
        } else {
            list = list
                .child(
                    uniform_list(
                        "cmp-rows",
                        ui.visible.len(),
                        cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                            let ui = &s.compare;
                            let Some(result) = &ui.result else {
                                return vec![];
                            };
                            range
                                .map(|pos| {
                                    let i = ui.visible[pos];
                                    let r = &result.rows[i];
                                    let ignored = under(&ui.ignored, &r.key);
                                    row()
                                        .w_full()
                                        .h(px(30.))
                                        .pr(px(14.))
                                        .border_b_1()
                                        .border_color(rgb(p.line).opacity(0.4))
                                        .when(ignored, |el| el.opacity(0.6))
                                        .child(s.compare_cell(pos, i, 0, p, cx))
                                        .child(
                                            txt(
                                                if ignored { "忽略" } else { r.kind.label() },
                                                11.,
                                                color(r.kind, p),
                                            )
                                            .w(px(64.))
                                            .text_center(),
                                        )
                                        .child(s.compare_cell(pos, i, 1, p, cx))
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&ui.scroll)
                    .flex_1()
                    .min_h_0(),
                )
                .child(Scrollbar::vertical(&ui.scroll).mode(ScrollbarMode::Always));
        }
        view.child(list).child(
            row()
                .gap_2()
                .flex_none()
                .child(
                    txt(
                        if ui.busy {
                            "操作进行中…".into()
                        } else {
                            format!(
                                "显示 {} 项    已选 {}    已排除 {}    忽略 {}",
                                ui.visible.len(),
                                ui.selection.len(),
                                ui.excluded.len(),
                                ui.ignored.len()
                            )
                        },
                        12.,
                        p.muted,
                    )
                    .flex_1(),
                )
                .child(self.btn("重置筛选", "", "cmp-reset", false, cx))
                .child(self.btn("比较内容", "", "cmp-verify", false, cx))
                .child(self.btn("报告", "", "cmp-report", false, cx)),
        )
    }
    pub(crate) fn compare_menu(&self, at: Point<Pixels>, w: &Window, cx: &Cx) -> Div {
        let ui = &self.compare;
        let p = self.pal(cx);
        let side = ui.side;
        let left = side == 0;
        let single = ui
            .single()
            .ok()
            .and_then(|i| ui.result.as_ref()?.rows.get(i));
        let entry = single.and_then(|r| r.sides[side].as_ref());
        let paired = single.is_some_and(|r| !r.dir() && r.sides.iter().all(Option::is_some));
        let local = matches!(ui.ends[side], Some(Location::Local(_)));
        let writable = |s: usize| ui.ends[s].as_ref().is_some_and(Location::writable);
        let selected = !ui.selection.is_empty();
        let source = ui.result.as_ref().is_some_and(|r| {
            ui.selection
                .iter()
                .any(|&i| r.rows[i].sides[side].is_some())
        });
        let ready = ui.result.is_some() && !ui.busy;
        let mut items = if ui.sync_menu {
            vec![
                ("更新右侧", "cmp-update-r", "", writable(1)),
                ("更新左侧", "cmp-update-l", "", writable(0)),
                ("双向更新", "cmp-both", "", writable(0) && writable(1)),
                ("镜像到右侧", "cmp-mirror-r", "Ctrl+Shift+R", writable(1)),
                ("镜像到左侧", "cmp-mirror-l", "Ctrl+Shift+L", writable(0)),
            ]
        } else {
            vec![
                (
                    "打开",
                    "cmp-open",
                    "Enter",
                    entry.is_some() || single.is_some_and(Row::dir),
                ),
                (
                    "打开方式…",
                    "cmp-with",
                    "",
                    entry.is_some_and(|e| !e.is_dir),
                ),
                ("比较文件…", "cmp-diff", "F7", paired),
                (
                    "对齐方式",
                    "cmp-align",
                    if ui.fold_case {
                        "忽略大小写  F6"
                    } else {
                        "区分大小写  F6"
                    },
                    true,
                ),
                ("比较内容", "cmp-verify", "", true),
                (
                    if left {
                        "复制到右侧"
                    } else {
                        "复制到左侧"
                    },
                    if left { "cmp-copy-r" } else { "cmp-copy-l" },
                    if left { "Ctrl+R" } else { "Ctrl+L" },
                    source && writable(1 - side),
                ),
                (
                    if left {
                        "移动到右侧"
                    } else {
                        "移动到左侧"
                    },
                    "cmp-move",
                    "",
                    source && writable(side) && writable(1 - side),
                ),
                ("复制到文件夹…", "cmp-copy-to", "", source),
                ("移动到文件夹…", "cmp-move-to", "", source && writable(side)),
                (
                    "删除到回收站…",
                    "cmp-delete",
                    "Del",
                    source && writable(side),
                ),
                (
                    "重命名…",
                    "cmp-rename",
                    "F2",
                    entry.is_some() && writable(side),
                ),
                ("属性…", "cmp-properties", "", single.is_some()),
                (
                    "更新修改时间…",
                    "cmp-touch",
                    if local { "" } else { "云端由提交决定" },
                    local && entry.is_some_and(|f| !f.is_dir),
                ),
                ("排除选中项", "cmp-exclude", "", selected),
                ("新建文件夹…", "cmp-mkdir", "Ins", writable(side)),
                ("复制文件名", "cmp-name", "Ctrl+C", source),
                ("复制完整路径", "cmp-path", "", source),
                ("忽略 / 取消忽略", "cmp-ignore", "", selected),
                ("刷新选择内容", "cmp-refresh-selected", "Shift+F5", selected),
                ("刷新并重新比较", "cmp-refresh", "F5", true),
                ("比较报告…", "cmp-report", "", true),
                ("同步", "cmp-sync", "›", true),
                ("在资源管理器中定位", "cmp-reveal", "", entry.is_some()),
            ]
        };
        if !ui.sync_menu && local != matches!(ui.ends[1 - side], Some(Location::Local(_))) {
            items.push((
                "新增文件加入传输队列",
                if left { "cmp-queue-r" } else { "cmp-queue-l" },
                "",
                source && writable(1 - side),
            ));
        }
        let size = w.viewport_size();
        let height = px(items.len() as f32 * 26. + 38.).min(size.height - px(16.));
        let mut menu = col()
            .id("cmp-popup")
            .occlude()
            .absolute()
            .top(at.y.min(size.height - height - px(8.)).max(px(4.)))
            .left(at.x.min(size.width - px(272.)).max(px(4.)))
            .w(px(266.))
            .h(height)
            .bg(rgb(p.panel))
            .rounded_lg()
            .border_1()
            .border_color(rgb(p.line))
            .p_1()
            .shadow_lg()
            .overflow_y_scroll()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                txt(
                    if ui.sync_menu {
                        if selected {
                            "同步所选项目"
                        } else {
                            "同步当前范围"
                        }
                    } else if left {
                        "左侧"
                    } else {
                        "右侧"
                    },
                    11.,
                    p.muted,
                )
                .pl_2()
                .h(px(25.))
                .flex_none(),
            );
        for (text, id, hint, enabled) in items {
            let enabled = enabled && ready;
            let symbol = match id {
                "cmp-open" | "cmp-reveal" => Some(("folder-open", p.muted)),
                "cmp-diff" | "cmp-verify" => Some(("git-compare", p.accent)),
                "cmp-copy-r" | "cmp-update-r" => Some(("arrow-right", p.green)),
                "cmp-copy-l" | "cmp-update-l" => Some(("arrow-left", p.green)),
                "cmp-mirror-r" => Some(("arrow-right", p.red)),
                "cmp-mirror-l" => Some(("arrow-left", p.red)),
                "cmp-both" => Some(("arrow-left-right", p.green)),
                "cmp-move" => Some((if left { "arrow-right" } else { "arrow-left" }, p.red)),
                "cmp-copy-to" | "cmp-name" => Some(("copy", p.muted)),
                "cmp-move-to" => Some(("folder-input", p.muted)),
                "cmp-rename" => Some(("pencil", p.muted)),
                "cmp-delete" => Some(("trash", p.red)),
                "cmp-properties" => Some(("info", p.muted)),
                "cmp-touch" => Some(("clock", p.muted)),
                "cmp-refresh" => Some(("refresh-cw", p.muted)),
                "cmp-sync" => Some(("folder-sync", p.accent)),
                _ => None,
            };
            menu = menu.child(
                row()
                    .id(id)
                    .debug_selector(|| format!("menu-{id}"))
                    .flex_none()
                    .h(px(26.))
                    .px_2()
                    .gap_2()
                    .rounded_md()
                    .when(enabled, |el| {
                        el.cursor_pointer()
                            .hover(move |e| e.bg(rgb(p.hover)))
                            .on_click(cx.listener(move |s, _, w, cx| s.dispatch(id, w, cx)))
                    })
                    .when(!enabled, |el| el.opacity(0.48))
                    .when(
                        matches!(
                            id,
                            "cmp-verify"
                                | "cmp-delete"
                                | "cmp-ignore"
                                | "cmp-sync"
                                | "cmp-mirror-r"
                        ),
                        |e| e.border_t_1().border_color(rgb(p.line)),
                    )
                    .child(
                        div()
                            .w(px(16.))
                            .flex_none()
                            .when_some(symbol, |e, (name, color)| e.child(ico(name, 14., color))),
                    )
                    .child(txt(
                        text,
                        13.,
                        if id == "cmp-delete" { p.red } else { p.fg },
                    ))
                    .child(spacer())
                    .child(txt(hint, 11., p.muted)),
            );
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.popup = None;
                    cx.notify()
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|s, _, _, cx| {
                    s.popup = None;
                    cx.notify()
                }),
            )
            .child(menu)
    }

    pub(crate) fn compare_overlay(&self, w: &Window, cx: &Cx) -> Option<Div> {
        let p = self.pal(cx);
        let ui = &self.compare;
        let size = w.viewport_size();
        let mut card = col()
            .bg(rgb(p.panel))
            .rounded_lg()
            .p_4()
            .gap_2()
            .shadow_lg()
            .w((size.width - px(82.)).min(px(1140.)))
            .h((size.height - px(108.)).min(px(810.)));
        if let Some(picker) = &ui.picker {
            let dirs = picker.mount.is_some();
            let title = if picker.target.is_some() {
                "选择目标文件夹"
            } else if picker.side == 0 {
                "选择左侧云端目录"
            } else {
                "选择右侧云端目录"
            };
            card = card.w(px(720.).min(size.width - px(64.))).child(
                row()
                    .gap_2()
                    .child(strong(title, 16., p.fg))
                    .child(spacer())
                    .when(dirs, |el| {
                        el.child(self.btn("返回仓库", "arrow-left", "cmp-mounts", false, cx))
                    })
                    .when(picker.target.is_some(), |el| {
                        el.child(self.btn(
                            "本地文件夹…",
                            "folder-open",
                            "cmp-browse-local",
                            false,
                            cx,
                        ))
                    })
                    .child(self.btn("取消", "", "cmp-close", false, cx)),
            );
            if let Some(m) = &picker.mount {
                let mut trail = row().gap_1().min_w_0().h(px(32.));
                if picker.dir != m.root {
                    trail = trail.child(self.btn("上一级", "arrow-up", "cmp-picker-up", false, cx));
                }
                let root = (join(&m.repo.id, &m.root), m.root.clone());
                for (i, (name, path)) in std::iter::once(root)
                    .chain(crate::address::crumbs(&m.root, &picker.dir))
                    .enumerate()
                {
                    let current = path == picker.dir;
                    let tip = join(&m.repo.id, &path);
                    trail = trail
                        .child(ico(
                            if i == 0 { "cloud" } else { "chevron-right" },
                            14.,
                            p.muted,
                        ))
                        .child(
                            txt(name, 13., if current { p.fg } else { p.accent })
                                .id(("cmp-crumb", i))
                                .debug_selector(|| format!("cmp-crumb-{i}"))
                                .min_w_0()
                                .rounded_md()
                                .px_1()
                                .py_1()
                                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                .when(!current, |el| {
                                    el.cursor_pointer()
                                        .hover(move |e| e.bg(rgb(p.hover)))
                                        .on_click(cx.listener(move |s, _, w, cx| {
                                            if let Err(e) = s.browse_cloud_dir(path.clone(), w, cx)
                                            {
                                                s.error(e);
                                            }
                                            cx.notify()
                                        }))
                                }),
                        );
                }
                card = card.child(trail);
            } else {
                card = card.child(txt("选择已挂载的仓库，再逐级进入子目录", 12., p.muted));
            }
            card = card.child(Input::new(&self.folder_query).cleanable(true));
            if picker.hits.is_empty() {
                card = card.child(
                    col()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .child(txt(
                            if picker.loading {
                                "正在读取目录…"
                            } else if let Some(err) = &picker.error {
                                err.as_str()
                            } else if dirs && picker.names().is_empty() {
                                "当前目录没有子目录，可以直接选择此目录。"
                            } else {
                                "当前层没有匹配项，请检查挂载或筛选条件。"
                            },
                            13.,
                            p.muted,
                        ))
                        .when(picker.error.is_some(), |el| {
                            el.child(self.btn("重试", "refresh-cw", "cmp-picker-retry", false, cx))
                        }),
                );
            } else {
                card = card.child(
                    col()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .child(
                            uniform_list(
                                "cmp-dirs",
                                picker.hits.len(),
                                cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                                    let Some(picker) = &s.compare.picker else {
                                        return vec![];
                                    };
                                    range
                                        .map(|i| {
                                            let idx = picker.hits[i];
                                            let label = picker.names()[idx].clone();
                                            row()
                                                .id(("cmp-choice", idx))
                                                .w_full()
                                                .debug_selector(|| format!("cmp-choice-{idx}"))
                                                .pr_4()
                                                .pl_2()
                                                .gap_2()
                                                .h(px(32.))
                                                .cursor_pointer()
                                                .hover(move |e| e.bg(rgb(p.hover)))
                                                .child(ico(
                                                    if dirs { "folder-closed" } else { "cloud" },
                                                    16.,
                                                    p.accent,
                                                ))
                                                .child(txt(label, 13., p.fg).min_w_0().flex_1())
                                                .child(ico("chevron-right", 14., p.muted))
                                                .on_click(cx.listener(move |s, _, w, cx| {
                                                    if let Err(e) = s.choose_cloud_dir(idx, w, cx) {
                                                        s.error(e);
                                                    }
                                                    cx.notify()
                                                }))
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .track_scroll(&picker.scroll)
                            .flex_1()
                            .min_h_0(),
                        )
                        .child(Scrollbar::vertical(&picker.scroll).mode(ScrollbarMode::Always)),
                );
            }
            if dirs && !picker.loading && picker.error.is_none() {
                card = card.child(
                    row()
                        .gap_2()
                        .flex_none()
                        .child(txt(
                            format!(
                                "当前层显示 {} / {} 个子目录",
                                picker.hits.len(),
                                picker.names().len()
                            ),
                            12.,
                            p.muted,
                        ))
                        .child(spacer())
                        .child(self.btn("选择当前目录", "check", "cmp-use-folder", true, cx)),
                );
            }
        } else if let Some(panel) = &ui.panel {
            let preview = ui.preview.is_some();
            card = card
                .child(
                    row()
                        .gap_2()
                        .child(strong(panel.title.clone(), 16., p.fg))
                        .child(spacer())
                        .child(self.btn(
                            if preview { "取消" } else { "关闭" },
                            "",
                            "cmp-close",
                            false,
                            cx,
                        ))
                        .when(preview, |e| {
                            e.child(self.btn("确认执行", "", "cmp-apply", true, cx))
                        }),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(p.muted))
                        .child(panel.subtitle.clone()),
                )
                .child(
                    row()
                        .gap_2()
                        .child(strong("左侧", 12., p.muted).flex_1())
                        .child(strong("右侧", 12., p.muted).flex_1()),
                )
                .child(
                    col()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            uniform_list(
                                "cmp-detail",
                                panel.lines.len(),
                                cx.processor(move |s, range: std::ops::Range<usize>, _, _| {
                                    let Some(d) = &s.compare.panel else {
                                        return vec![];
                                    };
                                    range
                                        .map(|i| {
                                            let (line, changed) = &d.lines[i];
                                            let mut item = row().w_full().h(px(25.)).gap_1().pr_4();
                                            for (j, v) in line.iter().enumerate() {
                                                let tone = if v.starts_with("回收")
                                                    || v.starts_with("覆盖")
                                                {
                                                    p.red
                                                } else if preview || j == 1 {
                                                    p.green
                                                } else {
                                                    p.accent
                                                };
                                                let tip = v.clone();
                                                item = item.child(
                                                    txt(v.clone(), 12., p.fg)
                                                        .flex_1()
                                                        .min_w_0()
                                                        .px_2()
                                                        .when(*changed, |e| {
                                                            e.bg(rgb(tone).opacity(0.13))
                                                        })
                                                        .id((
                                                            if j == 0 {
                                                                "cmp-line-l"
                                                            } else {
                                                                "cmp-line-r"
                                                            },
                                                            i,
                                                        ))
                                                        .tooltip(move |w, cx| {
                                                            Tooltip::new(tip.clone()).build(w, cx)
                                                        }),
                                                );
                                            }
                                            item
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .track_scroll(&panel.scroll)
                            .flex_1()
                            .min_h_0(),
                        )
                        .child(Scrollbar::vertical(&panel.scroll).mode(ScrollbarMode::Always)),
                );
        } else {
            return None;
        }
        Some(
            row()
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba(0x08132670))
                .items_center()
                .justify_center()
                .child(card),
        )
    }
}
