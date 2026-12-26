use super::*;
use gpui_kit::component::tooltip::Tooltip;
use tree::{Access, Kind, Node};
#[cfg(test)]
mod tests;
mod tree;

#[derive(Default)]
pub(crate) struct Overview {
    open: bool,
    collapsed: HashSet<String>,
    selected: String,
}

fn text(en: bool, zh: &'static str, english: &'static str) -> &'static str {
    if en { english } else { zh }
}

fn current<'a>(rows: &'a [Node], key: &str) -> &'a Node {
    // When a parent collapses, show its details instead of a hidden selection.
    rows.iter()
        .rev()
        .find(|row| row.path == key || inside(key, &row.path))
        .unwrap_or(&rows[0])
}

impl Node {
    fn status(&self, en: bool) -> &'static str {
        match self.kind {
            Kind::Root => text(en, "总入口", "Root"),
            Kind::Group => text(en, "内置入口", "Built-in"),
            Kind::Mapping => text(en, "映射", "Mapping"),
            Kind::Link => text(en, "来源", "Link"),
            Kind::Repository => text(en, "仓库", "Repository"),
            Kind::Folder => text(en, "虚拟文件夹", "Virtual folder"),
            Kind::Parent => text(en, "自动目录", "Generated"),
            Kind::MissingAccount => text(en, "账户缺失", "No account"),
            Kind::MissingSource => text(en, "来源缺失", "No source"),
            Kind::Duplicate => text(en, "仅用首项", "First match"),
            Kind::Drive => text(en, "系统盘符", "Drive"),
        }
    }

    fn render(
        &self,
        i: usize,
        selected: bool,
        folded: bool,
        en: bool,
        p: Palette,
        cx: &Cx,
    ) -> Stateful<Div> {
        let name = if self.path.is_empty() {
            "/dav/"
        } else {
            basename(&self.path)
        };
        let (rights, color) = match self.access {
            Access::None => ("—", p.muted),
            Access::Read => (text(en, "只读", "Read only"), p.muted),
            Access::Upload => (text(en, "可上传", "Upload"), p.accent),
            Access::Write => (text(en, "可写", "Writable"), p.green),
        };
        let icon = match self.kind {
            Kind::Root => "network",
            Kind::Mapping => "folder-tree",
            Kind::Repository | Kind::Duplicate => "database",
            Kind::Link => "link",
            Kind::Drive => "hard-drive",
            Kind::MissingAccount | Kind::MissingSource => "triangle-alert",
            _ => "folder",
        };
        let missing = matches!(self.kind, Kind::MissingAccount | Kind::MissingSource);
        let path = self.path.clone();
        let depth = self.depth().min(9);
        let mut directory = row().flex_1().min_w_0().h_full().when(depth > 0, |d| {
            d.child(row().h_full().flex_none().children((0..depth).map(|_| {
                div()
                    .w(px(14.))
                    .h_full()
                    .border_r_1()
                    .border_color(rgb(p.line))
            })))
        });
        if self.branch {
            let key = path.clone();
            directory = directory.child(
                row()
                    .id(("dav-fold", i))
                    .debug_selector(|| format!("dav-fold-{path}"))
                    .w(px(22.))
                    .h(px(28.))
                    .justify_center()
                    .rounded_sm()
                    .hover(move |d| d.bg(rgb(p.line)))
                    .child(ico(
                        if folded {
                            "chevron-right"
                        } else {
                            "chevron-down"
                        },
                        14.,
                        p.muted,
                    ))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        cx.stop_propagation();
                        let collapsed = &mut s.dav_overview.collapsed;
                        if !collapsed.remove(&key) {
                            collapsed.insert(key.clone());
                        }
                        s.dav_overview.selected = key.clone();
                        cx.notify();
                    })),
            );
        } else {
            directory = directory.child(div().w(px(22.)).flex_none());
        }
        let tooltip = if self.source.is_empty() {
            format!("/dav/{path}")
        } else {
            format!("/dav/{path}   ·   {}", self.source)
        };
        row()
            .id(("dav-node", i))
            .debug_selector(|| format!("dav-node-{path}"))
            .h(px(35.))
            .px_3()
            .w_full()
            .gap_2()
            .cursor_pointer()
            .border_b_1()
            .border_color(rgb(p.line).opacity(0.6))
            .when(selected, |d| p.selected_row(d))
            .when(!selected, |d| d.hover(move |d| d.bg(rgb(p.hover))))
            .child(
                directory
                    .gap_1()
                    .child(ico(icon, 15., if missing { p.red } else { p.accent }))
                    .child(
                        txt(name, 13., if selected { p.accent } else { p.fg })
                            .flex_1()
                            .min_w_0(),
                    )
                    .when(!self.letters.is_empty(), |d| {
                        d.child(strong(&self.letters, 12., p.green))
                    }),
            )
            .child(txt(&self.source, 12., p.muted).flex_1().min_w_0())
            .child(txt(rights, 12., color).w(px(88.)).flex_none())
            .child(
                txt(self.status(en), 12., if missing { p.red } else { p.muted })
                    .w(px(94.))
                    .flex_none(),
            )
            .tooltip(move |w, cx| Tooltip::new(tooltip.clone()).build(w, cx))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.dav_overview.selected = path.clone();
                cx.notify();
            }))
    }
}

