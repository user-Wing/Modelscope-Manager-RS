use super::*;
use gpui_kit::component::tooltip::Tooltip;
#[derive(Clone, Copy)]
pub(super) struct Palette {
    dark: bool,
    pub bg: u32,
    pub panel: u32,
    pub muted: u32,
    pub fg: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub line: u32,
    pub light: u32,
    pub red: u32,
    pub green: u32,
    pub hover: u32,
}
fn luminance(color: u32) -> f32 {
    let linear = |c: u8| {
        let v = f32::from(c) / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    linear((color >> 16) as u8) * 0.2126
        + linear((color >> 8) as u8) * 0.7152
        + linear(color as u8) * 0.0722
}

pub(super) fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn mix(a: u32, b: u32, percent: u32) -> u32 {
    let channel = |shift: u32| {
        (((a >> shift) & 255) * (100 - percent) + ((b >> shift) & 255) * percent) / 100
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

impl Palette {
    pub(super) fn apply(self, cx: &mut App) {
        Theme::update(cx, |theme| {
            let c = &mut theme.colors;
            c.background = rgb(self.panel).into();
            c.foreground = rgb(self.fg).into();
            c.muted = rgb(self.hover).into();
            c.muted_foreground = rgb(self.muted).into();
            c.border = rgb(self.line).into();
            c.input = c.border;
            c.primary = rgb(self.accent).into();
            c.primary_foreground = rgb(self.on_accent).into();
            c.primary_hover = rgb(mix(self.accent, self.fg, 16)).into();
            c.primary_active = rgb(mix(self.accent, self.fg, 28)).into();
            c.caret = c.primary;
            c.ring = c.primary;
            c.selection = c.primary.opacity(0.25);
            c.accent = rgb(self.light).into();
            c.accent_foreground = c.foreground;
            c.button = c.background;
            c.button_foreground = c.foreground;
            c.button_hover = c.muted;
            c.button_active = c.accent;
            c.button_primary = c.primary;
            c.button_primary_foreground = c.primary_foreground;
            c.button_primary_hover = c.primary_hover;
            c.button_primary_active = c.primary_active;
            c.list = c.background;
            c.list_hover = c.muted;
            c.list_active = c.accent;
            c.list_active_border = c.primary;
            c.list_highlight_foreground = c.primary;
            c.popover = c.background;
            c.popover_foreground = c.foreground;
        });
    }

    pub(super) fn selected_row(self, row: Stateful<Div>) -> Stateful<Div> {
        row.relative().bg(rgb(self.light)).child(
            div()
                .absolute()
                .left(px(2.))
                .top(px(6.))
                .bottom(px(6.))
                .w(px(3.))
                .rounded_full()
                .bg(rgb(self.accent)),
        )
    }

    pub(super) fn selected_tab(self, tab: Stateful<Div>) -> Stateful<Div> {
        tab.relative().bg(rgb(self.light)).child(
            div()
                .absolute()
                .left(px(10.))
                .right(px(10.))
                .bottom_0()
                .h(px(3.))
                .rounded_full()
                .bg(rgb(self.accent)),
        )
    }

    fn new(skin_color: u32, dark: bool) -> Self {
        // Account for the brightest/darkest possible wallpaper under the page tint.
        let (base, ink, surface) = if dark {
            (0x52ccff, 0xffffff, 0x484848)
        } else {
            (0x00618a, 0x000000, 0xdedede)
        };
        let color = if skin_color == 0x5063de {
            base
        } else {
            skin_color
        };
        let accent = (0..=100)
            .step_by(5)
            .map(|n| mix(color, ink, n))
            .find(|&c| contrast(c, surface) >= 4.5)
            .unwrap_or(ink);
        if dark {
            Self {
                dark,
                bg: 0x1d1d1d,
                panel: 0x262626,
                muted: 0xc1c8d2,
                fg: 0xf6f7fa,
                accent,
                on_accent: 0x101820,
                line: 0x494949,
                light: 0x404040,
                red: 0xffa9ac,
                green: 0x6ee2b1,
                hover: 0x333333,
            }
        } else {
            Self {
                dark,
                bg: 0xf4f6f8,
                panel: 0xffffff,
                muted: 0x505c6c,
                fg: 0x17212b,
                accent,
                on_accent: 0xffffff,
                line: 0xc7cfd7,
                light: 0xddebf5,
                red: 0xac2235,
                green: 0x006952,
                hover: 0xeef2f6,
            }
        }
    }
}
#[cfg(test)]
#[std::prelude::v1::test]
fn file_icons_are_embedded_and_visible_on_both_themes() {
    for dark in [true, false] {
        let p = Palette::new(0x4d3f9e, dark);
        for path in [
            "folder", "a.mp4", "a.wav", "b.zip", "c.png", "d.txt", "e.bin", "f.dat",
        ] {
            let entry = FileEntry {
                path: path.into(),
                is_dir: path == "folder",
                ..Default::default()
            };
            let (icon, color) = file_icon(&entry, p);
            let asset = format!("icons/{icon}.svg");
            assert!(
                gpui_kit::assets::AllAssets.load(&asset).unwrap().is_some(),
                "{asset}"
            );
            assert!(
                contrast(color, if dark { 0x484848 } else { 0xdedede }) >= 3.,
                "{icon}"
            );
        }
    }
}

#[cfg(test)]
#[std::prelude::v1::test]
fn palette_keeps_text_legible_across_skin_colors_and_wallpaper() {
    for dark in [true, false] {
        for skin in [
            0x5063de, 0x4d3f9e, 0, 0xffffff, 0x00ff00, 0x7f7f7f, 0xff0000,
        ] {
            let p = Palette::new(skin, dark);
            for surface in [
                p.bg,
                p.panel,
                p.light,
                p.hover,
                if dark { 0x484848 } else { 0xdedede },
            ] {
                for ink in [p.accent, p.fg, p.muted, p.red, p.green] {
                    assert!(contrast(ink, surface) >= 4.5, "{ink:06x} on {surface:06x}");
                }
            }
            for fill in [p.accent, p.red, mix(p.accent, p.fg, 16)] {
                assert!(contrast(fill, p.on_accent) >= 4.5);
            }
        }
    }
}
pub(super) fn col() -> Div {
    div().flex().flex_col()
}
pub(super) fn row() -> Div {
    div().flex().flex_row().items_center()
}
pub(super) fn spacer() -> Div {
    div().flex_1()
}
pub(super) fn txt(text: impl Into<String>, size: f32, color: u32) -> Div {
    div()
        .text_size(px(size))
        .text_color(rgb(color))
        .truncate()
        .child(text.into())
}
pub(super) fn ico(name: &'static str, size: f32, color: u32) -> Svg {
    svg()
        .path(format!("icons/{name}.svg"))
        .size(px(size))
        .flex_none()
        .text_color(rgb(color))
}
pub(super) fn strong(s: impl Into<String>, size: f32, color: u32) -> Div {
    txt(s, size, color).font_weight(FontWeight::SEMIBOLD)
}
pub(super) fn file_icon(f: &FileEntry, p: Palette) -> (&'static str, u32) {
    let dark = p.dark;
    match file_type(f) {
        "folder" => ("folder-closed", if dark { 0xffbc51 } else { 0x875507 }),
        "video" => ("file-play", if dark { 0xcbaaff } else { 0x793aac }),
        "image" => ("image", p.green),
        "document" => ("file-text", if dark { 0x82c3ff } else { 0x255da8 }),
        "archive" => ("file-archive", if dark { 0xffad79 } else { 0x944713 }),
        "model" => ("box", p.accent),
        _ => ("file", p.muted),
    }
}
const SECTIONS: [(i32, &str, &str, &str); 12] = [
    (1, "资源管理", "Files", "folders"),
    (2, "资源搜索", "Search", "search"),
    (3, "传输列表", "Transfers", "arrow-down-up"),
    (4, "备份文件夹", "Backups", "folder-sync"),
    (5, "图床", "Images", "image"),
    (6, "WebDAV 映射", "WebDAV", "network"),
    (7, "存储分析", "Storage", "chart-pie"),
    (8, "版本与快照", "History", "clock"),
    (9, "目录比较", "Compare", "git-compare"),
    (10, "操作与回收站", "Operations", "trash"),
    (0, "设置", "Settings", "settings-2"),
    (-1, "关于", "About", "info"),
];
const COLS: [(usize, &str, f32); 7] = [
    (0, "名称", 0.),
    (6, "类型", 68.),
    (1, "大小", 86.),
    (3, "存储", 52.),
    (2, "最后修改", 142.),
    (4, "SHA-256", 106.),
    (5, "Blob ID", 98.),
];
fn column_value(f: &FileEntry, j: usize) -> String {
    match j {
        1 => bytes(f.size),
        2 => local_time(&f.last_modified),
        3 => if f.is_dir {
            "—"
        } else if f.lfs {
            "LFS"
        } else {
            "Git"
        }
        .into(),
        4 => f.sha256.clone(),
        5 => f.blob_id.clone(),
        _ => {
            if f.is_dir {
                i18n::tr("文件夹".into())
            } else {
                basename(&f.path)
                    .rsplit_once('.')
                    .map(|x| x.1.to_uppercase())
                    .unwrap_or_else(|| i18n::tr("文件".into()))
            }
        }
    }
}
impl Manager {
    fn show_column(&self, j: usize) -> bool {
        matches!(j, 0 | 1 | 6)
            || self
                .c
                .settings
                .columns
                .as_deref()
                .unwrap_or(&[2, 3])
                .contains(&j)
    }
    fn column_choices(&self, cx: &Cx) -> impl IntoElement {
        let p = self.pal(cx);
        let mut menu = col()
            .id("column-choices")
            .occlude()
            .absolute()
            .top(px(145.))
            .right(px(18.))
            .w(px(205.))
            .bg(rgb(p.panel))
            .border_1()
            .border_color(rgb(p.line))
            .p_2()
            .rounded_lg()
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                s.column_menu = false;
                cx.notify()
            }));
        for (j, n, _) in COLS.into_iter().filter(|(j, _, _)| matches!(*j, 2..=5)) {
            let on = self.show_column(j);
            menu = menu.child(
                row()
                    .id(("toggle-col", j))
                    .h(px(32.))
                    .px_2()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(move |d| d.bg(rgb(p.hover)))
                    .child(ico(
                        if on { "square-check" } else { "square" },
                        15.,
                        if on { p.accent } else { p.muted },
                    ))
                    .child(txt(i18n::tr(n.into()), 13., p.fg))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let cols = s.c.settings.columns.get_or_insert_with(|| vec![2, 3]);
                        if on {
                            cols.retain(|x| *x != j)
                        } else {
                            cols.push(j)
                        }
                        s.save();
                        cx.notify()
                    })),
            )
        }
        menu
    }
    pub(super) fn pal(&self, cx: &App) -> Palette {
        Palette::new(self.skin.accent, cx.theme().is_dark())
    }
    pub(super) fn btn(
        &self,
        label: impl Into<String>,
        icon: &'static str,
        id: &'static str,
        primary: bool,
        cx: &Cx,
    ) -> Stateful<Div> {
        let label = i18n::tr(label.into());
        let p = self.pal(cx);
        let fg = if primary {
            p.on_accent
        } else if matches!(id, "delete" | "account-remove" | "backup-remove") {
            p.red
        } else {
            p.fg
        };
        let base = if id == "ok" && self.form.as_ref().is_some_and(|f| f.danger) {
            p.red
        } else if primary {
            p.accent
        } else {
            p.panel
        };
        let icon_color = if primary {
            fg
        } else if id == "delete" {
            p.fg
        } else if fg == p.red {
            p.red
        } else {
            p.muted
        };
        row()
            .id(id)
            .debug_selector(|| id.into())
            .flex_none()
            .h(px(32.))
            .px(px(if label.is_empty() { 8. } else { 11. }))
            .gap(px(6.))
            .rounded(px(7.))
            .cursor_pointer()
            .bg(rgb(base))
            .border_1()
            .border_color(rgb(if primary { base } else { p.line }))
            .hover(move |e| {
                if primary {
                    e.bg(rgb(mix(base, p.fg, 16)))
                } else {
                    e.bg(rgb(p.hover)).border_color(rgb(p.accent))
                }
            })
            .when(!icon.is_empty(), |e| e.child(ico(icon, 15., icon_color)))
            .when(!label.is_empty(), |e| e.child(txt(label, 13., fg)))
            .on_click(cx.listener(move |s, _, w, cx| s.dispatch(id, w, cx)))
    }
    fn note_text(&self, t: &str) -> String {
        let total = |dir: Direction, session: bool| {
            bytes(
                self.jobs
                    .iter()
                    .filter(|j| {
                        j.direction == dir
                            && (!session
                                || j.created_at >= now() - self.started.elapsed().as_secs() as i64)
                    })
                    .map(|j| j.completed)
                    .sum(),
            )
        };
        t.replace("[VER]", env!("CARGO_PKG_VERSION"))
            .replace("[US]", &format!("{}/s", bytes(self.up)))
            .replace("[DS]", &format!("{}/s", bytes(self.down)))
            .replace("[AU]", &total(Direction::Upload, false))
            .replace("[AD]", &total(Direction::Download, false))
            .replace("[CU]", &total(Direction::Upload, true))
            .replace("[CD]", &total(Direction::Download, true))
            .replace("[CPU]", &format!("{:.1}%", self.cpu))
            .replace("[RAM]", &bytes(self.rss))
            .replace(
                "[RT]",
                &format!("{} min", self.started.elapsed().as_secs() / 60),
            )
            .replace("[AUTH]", if system::is_admin() { "admin" } else { "user" })
    }
    fn rail(&self, cx: &Cx) -> Stateful<Div> {
        let p = self.pal(cx);
        let closed = self.c.settings.rail_collapsed;
        let tip = i18n::tr(
            if closed {
                "展开导航栏"
            } else {
                "收起导航栏"
            }
            .into(),
        );
        let mut rail = col()
            .id("rail-scroll")
            .overflow_y_scroll()
            .w(px(if closed { 62. } else { 183. }))
            .flex_none()
            .h_full()
            .px(px(if closed { 10. } else { 12. }))
            .pb_3()
            .gap(px(4.))
            .bg(rgb(p.bg))
            .border_r_1()
            .border_color(rgb(p.line))
            .child(
                row()
                    .id("toggle-rail")
                    .debug_selector(|| "toggle-rail".into())
                    .h(px(54.))
                    .my_2()
                    .px_1()
                    .gap_2()
                    .cursor_pointer()
                    .justify_center()
                    .rounded_lg()
                    .hover(move |d| d.bg(rgb(p.hover)))
                    .when(!closed, |e| {
                        e.child(
                            row()
                                .size(px(32.))
                                .flex_none()
                                .justify_center()
                                .rounded(px(11.))
                                .bg(rgb(p.accent))
                                .child(ico("layers", 21., p.on_accent)),
                        )
                        .child(
                            col()
                                .flex_1()
                                .child(strong("ModelScope", 14., p.fg))
                                .child(txt("MANAGER", 10., p.muted).font_weight(FontWeight::BOLD)),
                        )
                    })
                    .child(ico(
                        if closed {
                            "chevrons-right"
                        } else {
                            "chevrons-left"
                        },
                        17.,
                        p.muted,
                    ))
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .on_click(cx.listener(|s, _, w, cx| s.dispatch("toggle-rail", w, cx))),
            );
        for (page, zh, en, icon) in SECTIONS {
            if page == 0 {
                rail = rail
                    .child(spacer())
                    .child(div().h(px(1.)).bg(rgb(p.line)).my_2());
            }
            if !closed && (page == 1 || page == 4) {
                rail = rail.child(
                    txt(
                        match (page, self.c.settings.english) {
                            (1, false) => "工作区",
                            (1, true) => "WORKSPACE",
                            (_, true) => "TOOLS",
                            _ => "工具",
                        },
                        11.,
                        p.muted,
                    )
                    .ml_3()
                    .mt_3()
                    .mb_1(),
                );
            }
            let active = page == self.page;
            let label = if self.c.settings.english { en } else { zh };
            let count = self.jobs.iter().filter(|j| !j.status.finished()).count();
            rail = rail.child(
                row()
                    .id(("page", (page + 1) as usize))
                    .debug_selector(|| format!("page-{page}"))
                    .h(px(40.))
                    .flex_none()
                    .rounded(px(8.))
                    .when(closed, |e| {
                        e.justify_center()
                            .tooltip(move |w, cx| Tooltip::new(label).build(w, cx))
                    })
                    .when(!closed, |e| e.px_3().gap_3())
                    .cursor_pointer()
                    .when(active, |e| p.selected_row(e))
                    .when(!active, |e| e.hover(move |e| e.bg(rgb(p.hover))))
                    .child(ico(icon, 17., if active { p.accent } else { p.muted }))
                    .when(!closed, |e| {
                        e.child(
                            txt(label, 14., p.fg)
                                .when(active, |e| e.font_weight(FontWeight::SEMIBOLD)),
                        )
                    })
                    .when(!closed && page == 3 && count > 0, |e| {
                        e.child(spacer()).child(
                            txt(count.to_string(), 11., p.on_accent)
                                .bg(rgb(p.accent))
                                .rounded_full()
                                .px_2(),
                        )
                    })
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.go(page);
                        if page == 2 {
                            s.load_search(cx);
                            s.query.update(cx, |field, cx| field.focus(w, cx));
                        } else {
                            s.focus.focus(w, cx);
                        }
                        cx.notify()
                    })),
            )
        }
        rail
    }
    fn header(&self, cx: &Cx) -> Div {
        let p = self.pal(cx);
        let (_, zh, en, _) = SECTIONS.iter().find(|i| i.0 == self.page).unwrap();
        let h = row()
            .h(px(58.))
            .flex_none()
            .px_5()
            .gap_2()
            .border_b_1()
            .border_color(rgb(p.line))
            .when(self.page == 1, |e| {
                let closed = self.c.settings.tree_collapsed;
                let tip = i18n::tr(
                    if closed {
                        "展开仓库树"
                    } else {
                        "收起仓库树"
                    }
                    .into(),
                );
                e.child(
                    self.btn(
                        "",
                        if closed {
                            "panel-left-open"
                        } else {
                            "panel-left-close"
                        },
                        "toggle-tree",
                        false,
                        cx,
                    )
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)),
                )
            })
            .child(strong(
                if self.c.settings.english { *en } else { *zh },
                20.,
                p.fg,
            ))
            .child(spacer());
        match self.page {
            1 | 2 => h
                .child(self.btn(
                    if self.indexing {
                        "正在索引…"
                    } else {
                        "更新索引"
                    },
                    "refresh-cw",
                    "index",
                    false,
                    cx,
                ))
                .child(self.btn("打开链接", "link", "public", false, cx))
                .child(self.btn("添加账户", "plus", "token", true, cx)),
            4 => h.child(self.btn("新建备份", "plus", "new-backup", true, cx)),
            0 => h.child(self.btn("导入旧版数据", "import", "legacy", false, cx)),
            7 => h.child(self.btn("重新分析", "refresh-cw", "analytics-refresh", false, cx)),
            8 => h
                .child(self.btn("刷新历史", "refresh-cw", "history-refresh", false, cx))
                .child(self.btn("新建快照", "camera", "snapshot-new", true, cx)),
            9 => h
                .child(self.btn("交换两侧", "arrow-left-right", "cmp-swap", false, cx))
                .child(self.btn("重新比较", "refresh-cw", "cmp-refresh", true, cx)),
            10 => h.child(self.btn("刷新记录", "refresh-cw", "operations-refresh", false, cx)),
            _ => h,
        }
    }
    fn repo_tree(&self, cx: &Cx) -> impl IntoElement {
        let p = self.pal(cx);
        let mut tree = col()
            .id("repo-tree")
            .debug_selector(|| "repo-tree".into())
            .overflow_y_scroll()
            .w(px(219.))
            .flex_none()
            .h_full()
            .pt_3()
            .px_2()
            .gap_1()
            .border_r_1()
            .border_color(rgb(p.line))
            .child(
                row()
                    .id("overview")
                    .gap_2()
                    .px_2()
                    .h(px(34.))
                    .cursor_pointer()
                    .rounded_md()
                    .hover(move |e| e.bg(rgb(p.hover)))
                    .child(ico("layout-grid", 15., p.muted))
                    .child(strong(i18n::tr("全部仓库".into()), 13., p.fg))
                    .child(spacer())
                    .child(txt(self.c.mounts.len().to_string(), 12., p.muted))
                    .on_click(cx.listener(|s, _, w, cx| s.dispatch("collection", w, cx))),
            );
        for (i, (id, name)) in self
            .c
            .accounts
            .iter()
            .map(|a| (a.id.as_str(), a.label.as_str()))
            .chain(std::iter::once(("", "公共池")))
            .enumerate()
        {
            let key = id.to_string();
            let closed = self.collapsed.contains(id);
            let is_public = id.is_empty();
            let mut head = row()
                .id(("account", i))
                .mt_2()
                .px_2()
                .gap_2()
                .h(px(32.))
                .flex_none()
                .rounded_md()
                .cursor_pointer()
                .hover(move |x| x.bg(rgb(p.hover)))
                .child(ico(
                    if closed {
                        "chevron-right"
                    } else {
                        "chevron-down"
                    },
                    12.,
                    p.muted,
                ))
                .child(ico(
                    if is_public { "globe" } else { "user-round" },
                    15.,
                    p.accent,
                ))
                .child(
                    strong(
                        if is_public {
                            i18n::tr(name.into())
                        } else {
                            name.into()
                        },
                        13.,
                        p.fg,
                    )
                    .flex_1(),
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    if !s.collapsed.remove(&key) {
                        s.collapsed.insert(key.clone());
                    }
                    cx.notify()
                }));
            if !is_public {
                head = head.child(
                    row()
                        .id(("refresh-acc", i))
                        .p_1()
                        .child(ico("refresh-cw", 13., p.muted))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            cx.stop_propagation();
                            s.account_idx = i;
                            s.dispatch("account-refresh", w, cx)
                        })),
                )
            }
            tree = tree.child(head);
            if closed {
                continue;
            }
            let mut n = 0;
            for (index, m) in self
                .c
                .mounts
                .iter()
                .enumerate()
                .filter(|(_, x)| x.account == id)
            {
                n += 1;
                let active = self.c.active == m.key();
                let title = if m.root.is_empty() {
                    if is_public {
                        &m.repo.id
                    } else {
                        basename(&m.repo.id)
                    }
                } else {
                    basename(&m.root)
                };
                tree = tree.child(
                    row()
                        .id(("repo", index))
                        .debug_selector(|| format!("repo-{index}"))
                        .h(px(32.))
                        .pl(px(25.))
                        .pr_2()
                        .gap_2()
                        .flex_none()
                        .rounded_md()
                        .cursor_pointer()
                        .when(active, |e| p.selected_row(e))
                        .when(!active, |e| e.hover(move |e| e.bg(rgb(p.hover))))
                        .child(ico(
                            if m.repo.kind == "dataset" {
                                "database"
                            } else {
                                "box"
                            },
                            14.,
                            if active { p.accent } else { p.muted },
                        ))
                        .child(
                            txt(title, 13., p.fg)
                                .flex_1()
                                .when(active, |e| e.font_weight(FontWeight::SEMIBOLD)),
                        )
                        .when(m.repo.visibility == "private", |e| {
                            e.child(ico("lock", 12., p.muted))
                        })
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if let Some(m) = s.c.mounts.get(index).cloned() {
                                s.focus.focus(w, cx);
                                s.find.update(cx, |i, cx| i.set_value("", w, cx));
                                s.folder = m.root.clone();
                                s.open(m, false, cx);
                            }
                            cx.notify()
                        })),
                );
                if active && self.archive.is_none() {
                    let mut path = m.root.clone();
                    for (j, part) in self
                        .folder
                        .strip_prefix(&m.root)
                        .unwrap_or("")
                        .split('/')
                        .filter(|x| !x.is_empty())
                        .enumerate()
                    {
                        path = join(&path, part);
                        let dest = path.clone();
                        tree = tree.child(
                            row()
                                .id(("sub", j))
                                .pl(px(38. + j as f32 * 10.))
                                .h(px(28.))
                                .flex_none()
                                .gap_2()
                                .cursor_pointer()
                                .child(ico("folder-open", 13., p.accent))
                                .child(txt(part, 12., p.muted))
                                .on_click(
                                    cx.listener(move |s, _, w, cx| s.navigate(dest.clone(), w, cx)),
                                ),
                        )
                    }
                }
            }
            if n == 0 {
                tree = tree.child(
                    txt(
                        i18n::tr(
                            (if is_public {
                                "暂无公共仓库"
                            } else {
                                "暂无仓库"
                            })
                            .into(),
                        ),
                        12.,
                        p.muted,
                    )
                    .ml(px(35.))
                    .my_1(),
                )
            }
        }
        tree
    }
    fn overview(&self, cx: &Cx) -> impl IntoElement {
        let p = self.pal(cx);
        let mut center = col()
            .id("overview-list")
            .overflow_y_scroll()
            .flex_1()
            .min_w_0()
            .p_6()
            .gap_3();
        if self.c.mounts.is_empty() {
            center = center.child(
                col()
                    .items_center()
                    .py(px(42.))
                    .gap_3()
                    .child(
                        row()
                            .size(px(72.))
                            .rounded(px(21.))
                            .bg(rgb(p.light))
                            .justify_center()
                            .child(ico("folder-open", 38., p.accent)),
                    )
                    .child(strong(i18n::tr("打开你的第一个仓库".into()), 21., p.fg))
                    .child(txt(
                        i18n::tr("登录后管理模型和数据集，也可以直接浏览公开仓库。".into()),
                        14.,
                        p.muted,
                    ))
                    .child(
                        row()
                            .gap_2()
                            .mt_3()
                            .child(self.btn("使用 Token 登录", "key-round", "token", true, cx))
                            .child(self.btn("导入旧版数据", "import", "legacy", false, cx)),
                    ),
            );
            center = center.child(strong(i18n::tr("浏览公开仓库".into()), 14., p.fg).mt_3());
            for (i, (path, sub)) in [
                ("models/Qwen/Qwen3-0.6B", "模型"),
                ("datasets/ARXChem/Software-List", "数据集"),
            ]
            .into_iter()
            .enumerate()
            {
                center = center.child(
                    row()
                        .id(("featured", i))
                        .p_3()
                        .gap_3()
                        .border_1()
                        .border_color(rgb(p.line))
                        .rounded_lg()
                        .cursor_pointer()
                        .hover(move |e| e.bg(rgb(p.hover)))
                        .child(ico(if i == 0 { "box" } else { "database" }, 21., p.accent))
                        .child(strong(path.split_once('/').unwrap().1, 14., p.fg))
                        .child(spacer())
                        .child(txt(i18n::tr(sub.into()), 12., p.muted))
                        .child(ico("arrow-up-right", 16., p.muted))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Ok(m) = Mount::parse(&format!("https://modelscope.cn/{path}")) {
                                s.c.add_mount(m.clone());
                                s.open(m, true, cx);
                                if let Err(e) = s.refresh_gateway() {
                                    s.error(e)
                                }
                            }
                            cx.notify()
                        })),
                )
            }
        } else {
            center = center.child(strong(
                format!("全部仓库  ·  {}", self.c.mounts.len()),
                16.,
                p.fg,
            ));
            for (i, m) in self.c.mounts.iter().enumerate() {
                let label = self
                    .c
                    .accounts
                    .iter()
                    .find(|a| a.id == m.account)
                    .map_or("公共池", |a| a.label.as_str());
                center = center.child(
                    row()
                        .id(("all-repos", i))
                        .h(px(54.))
                        .flex_none()
                        .gap_3()
                        .px_3()
                        .border_b_1()
                        .border_color(rgb(p.line))
                        .cursor_pointer()
                        .hover(move |e| e.bg(rgb(p.hover)))
                        .child(ico(
                            if m.repo.kind == "dataset" {
                                "database"
                            } else {
                                "box"
                            },
                            17.,
                            p.accent,
                        ))
                        .child(strong(join(&m.repo.id, &m.root), 14., p.fg).flex_1())
                        .child(txt(label, 13., p.muted))
                        .child(ico("chevron-right", 15., p.muted))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Some(m) = s.c.mounts.get(i).cloned() {
                                s.open(m, false, cx)
                            }
                            cx.notify()
                        })),
                )
            }
        }
        center
    }
    fn file_row(&self, idx: usize, cx: &Cx) -> Stateful<Div> {
        let p = self.pal(cx);
        let i = self.visible[idx];
        let f = &self.files[i];
        let selected = self.selected.contains(&i);
        let (icon, fg) = file_icon(f, p);
        let key = format!("{}:{}", self.c.active, f.path);
        let h = if self.grid {
            66.
        } else if self.c.settings.compact {
            29.
        } else {
            39.
        };
        let mut el = row()
            .id(("file", i))
            .debug_selector(|| format!("file-{i}"))
            .map(|el| self.drag_source(el, i, cx))
            .when(f.is_dir, |el| self.folder_drop(el, &f.path, cx))
            .px_3()
            .gap_2()
            .h(px(h))
            .cursor_pointer()
            .w_full()
            .border_b_1()
            .border_color(rgb(p.line).opacity(0.55))
            .when(
                self.clipboard
                    .as_ref()
                    .is_some_and(|c| c.is_cut(&self.c.active, &f.path)),
                |e| e.opacity(0.55),
            )
            .when(selected, |e| p.selected_row(e))
            .when(!selected, |e| e.hover(move |e| e.bg(rgb(p.hover))));
        if self.grid
            && let Some(path) = self.thumbs.get(&key)
        {
            el = el.child(
                img(path.clone())
                    .size(px(50.))
                    .object_fit(ObjectFit::Contain),
            )
        } else {
            el = el.child(ico(icon, if self.grid { 35. } else { 17. }, fg))
        }
        let tag = self.c.tags.get(&key);
        el.child(
            row()
                .gap_2()
                .flex_1()
                .min_w_0()
                .child(txt(basename(&f.path), self.c.settings.size as f32, p.fg))
                .when_some(tag.filter(|t| !t.is_empty()), |d, t| {
                    d.child(txt(t, 11., p.accent).bg(rgb(p.light)).rounded_sm().px_1())
                }),
        )
        .children(
            COLS.into_iter()
                .filter(|(j, _, _)| *j != 0 && self.show_column(*j))
                .map(|(j, _, width)| txt(column_value(f, j), 12., p.muted).w(px(width))),
        )
        .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
            s.focus.focus(w, cx);
            s.popup = None;
            if e.modifiers().shift && !s.visible.is_empty() {
                let end = idx.max(s.anchor).min(s.visible.len() - 1);
                s.selected = s.visible[idx.min(s.anchor)..=end].iter().copied().collect();
            } else if e.modifiers().control {
                if !s.selected.remove(&i) {
                    s.selected.insert(i);
                }
                s.anchor = idx;
            } else {
                s.selected = BTreeSet::from([i]);
                s.anchor = idx
            }
            if e.click_count() == 2 {
                s.dispatch("open", w, cx)
            }
            cx.notify()
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                if !s.selected.contains(&i) {
                    s.selected = BTreeSet::from([i]);
                    s.anchor = idx
                }
                s.popup = Some(e.position);
                s.focus.focus(w, cx);
                cx.notify()
            }),
        )
    }
    fn explorer(&self, cx: &Cx) -> Div {
        let p = self.pal(cx);
        let base = row()
            .flex_1()
            .min_h_0()
            .items_start()
            .when(!self.c.settings.tree_collapsed, |e| {
                e.child(self.repo_tree(cx))
            });
        let Some(m) = &self.current else {
            return base.child(self.overview(cx));
        };
        let mut tools = row()
            .id("file-tools")
            .overflow_x_scroll()
            .px_3()
            .h(px(52.))
            .gap_2()
            .flex_none();
        if self.archive.is_some() {
            tools = tools.child(self.btn("退出压缩包", "arrow-left", "exit-archive", false, cx))
        } else {
            if !m.public() {
                tools = tools
                    .child(self.btn("上传", "upload", "upload", true, cx))
                    .child(self.btn("文件夹", "folder-up", "upload-dir", false, cx))
                    .child(self.btn("导入", "link", "import-url", false, cx))
                    .child(self.btn("新建", "folder-plus", "mkdir", false, cx))
                    .when(self.clipboard.is_some(), |e| {
                        e.child(self.btn("粘贴", "clipboard-paste", "clipboard-paste", false, cx))
                    });
            }
            tools = tools
                .child(self.btn("下载", "download", "download", m.public(), cx))
                .child(self.btn("复制链接", "copy", "link", false, cx))
                .child(spacer())
                .child(self.btn("", "columns-3", "columns", self.column_menu, cx))
                .child(self.btn("", "layout-grid", "grid", self.grid, cx))
                .child(self.btn("", "refresh-cw", "reload", false, cx))
                .child(self.btn("", "external-link", "site", false, cx));
            if m.public() {
                tools = tools.child(self.btn("移出", "x", "remove-mount", false, cx))
            }
        }

        let bar = row()
            .gap_2()
            .px_3()
            .pb_3()
            .flex_none()
            .child(
                self.btn("", "arrow-up", "up", false, cx)
                    .when(self.folder != m.root, |el| {
                        self.folder_drop(el, parent(&self.folder), cx)
                    }),
            )
            .child(self.address_bar(m, cx))
            .child(div().w(px(170.)).child(Input::new(&self.find)));
        let mut head = row()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|s, _, _, cx| {
                    s.column_menu = true;
                    cx.notify()
                }),
            )
            .px_3()
            .gap_2()
            .h(px(32.))
            .flex_none()
            .bg(rgb(p.bg));
        for (j, name, width) in COLS.into_iter().filter(|(j, _, _)| self.show_column(*j)) {
            head = head.child(
                row()
                    .id(("col", j))
                    .gap_1()
                    .cursor_pointer()
                    .when(width == 0., |d| d.flex_1())
                    .when(width != 0., |d| d.w(px(width)))
                    .child(txt(i18n::tr(name.into()), 12., p.muted))
                    .when(self.sort == j, |e| {
                        e.child(ico(
                            if self.desc {
                                "chevron-down"
                            } else {
                                "chevron-up"
                            },
                            12.,
                            p.accent,
                        ))
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.desc = s.sort == j && !s.desc;
                        s.sort = j;
                        s.relist(cx);
                        cx.notify()
                    })),
            )
        }
        let main = col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(tools)
            .child(bar)
            .child(head);
        let list = col().flex_1().min_h_0().on_mouse_down(
            MouseButton::Right,
            cx.listener(|s, e: &MouseDownEvent, w, cx| {
                if s.archive.is_none() && s.current.as_ref().is_some_and(|m| !m.public()) {
                    s.selected.clear();
                    s.popup = Some(e.position);
                    s.focus.focus(w, cx);
                    cx.notify();
                }
            }),
        );
        let list = if self.visible.is_empty() {
            list.child(
                col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, w, cx| s.focus.focus(w, cx)),
                    )
                    .gap_3()
                    .child(ico("folder-open", 42., p.muted))
                    .child(txt(
                        i18n::tr(
                            (if self.pending > 0 {
                                "正在获取目录…"
                            } else if self.failure {
                                "无法载入，请检查状态栏并刷新"
                            } else if m.public() {
                                "此目录暂无内容"
                            } else {
                                "暂无项目，可将文件拖到这里上传"
                            })
                            .into(),
                        ),
                        14.,
                        p.muted,
                    )),
            )
        } else {
            list.child(
                uniform_list(
                    "file-list",
                    self.visible.len(),
                    cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                        range.map(|i| s.file_row(i, cx)).collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .flex_1()
                .min_h_0(),
            )
        };
        let mut bottom = row()
            .h(px(45.))
            .border_t_1()
            .border_color(rgb(p.line))
            .px_3()
            .gap_2()
            .flex_none()
            .child(txt(
                if self.c.settings.english {
                    format!(
                        "{} items   ·   {} selected",
                        self.visible.len(),
                        self.selected.len()
                    )
                } else {
                    format!(
                        "{} 项   ·   已选 {}",
                        self.visible.len(),
                        self.selected.len()
                    )
                },
                12.,
                p.muted,
            ))
            .child(spacer());
        if !self.selected.is_empty() && self.archive.is_none() {
            if !m.public() {
                for (l, i, a) in [
                    ("复制到…", "copy", "copy"),
                    ("移动到…", "folder-input", "move"),
                    ("重命名", "pencil", "rename"),
                    ("批量重命名", "pencil", "batch-rename"),
                    ("删除", "trash", "delete"),
                ] {
                    bottom = bottom.child(self.btn(l, i, a, false, cx).when(a == "rename", |e| {
                        e.tooltip(|w, cx| {
                            Tooltip::new(i18n::tr("重命名（区分大小写）".into())).build(w, cx)
                        })
                    }))
                }
            }
            bottom = bottom.child(self.btn("标签", "tag", "tags", false, cx))
        }
        if !self.selected.is_empty() && self.archive.is_some() {
            bottom = bottom.child(self.btn("提取到…", "folder-down", "archive-extract", true, cx));
        }
        base.child(main.child(list).child(bottom))
    }
    fn context_popup(&self, point: Point<Pixels>, w: &Window, cx: &Cx) -> impl IntoElement {
        let p = self.pal(cx);
        let can_write = self.current.as_ref().is_some_and(|m| !m.public());
        let choose_player = self.can_choose_player();
        let entries: Vec<(&str, &str, &str)> = [
            ("打开", "folder-open", "open"),
            ("下载", "download", "download"),
            ("下载到…", "folder-down", "download-as"),
            ("复制", "copy", "clipboard-copy"),
            ("剪切", "scissors", "clipboard-cut"),
            ("粘贴", "clipboard-paste", "clipboard-paste"),
            ("复制链接", "link", "link"),
            ("标签", "tag", "tags"),
            ("详细信息", "info", "details"),
            ("复制到…", "copy", "copy"),
            ("移动到…", "folder-input", "move"),
            ("重命名（区分大小写）", "pencil", "rename"),
            ("批量重命名", "pencil", "batch-rename"),
            ("删除", "trash", "delete"),
        ]
        .into_iter()
        .filter(|(_, _, a)| {
            if self.selected.is_empty() && *a != "clipboard-paste" {
                return false;
            }
            if !can_write
                && matches!(
                    *a,
                    "copy"
                        | "move"
                        | "rename"
                        | "batch-rename"
                        | "delete"
                        | "clipboard-cut"
                        | "clipboard-paste"
                )
            {
                return false;
            }
            if self.archive.is_some() && !matches!(*a, "open" | "details") {
                return false;
            }
            true
        })
        .collect();
        // Estimate the rendered height before placing the menu: right-clicking
        // the last rows must open the whole list above or inside a scroll view,
        // never beyond the window's clipped content area.
        let picker_extra = if choose_player && !self.selected.is_empty() {
            36.
        } else {
            0.
        };
        let menu_height = entries.len() as f32 * 32. + 10. + picker_extra;
        let viewport = w.viewport_size();
        let max_height = (viewport.height - px(8.)).max(px(240.));
        let top = point
            .y
            .min(viewport.height - px(menu_height) - px(6.))
            .max(px(4.));
        let mut menu = col()
            .id("popup")
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .absolute()
            .left(point.x.min(viewport.width - px(254.)).max(px(4.)))
            .top(top)
            .w(px(246.))
            .max_h(max_height)
            .overflow_y_scroll()
            .p_1()
            .bg(rgb(p.panel))
            .border_1()
            .border_color(rgb(p.line))
            .rounded_lg()
            .shadow_lg();
        for (l, i, a) in entries {
            let color = if a == "delete" { p.red } else { p.fg };
            let icon_color = if a == "delete" { p.fg } else { color };
            let key = match a {
                "clipboard-copy" => "Ctrl+C",
                "clipboard-cut" => "Ctrl+X",
                "clipboard-paste" => "Ctrl+V",
                "link" => "Ctrl+Shift+C",
                "rename" => "F2",
                "delete" => "Del",
                "open" => "Enter",
                _ => "",
            };
            menu = menu.child(
                row()
                    .id(SharedString::from(format!("ctx-{a}")))
                    .debug_selector(|| format!("ctx-{a}"))
                    .gap_2()
                    .rounded_md()
                    .px_3()
                    .h(px(32.))
                    .cursor_pointer()
                    .hover(move |d| d.bg(rgb(p.hover)))
                    .child(ico(i, 15., icon_color))
                    .child(txt(i18n::tr(l.into()), 13., color))
                    .child(spacer())
                    .child(txt(key, 11., p.muted))
                    .on_click(cx.listener(move |s, _, w, cx| s.dispatch(a, w, cx))),
            );
            if a == "open" && choose_player {
                menu = menu.child(self.player_picker(true, cx));
            }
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
            .child(menu)
    }
    fn search_view(&self, cx: &Cx) -> Div {
        let p = self.pal(cx);
        let info = if self.c.settings.english {
            format!(
                "{} results   ·   name / path: / ext: / repo: / type: / tag: / size:>10GB / dm:2026-12 / storage:lfs / dup:true / hash: / depth: / child: / regex:",
                self.hits.len()
            )
        } else {
            format!(
                "{} 条结果   ·   默认匹配名称；支持 size:>10GB、dm:2026-12、storage:lfs、hash:、depth:、parent:、child:、dup:true、missinghash:true、empty:true、account:、regex: 组合",
                self.hits.len()
            )
        };
        let mut d = col()
            .flex_1()
            .min_h_0()
            .p_5()
            .gap_3()
            .child(
                row()
                    .gap_2()
                    .child(ico("search", 18., p.muted))
                    .child(div().flex_1().child(Input::new(&self.query))),
            )
            .child(txt(info, 12., p.muted));
        let mut chips = row().gap_2().flex_wrap().items_center();
        for (i, folder) in self.c.smart.iter().cloned().enumerate() {
            chips = chips.child(
                row()
                    .id(("smart-chip", i))
                    .gap_1()
                    .h(px(27.))
                    .px_2()
                    .rounded_full()
                    .bg(rgb(p.panel))
                    .border_1()
                    .border_color(rgb(p.line))
                    .child(
                        txt(folder.name.clone(), 12., p.fg)
                            .id(("smart-label", i))
                            .cursor_pointer()
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.apply_smart(i, w, cx);
                                cx.notify()
                            })),
                    )
                    .child(
                        txt("×", 13., p.muted)
                            .id(("smart-remove", i))
                            .cursor_pointer()
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.remove_smart(i);
                                cx.notify()
                            })),
                    ),
            );
        }
        chips = chips.child(
            row()
                .id("smart-save")
                .debug_selector(|| "smart-save".into())
                .gap_1()
                .h(px(27.))
                .px_2()
                .rounded_full()
                .cursor_pointer()
                .child(ico("plus", 13., p.accent))
                .child(txt(i18n::tr("保存为智能文件夹".into()), 12., p.accent))
                .on_click(cx.listener(|s, _, w, cx| s.dispatch("smart-save", w, cx))),
        );
        d = d.child(chips);
        let mut order = row().gap_2().h(px(30.)).flex_none();
        for (index, name) in ["名称", "大小", "类型", "仓库", "路径"]
            .into_iter()
            .enumerate()
        {
            let current = self.hit_sort == index;
            order = order.child(
                row()
                    .id(("order-hits", index))
                    .rounded_md()
                    .cursor_pointer()
                    .px_2()
                    .h(px(28.))
                    .gap_1()
                    .when(current, |x| p.selected_tab(x))
                    .when(!current, |x| x.hover(move |x| x.bg(rgb(p.hover))))
                    .child(txt(
                        i18n::tr(name.into()),
                        12.,
                        if current { p.accent } else { p.muted },
                    ))
                    .when(current, |x| {
                        x.child(ico(
                            if self.hit_desc {
                                "chevron-down"
                            } else {
                                "chevron-up"
                            },
                            12.,
                            p.accent,
                        ))
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.hit_desc = s.hit_sort == index && !s.hit_desc;
                        s.hit_sort = index;
                        s.search_now(cx);
                        cx.notify()
                    })),
            );
        }
        d = d.child(order);
        if self.hits.is_empty() {
            d = d.child(
                col()
                    .items_center()
                    .justify_center()
                    .flex_1()
                    .gap_3()
                    .child(ico("search", 36., p.accent))
                    .child(txt(
                        i18n::tr(
                            if self.search_load.is_some() || self.search_task.is_some() {
                                "正在搜索本地索引…"
                            } else if self.query.read(cx).value().trim().is_empty() {
                                "输入文件或文件夹名称即可搜索"
                            } else {
                                "未找到匹配项，可尝试更新索引"
                            }
                            .into(),
                        ),
                        14.,
                        p.muted,
                    )),
            )
        } else {
            d = d.child(
                uniform_list(
                    "search-hits",
                    self.hits.len(),
                    cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|i| {
                                let h = &s.search_index[s.hits[i]];
                                let (ic, color) = file_icon(&h.file, p);
                                row()
                                    .id(("hit", i))
                                    .h(px(55.))
                                    .gap_3()
                                    .px_2()
                                    .cursor_pointer()
                                    .border_b_1()
                                    .border_color(rgb(p.line))
                                    .hover(move |d| d.bg(rgb(p.hover)))
                                    .child(ico(ic, 18., color))
                                    .child(
                                        col()
                                            .flex_1()
                                            .min_w_0()
                                            .child(txt(basename(&h.file.path), 14., p.fg))
                                            .child(txt(
                                                format!("{} / {}", h.mount.repo.id, h.file.path),
                                                12.,
                                                p.muted,
                                            )),
                                    )
                                    .child(txt(bytes(h.file.size), 12., p.muted))
                                    .child(
                                        row()
                                            .id(("download-hit", i))
                                            .size(px(30.))
                                            .justify_center()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .hover(move |d| d.bg(rgb(p.light)))
                                            .child(ico("download", 15., p.accent))
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                cx.stop_propagation();
                                                if let Some(h) = s.search_hit(i) {
                                                    s.download_hit(h)
                                                }
                                                cx.notify()
                                            })),
                                    )
                                    .child(ico("chevron-right", 15., p.muted))
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        if let Some(h) = s.search_hit(i) {
                                            s.find.update(cx, |v, cx| v.set_value("", w, cx));
                                            s.open((*h.mount).clone(), false, cx);
                                            s.folder = if h.file.is_dir {
                                                h.file.path
                                            } else {
                                                s.locate = Some(h.file.path.clone());
                                                parent(&h.file.path).into()
                                            };
                                            s.relist(cx)
                                        }
                                        cx.notify()
                                    }))
                            })
                            .collect()
                    }),
                )
                .flex_1()
                .min_h_0(),
            )
        }
        d
    }
    fn backup_view(&self, cx: &Cx) -> impl IntoElement {
        let p = self.pal(cx);
        let mut d = col()
            .id("backup")
            .overflow_y_scroll()
            .flex_1()
            .min_h_0()
            .p_5()
            .gap_3()
            .child(txt(
                i18n::tr("在资源管理中选定目标仓库和目录，再新建备份。".into()),
                13.,
                p.muted,
            ));
        for (i, b) in self.c.backups.iter().enumerate() {
            let mut tools = row()
                .gap_2()
                .child(txt(
                    format!(
                        "{}   ·   {}",
                        if b.incremental {
                            "时间戳增量"
                        } else {
                            "同路径覆盖"
                        },
                        if b.minutes > 0 {
                            format!("每 {} 分钟", b.minutes)
                        } else {
                            "手动".into()
                        }
                    ),
                    12.,
                    p.muted,
                ))
                .child(spacer());
            for (j, (l, a)) in [
                ("运行备份", "run"),
                ("同步到本地", "backup-restore"),
                ("移除计划", "backup-remove"),
            ]
            .into_iter()
            .enumerate()
            {
                tools = tools.child(
                    row()
                        .id(("backup-op", i * 3 + j))
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .hover(move |d| d.bg(rgb(p.hover)))
                        .child(txt(
                            i18n::tr(l.into()),
                            13.,
                            if j == 2 { p.red } else { p.accent },
                        ))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.backup_idx = i;
                            if a == "run" {
                                s.backup(i)
                            } else {
                                s.dispatch(a, w, cx)
                            }
                            cx.notify()
                        })),
                )
            }
            d = d.child(
                col()
                    .p_4()
                    .gap_2()
                    .rounded_lg()
                    .flex_none()
                    .border_1()
                    .border_color(rgb(p.line))
                    .child(strong(b.local.display().to_string(), 15., p.fg))
                    .child(txt(join(&b.target.repo.id, &b.folder), 13., p.muted))
                    .child(tools),
            )
        }
        d
    }
    fn overlay(&self, f: &Form, cx: &Cx) -> Div {
        let p = self.pal(cx);
        let mut card = col()
            .w(px(510.))
            .max_h(relative(0.93))
            .bg(rgb(p.panel))
            .rounded(px(15.))
            .shadow_lg()
            .p_5()
            .gap_3()
            .occlude()
            .child(
                row()
                    .gap_2()
                    .child(ico(
                        if f.danger { "triangle-alert" } else { "layers" },
                        19.,
                        if f.danger { p.red } else { p.accent },
                    ))
                    .child(strong(&f.title, 18., p.fg)),
            )
            .child(
                div()
                    .id("form-info")
                    .text_size(px(13.))
                    .text_color(rgb(p.muted))
                    .when(
                        matches!(f.action, "details" | "copy" | "move" | "batch-rename-apply"),
                        |el| el.min_h_0().max_h(px(245.)).overflow_y_scroll(),
                    )
                    .child(f.info.clone()),
            );
        let mut fields = col()
            .id("form-fields")
            .overflow_y_scroll()
            .gap_2()
            .min_h_0();
        for (i, (label, state)) in f.fields.iter().enumerate() {
            let password = f.password_field == Some(i);
            fields = fields.child(
                col()
                    .gap_1()
                    .flex_none()
                    .child(txt(label, 13., p.fg))
                    .child(
                        div()
                            .when(password, |el| el.debug_selector(|| "dav-password".into()))
                            .child(Input::new(state).when(password, |input| input.mask_toggle())),
                    ),
            );
        }
        card = card.child(fields);
        if self.failure {
            card = card.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(p.red))
                    .child(i18n::tr(self.status.clone())),
            )
        }
        card = card.child(
            row()
                .gap_2()
                .child(spacer())
                .child(self.btn("取消", "", "cancel", false, cx))
                .child(self.btn(
                    if f.danger { "确认操作" } else { "确定" },
                    "",
                    "ok",
                    true,
                    cx,
                )),
        );
        row()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x0b142864))
            .justify_center()
            .child(card)
    }
}
impl Render for Manager {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        i18n::set_english(self.c.settings.english);
        if self.page == 8 {
            self.ensure_history_if_needed(cx);
        }
        if self.page == 10 && !self.ops_loaded && !self.ops_loading {
            self.refresh_operations();
        }
        let p = self.pal(cx);
        let page = match self.page {
            1 => self.explorer(cx).into_any_element(),
            2 => self.search_view(cx).into_any_element(),
            3 => self.transfer_view(cx).into_any_element(),
            4 => self.backup_view(cx).into_any_element(),
            5 => self.images_view(cx).into_any_element(),
            6 => self.dav_view(cx).into_any_element(),
            7 => self.storage_view(cx).into_any_element(),
            8 => self.history_view(cx).into_any_element(),
            9 => self.compare_view(cx).into_any_element(),
            10 => self.operations_view(cx).into_any_element(),
            0 => self.settings_view(w, cx).into_any_element(),
            _ => self.about(cx).into_any_element(),
        };
        let page_body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(page);
        #[cfg(not(test))]
        let page = gpui_kit::base::animation::EffectTransition::new(Duration::from_millis(230))
            .ease(gpui_kit::base::animation::ease_out_cubic)
            .fade(0.0, 1.0)
            .slide_y(px(10.), px(0.))
            .apply(page_body, ("page-transition", self.seed))
            .into_any_element();
        #[cfg(test)]
        let page = page_body.into_any_element();
        let bg = self.skin.background(self.page, self.seed);
        let mut root = col()
            .id("app")
            .relative()
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .bg(rgb(p.panel))
            .text_color(rgb(p.fg))
            .font_family(self.c.settings.font.clone())
            .text_size(px(self.c.settings.size as f32))
            .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                if s.page != 9
                    && !s.tray.asking()
                    && s.form.is_none()
                    && let Err(e) = s.upload_paths(paths.paths().to_vec())
                {
                    s.error(e)
                }
                cx.notify()
            }))
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                let k = &e.keystroke;
                if s.tray.asking() {
                    if k.key == "escape" {
                        s.cancel_close(w, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if s.editing && k.key == "escape" {
                    s.editing = false;
                    s.focus.focus(w, cx);
                    cx.stop_propagation();
                    cx.notify()
                } else if s.page == 1
                    && s.current.is_some()
                    && s.form.is_none()
                    && ((k.modifiers.control && k.key == "l") || (k.modifiers.alt && k.key == "d"))
                {
                    s.begin_address(w, cx);
                    cx.stop_propagation()
                }
            }))
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                let k = e.keystroke.key.as_str();
                let ctrl = e.keystroke.modifiers.control;
                if k == "escape" {
                    s.dispatch("cancel", w, cx);
                    return;
                }
                if s.form.is_some() || s.preview.is_some() {
                    return;
                }
                if s.page == 9 && s.focus.is_focused(w) {
                    if let Some(id) = s.compare_shortcut(e) {
                        cx.stop_propagation();
                        if !e.is_held {
                            s.dispatch(id, w, cx);
                        }
                    }
                    return;
                }
                if s.page == 5 && ctrl && k == "v" {
                    s.dispatch("job-paste", w, cx)
                }
                if s.page == 1 && !s.editing && s.focus.is_focused(w) && !e.keystroke.modifiers.alt
                {
                    let action = match (ctrl, k) {
                        (true, "a") => "select-all",
                        (true, "c") if e.keystroke.modifiers.shift => "link",
                        (true, "c") => "clipboard-copy",
                        (true, "x") => "clipboard-cut",
                        (true, "v") => "clipboard-paste",
                        (_, "f5") => "reload",
                        (_, "f2") => "rename",
                        (_, "enter") => "open",
                        (_, "delete") => "delete",
                        (_, "backspace") => "up",
                        _ => return,
                    };
                    cx.stop_propagation();
                    if !e.is_held || k == "backspace" {
                        s.dispatch(action, w, cx)
                    }
                }
            }));
        if let Some(b) = bg {
            root = root
                .child(
                    img(b.path)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                )
                .child(div().absolute().inset_0().bg(if b.brightness > 100 {
                    rgb(0xffffff).opacity((b.brightness - 100) as f32 / 100.)
                } else {
                    rgb(0).opacity((100 - b.brightness) as f32 / 100.)
                }))
                .child(
                    div().absolute().inset_0().bg(rgb(p.panel).opacity(
                        ((if p.dark { 0.85 } else { 0.87 }) * (1.0 - 0.6 * b.visibility))
                            .clamp(0.30, 0.90),
                    )),
                )
        }
        let status = row()
            .h(px(30.))
            .flex_none()
            .border_t_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.bg))
            .px_4()
            .gap_2()
            .child(ico(
                if self.failure {
                    "circle-alert"
                } else if self.pending > 0 {
                    "loader"
                } else {
                    "circle-check"
                },
                14.,
                if self.failure { p.red } else { p.green },
            ))
            .child(
                txt(
                    i18n::tr(self.status.clone()),
                    12.,
                    if self.failure { p.red } else { p.muted },
                )
                .flex_1()
                .id("message")
                .cursor_pointer()
                .on_click(cx.listener(|s, _, w, cx| {
                    let info = s.status.clone();
                    s.ask("details", "状态信息", &info, vec![], false, w, cx)
                })),
            )
            .when(self.gateway.is_some(), |d| {
                d.child(txt("WebDAV", 12., p.green))
            })
            .when(self.skin.bottom.is_empty(), |d| {
                d.child(ico("arrow-down", 14., p.accent))
                    .child(txt(format!("{}/s", bytes(self.down)), 12., p.fg))
                    .child(ico("arrow-up", 14., p.green))
                    .child(txt(format!("{}/s", bytes(self.up)), 12., p.fg))
                    .child(txt(
                        format!("    CPU {:.1}%    ·    {}", self.cpu, bytes(self.rss)),
                        12.,
                        p.muted,
                    ))
            })
            .when(!self.skin.bottom.is_empty(), |d| {
                d.child(txt(self.note_text(&self.skin.bottom), 12., p.muted))
            });
        let title = if self.skin.top.is_empty() {
            "ModelScope Manager".to_string()
        } else {
            self.note_text(&self.skin.top)
        };
        root = root
            .child(
                TitleBar::new()
                    .bg(rgb(p.bg))
                    .border_color(rgb(p.line))
                    .child(
                        row()
                            .w_full()
                            .justify_center()
                            .child(txt(title, 12., p.muted)),
                    ),
            )
            .child(
                row()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(self.rail(cx))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.header(cx))
                            .child(page),
                    ),
            )
            .child(status);
        if self.column_menu {
            root = root.child(self.column_choices(cx))
        }
        if self.page == 9
            && let Some(overlay) = self.compare_overlay(w, cx)
        {
            root = root.child(overlay);
        }
        if let Some(at) = self.popup {
            if self.page == 9 {
                root = root.child(self.compare_menu(at, w, cx))
            } else if matches!(self.page, 3 | 5) {
                root = root.child(self.job_popup(at, w, cx))
            } else {
                root = root.child(self.context_popup(at, w, cx))
            }
        }
        if let Some(path) = &self.preview {
            root = root.child(
                row()
                    .id("image-viewer")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(rgba(0x060b18df))
                    .justify_center()
                    .p_6()
                    .child(img(path.clone()).size_full().object_fit(ObjectFit::Contain))
                    .on_click(cx.listener(|s, _, w, cx| s.dispatch("cancel", w, cx))),
            )
        }
        if let Some(f) = &self.form {
            let overlay = self.overlay(f, cx);
            #[cfg(not(test))]
            let overlay =
                gpui_kit::base::animation::EffectTransition::new(Duration::from_millis(150))
                    .ease(gpui_kit::base::animation::ease_out_cubic)
                    .fade(0.0, 1.0)
                    .slide_y(px(8.), px(0.))
                    .apply(overlay, SharedString::from(format!("form-{}", f.title)));
            root = root.child(overlay)
        }
        if self.tray.asking() {
            root = root.child(self.close_overlay(cx));
        }
        root
    }
}