impl Manager {
    fn dav_nodes(&self) -> Vec<Node> {
        tree::build(
            &self.c,
            &self.dav_address(),
            self.drives
                .iter()
                .map(|(letter, drive)| (*letter, drive.virtual_path())),
        )
    }

    pub(super) fn overview_action(&mut self, id: &str, cx: &mut Cx) -> Result<()> {
        match id {
            "dav-tree-manage" => self.dav_overview.open = false,
            "dav-tree-open" => self.dav_overview.open = true,
            "dav-tree-expand" => self.dav_overview.collapsed.clear(),
            "dav-tree-collapse" => {
                self.dav_overview.collapsed = self
                    .dav_nodes()
                    .into_iter()
                    .filter(|n| n.branch && !n.path.is_empty())
                    .map(|n| n.path)
                    .collect();
                self.dav_overview.selected.clear();
            }
            "dav-tree-copy" | "dav-tree-edit" => {
                let rows = tree::visible(self.dav_nodes(), &self.dav_overview.collapsed);
                let node = current(&rows, &self.dav_overview.selected);
                if id == "dav-tree-copy" {
                    cx.write_to_clipboard(ClipboardItem::new_string(node.url(&self.dav_address())));
                    self.note(if self.c.settings.dav_lan {
                        "已复制本机地址，其他设备连接时请替换为局域网 IP"
                    } else {
                        "已复制连接地址"
                    });
                } else if let Some((map, link)) = node.edit {
                    self.dav_selected = map;
                    self.dav_link = link;
                    self.dav_overview.open = false;
                }
            }
            _ => bail!("未知 WebDAV 操作"),
        }
        Ok(())
    }

    pub(crate) fn dav_view(&self, cx: &mut Cx) -> impl IntoElement {
        let en = self.c.settings.english;
        let open = self.dav_overview.open;
        let tabs = row()
            .px_5()
            .pt_4()
            .gap_2()
            .flex_none()
            .child(self.btn(
                text(en, "网关与映射", "Gateway and mappings"),
                "settings-2",
                "dav-tree-manage",
                !open,
                cx,
            ))
            .child(self.btn(
                text(en, "总路径", "All paths"),
                "folder-tree",
                "dav-tree-open",
                open,
                cx,
            ))
            .when(open, |r| {
                r.child(spacer())
                    .child(self.btn(
                        text(en, "全部展开", "Expand all"),
                        "chevrons-down",
                        "dav-tree-expand",
                        false,
                        cx,
                    ))
                    .child(self.btn(
                        text(en, "全部收起", "Collapse all"),
                        "chevrons-up",
                        "dav-tree-collapse",
                        false,
                        cx,
                    ))
            });
        let body = if open {
            self.dav_tree(cx).into_any_element()
        } else {
            self.dav_main(cx).into_any_element()
        };
        col().flex_1().min_h_0().min_w_0().child(tabs).child(body)
    }

    fn dav_tree(&self, cx: &Cx) -> Div {
        let state = &self.dav_overview;
        let p = self.pal(cx);
        let en = self.c.settings.english;
        let active = self.gateway.is_some();
        let rows = tree::visible(self.dav_nodes(), &state.collapsed);
        let selected = current(&rows, &state.selected);
        let address = self.dav_address();
        let field = |title: &'static str, value: String| {
            row()
                .id(title)
                .gap_2()
                .flex_1()
                .min_w_0()
                .child(strong(title, 12., p.muted).w(px(76.)).flex_none())
                .child(txt(&value, 13., p.fg).flex_1().min_w_0())
                .tooltip(move |w, cx| Tooltip::new(value.clone()).build(w, cx))
        };
        let details = col()
            .gap_1()
            .flex_none()
            .p_3()
            .bg(rgb(p.panel))
            .border_1()
            .border_color(rgb(p.line))
            .rounded_lg()
            .child(
                row()
                    .gap_2()
                    .child(field("WebDAV", format!("{address}/dav/{}", selected.path)))
                    .when(selected.edit.is_some(), |d| {
                        d.child(self.btn(
                            text(en, "定位映射", "Edit mapping"),
                            "pencil",
                            "dav-tree-edit",
                            false,
                            cx,
                        ))
                    })
                    .child(self.btn("复制 WebDAV", "copy", "dav-tree-copy", false, cx)),
            )
            .child(
                row()
                    .gap_2()
                    .child(field(
                        "AList V3",
                        format!(
                            "{address}    ·    {}  /{}",
                            text(en, "路径", "Path"),
                            selected.path
                        ),
                    ))
                    .child(self.btn("复制 AList", "copy", "dav-alist", false, cx)),
            );
        let header = row()
            .px_3()
            .gap_2()
            .h(px(34.))
            .flex_none()
            .bg(rgb(p.bg))
            .child(
                txt(text(en, "挂载目录", "Mount tree"), 12., p.muted)
                    .flex_1()
                    .min_w_0(),
            )
            .child(
                txt(
                    text(en, "源节点 / 访问地址", "Source or address"),
                    12.,
                    p.muted,
                )
                .flex_1()
                .min_w_0(),
            )
            .child(
                txt(text(en, "WebDAV 权限", "WebDAV"), 12., p.muted)
                    .w(px(88.))
                    .flex_none(),
            )
            .child(
                txt(text(en, "类型 / 状态", "Type / status"), 12., p.muted)
                    .w(px(94.))
                    .flex_none(),
            );
        let selected = selected.path.clone();
        let list = uniform_list(
            "dav-tree-list",
            rows.len(),
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|i| {
                        let node = &rows[i];
                        node.render(
                            i,
                            node.path == selected,
                            s.dav_overview.collapsed.contains(&node.path),
                            en,
                            p,
                            cx,
                        )
                    })
                    .collect()
            }),
        )
        .flex_1()
        .min_h_0();
        col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p_5()
            .gap_3()
            .child(
                row()
                    .gap_2()
                    .flex_none()
                    .child(strong(
                        text(en, "全部挂载预览", "All mount points"),
                        15.,
                        p.fg,
                    ))
                    .child(div().size(px(7.)).rounded_full().bg(rgb(if active {
                        p.green
                    } else {
                        p.muted
                    })))
                    .child(txt(
                        if active {
                            text(en, "网关运行中", "Gateway running")
                        } else {
                            text(en, "网关已停止", "Gateway stopped")
                        },
                        12.,
                        if active { p.green } else { p.muted },
                    ))
                    .child(spacer())
                    .child(txt(
                        text(
                            en,
                            "AList 只读，WebDAV 权限以仓库授权为限。",
                            "AList is read-only. WebDAV follows repository permissions.",
                        ),
                        12.,
                        p.muted,
                    )),
            )
            .child(
                col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .bg(rgb(p.panel))
                    .border_1()
                    .border_color(rgb(p.line))
                    .rounded_lg()
                    .overflow_hidden()
                    .child(header)
                    .child(list),
            )
            .child(details)
    }
}
