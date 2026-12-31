use super::*;
mod players;
mod schedule;

fn values(s: &Settings, group: &str) -> Vec<String> {
    match group {
        "font" => vec![s.font.clone(), s.size.to_string()],
        "index-time" => vec![s.index_mins.to_string()],
        "threshold" => vec![s.threshold.max(128).to_string()],
        "speed" => vec![s.down.to_string(), s.up.to_string()],
        "schedule" => schedule::cells(&s.schedule),
        "segments" => s
            .segments
            .iter()
            .chain(&s.limits)
            .map(u32::to_string)
            .collect(),
        _ => unreachable!(),
    }
}

impl Manager {
    fn init_setting_group(&mut self, group: &'static str, w: &mut Window, cx: &mut Cx) {
        let mut fields = Vec::new();
        for (i, value) in values(&self.c.settings, group).into_iter().enumerate() {
            let field = cx.new(|cx| {
                let f = InputState::new(w, cx).default_value(value);
                if group == "font" && i == 0 {
                    f
                } else if group == "schedule" && i % 4 < 2 {
                    f.placeholder("HH:MM")
                        .validate(|v, _| v.bytes().all(|b| b.is_ascii_digit() || b == b':'))
                } else {
                    f.validate(|v, _| v.bytes().all(|b| b.is_ascii_digit()))
                }
            });
            cx.subscribe_in(&field, w, move |s, current, ev, w, cx| {
                if matches!(ev, InputEvent::Blur | InputEvent::PressEnter { .. })
                    && s.settings_inputs.get(group).and_then(|v| v.get(i)) == Some(current)
                {
                    s.commit_setting(group, i, w, cx);
                }
            })
            .detach();
            fields.push(field);
        }
        self.settings_inputs.insert(group, fields);
    }

    fn commit_setting(&mut self, group: &'static str, i: usize, w: &mut Window, cx: &mut Cx) {
        let Some(fields) = self.settings_inputs.get(group) else {
            return;
        };
        let field = fields[i].clone();
        let mut input = values(&self.c.settings, group);
        let next = field.read(cx).value().trim().to_owned();
        if input[i] == next {
            return;
        }
        let prev = std::mem::replace(&mut input[i], next);
        if let Err(err) = self.settings_submit(group, &input, cx) {
            field.update(cx, |f, cx| f.set_value(prev, w, cx));
            self.error(err);
        } else if group == "schedule" {
            let normalized = values(&self.c.settings, group);
            if normalized[i] != input[i] {
                field.update(cx, |f, cx| f.set_value(normalized[i].clone(), w, cx));
            }
        }
        cx.notify();
    }

    fn option(
        &self,
        name: &str,
        desc: impl Into<String>,
        label: &str,
        action: &'static str,
        cx: &Cx,
    ) -> Div {
        let p = self.pal(cx);
        row()
            .h(px(57.))
            .flex_none()
            .gap_3()
            .border_b_1()
            .border_color(rgb(p.line))
            .child(
                strong(i18n::tr(name.into()), 14., p.fg)
                    .w(px(140.))
                    .flex_none(),
            )
            .child(txt(i18n::tr(desc.into()), 13., p.muted).flex_1().min_w_0())
            .child(self.btn(label, "", action, false, cx))
    }
    fn settings_panel(&self, cx: &Cx) -> Div {
        let p = self.pal(cx);
        col()
            .flex_none()
            .rounded_lg()
            .px_4()
            .py_3()
            .gap_2()
            .bg(rgb(p.panel))
            .border_1()
            .border_color(rgb(p.line))
    }

    fn settings_section(&self, head: Div, title: String, schedule: bool, cx: &Cx) -> Stateful<Div> {
        let p = self.pal(cx);
        let (id, open) = if schedule {
            ("toggle-schedule", self.schedule_open)
        } else {
            ("toggle-segments", self.segments_open)
        };
        head.id(id)
            .debug_selector(move || id.into())
            .cursor_pointer()
            .child(
                row()
                    .id((id, 0usize))
                    .debug_selector(move || format!("{id}-control"))
                    .flex_1()
                    .min_w_0()
                    .h(px(32.))
                    .rounded(px(7.))
                    .px_3()
                    .bg(rgb(p.panel))
                    .border_1()
                    .border_color(rgb(p.line))
                    .hover(move |el| el.bg(rgb(p.hover)).border_color(rgb(p.accent)))
                    .child(txt(title, 13., p.fg).truncate())
                    .child(spacer())
                    .child(ico(
                        if open { "chevron-up" } else { "chevron-down" },
                        15.,
                        p.muted,
                    )),
            )
            .on_click(cx.listener(move |s, _, w, cx| {
                s.focus.focus(w, cx);
                if schedule {
                    s.schedule_open = !s.schedule_open;
                } else {
                    s.segments_open = !s.segments_open;
                }
                cx.notify();
            }))
    }

    pub(super) fn settings_view(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        if self.settings_inputs.is_empty() {
            for group in ["font", "index-time", "threshold", "speed", "segments"] {
                self.init_setting_group(group, w, cx);
            }
        }
        if self.settings_tab == 2
            && self.schedule_open
            && !self.settings_inputs.contains_key("schedule")
        {
            self.init_setting_group("schedule", w, cx);
        }
        let p = self.pal(cx);
        let st = &self.c.settings;
        let mut tabs = row()
            .px_5()
            .gap_2()
            .h(px(56.))
            .flex_none()
            .border_b_1()
            .border_color(rgb(p.line));
        for (i, t) in ["常规", "账户", "传输", "主题与背景", "插件", "维护"]
            .into_iter()
            .enumerate()
        {
            let on = self.settings_tab == i;
            tabs = tabs.child(
                row()
                    .id(("set", i))
                    .debug_selector(|| format!("settings-tab-{i}"))
                    .cursor_pointer()
                    .h(px(32.))
                    .rounded_md()
                    .px_3()
                    .when(on, |e| p.selected_tab(e))
                    .when(!on, |d| d.hover(move |d| d.bg(rgb(p.hover))))
                    .child(strong(
                        i18n::tr(t.into()),
                        13.,
                        if on { p.accent } else { p.muted },
                    ))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.focus.focus(w, cx);
                        s.settings_tab = i;
                        cx.notify()
                    })),
            )
        }
        let mut body = col()
            .id(("settings", self.settings_tab))
            .overflow_y_scroll()
            .flex_1()
            .min_h_0()
            .px_6()
            .py_3();
        let flag = |b| if b { "已开启" } else { "已关闭" };
        let o = |n: &str, d: String, l: &str, a| self.option(n, d, l, a, cx);
        let line = |name: &str| {
            row()
                .h(px(57.))
                .flex_none()
                .gap_3()
                .border_b_1()
                .border_color(rgb(p.line))
                .child(
                    strong(i18n::tr(name.into()), 14., p.fg)
                        .w(px(140.))
                        .flex_none(),
                )
        };
        let hint = |text: &str| txt(i18n::tr(text.into()), 13., p.muted);
        let field = |group: &'static str, i: usize, width: f32| {
            div()
                .id((group, i))
                .debug_selector(|| format!("field-{group}-{i}"))
                .on_mouse_down_out(cx.listener(move |s, _, w, cx| {
                    if s.settings_inputs
                        .get(group)
                        .and_then(|fields| fields.get(i))
                        .is_some_and(|field| field.read(cx).focus_handle(cx).is_focused(w))
                    {
                        s.commit_setting(group, i, w, cx);
                    }
                }))
                .when(width > 0., |el| el.w(px(width)).flex_none())
                .when(width == 0., |el| el.flex_1().min_w_0())
                .child(
                    Input::new(&self.settings_inputs[group][i])
                        .h(px(32.))
                        .rounded(px(7.))
                        .bg(rgb(p.panel))
                        .text_color(rgb(p.fg))
                        .border_color(rgb(p.line)),
                )
        };
        match self.settings_tab {
            0 => {
                body = body
                    .child(o(
                        "下载目录",
                        st.download.display().to_string(),
                        "选择目录",
                        "download-dir",
                    ))
                    .child(self.player_settings(line("外部播放器"), cx))
                    .child(o(
                        "列表密度",
                        "控制文件列表行高".into(),
                        if st.compact { "紧凑" } else { "标准" },
                        "density",
                    ))
                    .child(
                        line("界面字体")
                            .child(field("font", 0, 0.))
                            .child(hint("字号"))
                            .child(field("font", 1, 72.))
                            .child(hint("px")),
                    )
                    .child(o(
                        "界面语言",
                        "中文 / English".into(),
                        if st.english {
                            "English"
                        } else {
                            "简体中文"
                        },
                        "lang",
                    ))
                    .child(
                        line("后台索引")
                            .child(hint("0 表示仅手动更新"))
                            .child(spacer())
                            .child(field("index-time", 0, 92.))
                            .child(hint("分钟")),
                    )
                    .child(o(
                        "开机启动",
                        if cfg!(windows) {
                            "随 Windows 登录运行"
                        } else {
                            "随桌面登录运行"
                        }
                        .into(),
                        flag(system::startup_enabled()),
                        "startup",
                    ))
                    .child(o(
                        "关闭窗口时",
                        match st.close_behavior {
                            crate::tray::CloseBehavior::Ask => "询问",
                            crate::tray::CloseBehavior::Tray => "最小化到通知区域",
                            crate::tray::CloseBehavior::Close => "直接关闭程序",
                        }
                        .into(),
                        "切换",
                        "close-behavior",
                    ))
                    .child(
                        line("工作集回收")
                            .child(hint("空闲时回收，最低 128 MiB"))
                            .child(spacer())
                            .child(field("threshold", 0, 92.))
                            .child(hint("MiB"))
                            .child(self.btn(flag(st.auto_trim), "", "trim", false, cx)),
                    )
                    .child(
                        row()
                            .gap_2()
                            .mt_4()
                            .child(self.btn(
                                "导出设置",
                                "file-output",
                                "export-settings",
                                false,
                                cx,
                            ))
                            .child(self.btn(
                                "导入设置",
                                "file-input",
                                "import-settings",
                                false,
                                cx,
                            )),
                    )
            }
            1 => {
                body = body.child(
                    row()
                        .py_3()
                        .child(strong(i18n::tr("ModelScope 账户".into()), 16., p.fg))
                        .child(spacer())
                        .child(self.btn("添加 Token", "plus", "token", true, cx)),
                );
                for (i, a) in self.c.accounts.iter().enumerate() {
                    let mut r = row()
                        .h(px(55.))
                        .flex_none()
                        .gap_3()
                        .border_b_1()
                        .border_color(rgb(p.line))
                        .child(ico("user-round", 17., p.accent))
                        .child(txt(&a.label, 14., p.fg))
                        .child(txt(
                            format!(
                                "{} 个仓库",
                                self.c.mounts.iter().filter(|m| m.account == a.id).count()
                            ),
                            12.,
                            p.muted,
                        ))
                        .child(spacer());
                    for (j, (l, id)) in
                        [("重新同步", "account-refresh"), ("移除", "account-remove")]
                            .into_iter()
                            .enumerate()
                    {
                        r = r.child(
                            txt(l, 13., if j == 0 { p.accent } else { p.red })
                                .id(("acc-action", 2 * i + j))
                                .cursor_pointer()
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.account_idx = i;
                                    s.dispatch(id, w, cx)
                                })),
                        )
                    }
                    body = body.child(r)
                }
                body = body
                    .child(
                        txt(
                            i18n::tr(
                                if cfg!(windows) {
                                    "令牌由当前 Windows 用户加密保存。读写与删除权限以服务端为准。"
                                } else {
                                    "令牌使用系统密钥环保护。读写与删除权限以服务端为准。"
                                }
                                .into(),
                            ),
                            13.,
                            p.muted,
                        )
                        .mt_3(),
                    )
                    .child(
                        self.btn("打开令牌管理页", "external-link", "token-site", false, cx)
                            .mt_3()
                            .self_start(),
                    )
            }
            2 => {
                let [a, b, c] = st.segments;
                let [d, e] = st.limits;
                body = body
                    .child(o(
                        "同名文件",
                        ["按校验恢复", "保留已有文件", "覆盖已有文件"][st.conflict.min(2)].into(),
                        "切换",
                        "conflict",
                    ))
                    .child(
                        line("传输限速")
                            .child(hint("0 表示不限"))
                            .child(spacer())
                            .child(hint("下载 KiB/s"))
                            .child(field("speed", 0, 102.))
                            .child(hint("上传 KiB/s"))
                            .child(field("speed", 1, 102.)),
                    )
                    .child(self.settings_section(
                        line("分时限速"),
                        self.schedule_summary(),
                        true,
                        cx,
                    ))
                    .when(self.schedule_open, |el| {
                        el.child(self.schedule_table(field, cx))
                    })
                    .child(self.settings_section(
                        line("aria2 分段"),
                        format!("{a} / {b} / {c}     ·     {d} / {e} MiB"),
                        false,
                        cx,
                    ))
                    .when(self.segments_open, |el| {
                        let mut panel = self
                            .settings_panel(cx)
                            .child(hint("各档连接数范围 1–128，只影响新任务。"));
                        for (i, label) in ["小文件", "中等文件", "大文件"].into_iter().enumerate()
                        {
                            panel =
                                panel.child(
                                    row()
                                        .gap_3()
                                        .h(px(36.))
                                        .child(hint(label).w(px(124.)))
                                        .child(field("segments", i, 86.))
                                        .child(hint("连接数"))
                                        .child(spacer())
                                        .when(i != 1, |r| {
                                            r.child(hint(if i == 0 {
                                                "小文件上限 MiB"
                                            } else {
                                                "大文件起点 MiB"
                                            }))
                                            .child(
                                                field("segments", if i == 0 { 3 } else { 4 }, 100.),
                                            )
                                        }),
                                );
                        }
                        el.child(panel)
                    })
                    .child(o(
                        "下载器",
                        format!("aria2-next 3.1.5   ·   {PLATFORM}"),
                        "发行说明",
                        "aria-site",
                    ))
            }
            3 => {
                let sk = &self.skin;
                let mut modes = row()
                    .h(px(50.))
                    .flex_none()
                    .gap_2()
                    .child(strong(i18n::tr("颜色模式".into()), 14., p.fg).w(px(145.)));
                for (k, v) in [("light", "浅色"), ("dark", "深色"), ("system", "跟随系统")]
                {
                    modes = modes.child(self.btn(v, "", k, sk.mode == k, cx))
                }
                body = body
                    .child(modes)
                    .child(
                        row()
                            .h(px(48.))
                            .gap_2()
                            .flex_none()
                            .child(strong(i18n::tr("当前皮肤".into()), 14., p.fg).w(px(145.)))
                            .child(div().flex_1().min_w_0().child(self.skin_picker(cx)))
                            .child(self.btn("编辑主题", "palette", "skin-edit", false, cx)),
                    )
                    .child(o(
                        "随机背景",
                        "按页面切换，随机模式忽略亮度映射".into(),
                        flag(sk.random),
                        "random",
                    ))
                    .child(
                        row()
                            .h(px(53.))
                            .gap_2()
                            .flex_none()
                            .child(strong(i18n::tr("页面背景".into()), 14., p.fg))
                            .child(spacer())
                            .child(self.btn("添加图片", "plus", "picture", false, cx)),
                    );
                for (i, (name, map)) in sk.pictures.iter().enumerate() {
                    let mut r = row()
                        .gap_3()
                        .h(px(46.))
                        .flex_none()
                        .child(
                            img(sk.dir.join(name))
                                .w(px(50.))
                                .h(px(35.))
                                .object_fit(ObjectFit::Cover)
                                .rounded_md(),
                        )
                        .child(txt(name, 13., p.fg).flex_1())
                        .child(txt(map, 12., p.muted));
                    for (j, (l, a)) in [("映射与亮度", "mapping"), ("移除", "picture-remove")]
                        .into_iter()
                        .enumerate()
                    {
                        r = r.child(
                            txt(l, 13., if j == 0 { p.accent } else { p.red })
                                .id(("picture-op", i * 2 + j))
                                .cursor_pointer()
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    s.skin_idx = i;
                                    s.dispatch(a, w, cx)
                                })),
                        )
                    }
                    body = body.child(r)
                }
                body=body.child(txt(i18n::tr("页面编号    -1 关于    0 设置    1 资源    2 搜索    3 传输    4 备份    5 图床    6 WebDAV    7 存储    8 版本    9 比较    10 操作".into()),12.,p.muted).mt_3())
                    .child(txt(i18n::tr("页面映射格式：页码#亮度（20–180）或 页码#亮度#背景可见度（0–100，数值越大背景越清晰）；多页用英文逗号分隔。".into()),12.,p.muted).mt_1())
                    .child(row().gap_2().mt_4().child(self.btn("导入文件夹","folder-input","import-skin",false,cx)).child(self.btn("导入 ZIP / 7z","archive","import-pack",false,cx)).child(self.btn("导出 ZIP","archive-restore","export-skin",false,cx)))
            }
            4 => body = body.child(self.plugins_view(cx)),
            _ => {
                #[cfg(windows)]
                {
                    body = body
                        .child(o(
                            "启动时检查更新",
                            "从公开数据集检查便携包".into(),
                            flag(st.auto_update),
                            "auto-update",
                        ))
                        .child(o(
                            "程序版本",
                            format!("v{}   ·   {PLATFORM}", env!("CARGO_PKG_VERSION")),
                            "检查更新",
                            "update",
                        ))
                        .child(o(
                            "更新包",
                            self.updating
                                .as_ref()
                                .map_or("下载完成后可安装".into(), |p| {
                                    p.display().to_string()
                                }),
                            if self.updating.is_some() {
                                "安装并重启"
                            } else {
                                "下载更新"
                            },
                            "package",
                        ));
                }
                body = body
                    .child(o(
                        "删除时移入回收站",
                        format!(
                            "回收站目录：{}（仅在仓库内移动文件引用，可恢复）",
                            if st.trash_root.trim().is_empty() {
                                ".manager-trash"
                            } else {
                                st.trash_root.trim()
                            }
                        ),
                        flag(st.trash_enabled),
                        "trash-toggle",
                    ))
                    .child(o(
                        "回收站目录",
                        "仓库内相对路径；保留原目录结构，便于恢复".into(),
                        "修改",
                        "trash-root",
                    ))
                    .child(o(
                        "Web 管理端",
                        format!(
                            "仅监听 127.0.0.1:{}，默认开启；开关在重启程序后生效",
                            st.webui_port
                        ),
                        if st.webui_enabled {
                            "已开启"
                        } else {
                            "已关闭"
                        },
                        "webui-toggle",
                    ))
                    .child(o(
                        "Web 管理端地址",
                        self.webui
                            .as_ref()
                            .map(|ui| ui.url.clone())
                            .unwrap_or_else(|| "未启动（重启程序后可用）".into()),
                        "打开页面",
                        "webui-site",
                    ))
                    .child(o(
                        "本地数据",
                        self.data.display().to_string(),
                        "打开目录",
                        "data-dir",
                    ))
                    .child(o(
                        "实时资源",
                        format!(
                            "CPU {:.1}%    内存 {}    运行 {} 分钟",
                            self.cpu,
                            bytes(self.rss),
                            self.started.elapsed().as_secs() / 60
                        ),
                        "释放工作集",
                        "free",
                    ))
                    .when_some(self.gpu, |d, (v, u)| {
                        d.child(
                            txt(
                                format!("GPU 专用显存 {}    共享显存 {}", bytes(v), bytes(u)),
                                13.,
                                p.muted,
                            )
                            .my_3(),
                        )
                    })
            }
        }
        col().flex_1().min_h_0().child(tabs).child(body)
    }
    pub(super) fn about(&self, cx: &Cx) -> Div {
        let p = self.pal(cx);
        col()
            .flex_1()
            .p_6()
            .gap_4()
            .child(
                row()
                    .gap_3()
                    .child(
                        row()
                            .justify_center()
                            .size(px(56.))
                            .bg(rgb(p.accent))
                            .rounded_xl()
                            .child(ico("layers", 32., p.on_accent)),
                    )
                    .child(
                        col()
                            .child(strong("ModelScope Manager", 22., p.fg))
                            .child(txt(
                                format!(
                                    "v{}     {PLATFORM}    ·    GPL-3.0-only",
                                    env!("CARGO_PKG_VERSION")
                                ),
                                13.,
                                p.muted,
                            )),
                    ),
            )
            .child(strong(i18n::tr("Rust 桌面版".into()), 16., p.fg).mt_4())
            .child(txt(
                i18n::tr(
                    "使用 GPUI Kit、独立 ModelScope 客户端和 aria2-next 管理模型、数据集与传输。"
                        .into(),
                ),
                14.,
                p.muted,
            ))
            .child(
                row()
                    .gap_2()
                    .child(self.btn("使用说明", "book-open", "guide", false, cx))
                    .child(self.btn("第三方许可", "copyright", "notices", false, cx))
                    .when(cfg!(windows), |r| {
                        r.child(self.btn("检查更新", "refresh-cw", "update", true, cx))
                    }),
            )
    }
    fn skin_picker(&self, cx: &Cx) -> impl IntoElement {
        use gpui_kit::component::{
            button::{Button, ButtonVariants as _},
            menu::{DropdownMenu, PopupMenuItem},
        };
        let p = self.pal(cx);
        let owner = cx.weak_entity();
        let data = self.data.clone();
        let current = self.c.skin.clone();
        Button::new("skin-picker")
            .ghost()
            .debug_selector(|| "skin-picker".into())
            .w_full()
            .h(px(32.))
            .rounded(px(7.))
            .border_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.panel))
            .child(
                row()
                    .min_w_0()
                    .flex_1()
                    .gap_2()
                    .child(ico("palette", 15., p.accent))
                    .child(
                        txt(i18n::tr(self.skin.name.clone()), 13., p.fg)
                            .flex_1()
                            .min_w_0(),
                    )
                    .when(current != skin::DEFAULT && current != self.skin.name, |r| {
                        r.child(txt(&current, 12., p.muted).max_w(px(180.)))
                    })
                    .child(ico("chevron-down", 15., p.muted)),
            )
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.min_w(px(320.)).max_h(px(320.)).scrollable(true);
                for (i, (folder, title)) in skin::choices(&data).into_iter().enumerate() {
                    let owner = owner.clone();
                    let checked = current == folder;
                    let key = folder.clone();
                    let title = i18n::tr(title);
                    let label = format!("{title} ({folder})");
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            row()
                                .id(("skin-choice", i))
                                .debug_selector(|| format!("skin-choice-{key}"))
                                .gap_2()
                                .w(px(320.))
                                .min_w_0()
                                .child(txt(&title, 13., p.fg).flex_1().min_w_0())
                                .child(txt(&key, 12., p.muted).max_w(px(140.)))
                        })
                        .accessibility_label(label)
                        .checked(checked)
                        .on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |s, cx| {
                                if let Err(err) = s.set_skin(folder.clone(), cx) {
                                    s.error(err);
                                }
                                cx.notify();
                            });
                        }),
                    );
                }
                menu
            })
    }

    fn set_skin(&mut self, name: String, cx: &mut Cx) -> Result<()> {
        ensure!(
            name == skin::DEFAULT
                || self
                    .data
                    .join("skin")
                    .join(&name)
                    .join("skin.ini")
                    .is_file(),
            "未找到 skin.ini"
        );
        self.c.skin = name;
        self.skin = Skin::load(&self.data, &self.c.skin);
        self.skin_idx = 0;
        self.theme(cx);
        self.c.save(&self.data)
    }
    fn apply_setting_language(&self, w: &mut Window, cx: &mut Cx) {
        i18n::set_english(self.c.settings.english);
        for (state, label) in [
            (&self.query, "搜索文件、目录或标签，支持 ext:、type:、path:"),
            (&self.find, "筛选当前目录"),
            (&self.task_query, "筛选任务、路径或仓库"),
        ] {
            state.update(cx, |i, cx| i.set_placeholder(i18n::tr(label.into()), w, cx));
        }
    }

    fn apply_setting_path(
        &mut self,
        id: &str,
        p: PathBuf,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        match id {
            "download-dir" => self.c.settings.download = p,
            "player" => {
                ensure!(integration::is_executable(&p), "请选择有效的播放器程序");
                self.c.settings.select_player(p)
            }
            "export-settings" => {
                fs::write(p, self.c.settings.export_ini())?;
                self.note("已导出常规设置");
            }
            "import-settings" => {
                let mut imported = self.c.settings.clone();
                imported.import_ini(&fs::read_to_string(p)?);
                ensure!(
                    imported
                        .schedule
                        .split(';')
                        .filter(|s| !s.trim().is_empty())
                        .all(|s| data::parse_schedule(s).is_some()),
                    "时段格式无效"
                );
                self.c.settings = imported;
                self.settings_inputs.clear();
                self.schedule_open = false;
                self.segments_open = false;
                self.apply_setting_language(w, cx);
                self.configure()?;
                self.note("已导入常规设置");
            }
            "picture" => {
                self.skin.add(
                    &p,
                    "-1#100,0#100,1#100,2#100,3#100,4#100,5#100,6#100".into(),
                )?;
                self.pal(cx).apply(cx);
            }
            "import-skin" | "import-pack" => {
                self.skin.save()?;
                let name = if id == "import-skin" {
                    skin::import_folder(&self.data, &p)?
                } else {
                    skin::extract(&self.app, &p)?
                };
                return self.set_skin(name, cx);
            }
            "export-skin" => {
                self.skin.save()?;
                let tmp = tempfile::tempdir()?;
                let z = tmp.path().join("skin.zip");
                let mut cmd = skin::seven(&self.app);
                cmd.current_dir(&self.skin.dir)
                    .args(["a", "-tzip", "--"])
                    .arg(&z)
                    .arg("skin.ini");
                for (f, _) in &self.skin.pictures {
                    cmd.arg(f);
                }
                ensure!(cmd.output()?.status.success(), "导出失败");
                fs::copy(z, p)?;
                self.note("已导出皮肤");
            }
            _ => unreachable!(),
        }
        self.c.save(&self.data)
    }
    pub(super) fn settings_action(
        &mut self,
        id: &'static str,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        let st = self.c.settings.clone();
        match id{
            "edit-player" | "remove-player" => {
                let current = st.default_player().context("请选择播放器")?;
                if id == "edit-player" {
                    self.ask(id, "编辑播放器", "", vec![
                        ("播放器名称", current.name.clone()),
                        ("程序路径", current.path.display().to_string()),
                    ], false, w, cx);
                } else {
                    self.ask(id, "移除播放器", &format!("{}\n{}", current.name,
                        i18n::tr("仅从列表移除，不会删除播放器程序。".into())), vec![], true, w, cx);
                }
                return Ok(());
            }
            "download-dir" | "player" | "export-settings" | "import-settings" |
            "picture" | "import-skin" | "import-pack" | "export-skin" => {
                let dialog = AsyncFileDialog::new().set_parent(w);
                Self::choose(w, cx, async move {
                    match id {
                        "download-dir" => dialog.set_directory(st.download).pick_folder().await,
                        "import-skin" => dialog.pick_folder().await,
                        #[cfg(target_os = "linux")]
                        "player" => dialog.pick_file().await,
                        #[cfg(windows)]
                        "player" => dialog.add_filter("应用程序", &["exe"]).pick_file().await,
                        "import-settings" => dialog.add_filter("INI", &["ini"]).pick_file().await,
                        "export-settings" => dialog.set_file_name("settings.ini").save_file().await,
                        "picture" => dialog.add_filter("图片", &["jpg", "jpeg", "png", "bmp", "webp"]).pick_file().await,
                        "import-pack" => dialog.add_filter("皮肤包", &["7z", "zip"]).pick_file().await,
                        "export-skin" => dialog.set_file_name("skin.zip").save_file().await,
                        _ => unreachable!(),
                    }
                }, move |s, handle, w, cx| s.apply_setting_path(id, handle.into(), w, cx));
                return Ok(());
            }
            "density"=>self.c.settings.compact = !st.compact,
            "close-behavior" => {
                use crate::tray::CloseBehavior::*;
                self.c.settings.close_behavior = match st.close_behavior {
                    Ask => Tray,
                    Tray => Close,
                    Close => Ask,
                };
            }
            "lang"=>{self.c.settings.english = !st.english;self.apply_setting_language(w, cx)},
            "startup"=>system::set_startup(!system::startup_enabled())?,"trim"=>self.c.settings.auto_trim = !st.auto_trim,
            "free"=>system::trim(),
            "legacy"=>self.ask(id,"从 Python 版迁移","只读导入本机旧版的 Token 账户、仓库、索引、标签、备份、历史与皮肤。网页会话不导入。导入的队列保持暂停。",vec![("旧版 data 目录",String::new())],false,w,cx),
            "conflict"=>self.c.settings.conflict=(st.conflict+1)%3,
            "light"|"dark"|"system"=>{
                if self.skin.mode!=id{self.skin.mode=id.into();for (_,m) in &mut self.skin.pictures{*m=m.split(',').map(|x|{let mut it=x.split('#');let page=it.next().unwrap_or("");match (it.next(),it.next()){(Some(_),Some(op))=>format!("{page}#100#{op}"),_=>format!("{page}#100")}}).collect::<Vec<_>>().join(",")}self.skin.save()?;self.theme(cx)}
            }
            "skin-edit"=>self.ask(id,"主题设置","主题色可填 auto 或 #RRGGBB。文字可使用 [VER] [DS] [US] [RAM] [CPU] [RT] 等。",vec![("皮肤名称",self.skin.name.clone()),("主题色",self.skin.color.clone()),("自动取色图片",self.skin.auto.clone()),("顶部文字",self.skin.top.clone()),("底部文字",self.skin.bottom.clone())],false,w,cx),
            "random"=>{self.skin.random = !self.skin.random;self.skin.save()?}
            "mapping"=>self.ask(id,"页面映射 · 亮度 · 背景可见度","格式为 页码#亮度 或 页码#亮度#背景可见度，多页用英文逗号分隔。亮度 20–180；背景可见度 0–100，越大背景图越清晰。页码可用 -1、0–10。",vec![("例如 1#80#60,7#90#30,8#100",self.skin.pictures[self.skin_idx].1.clone())],false,w,cx),
            "picture-remove"=>{self.skin.pictures.remove(self.skin_idx);self.skin.save()?;self.pal(cx).apply(cx)}
            "auto-update"=>self.c.settings.auto_update = !st.auto_update,
            "trash-toggle"=>self.c.settings.trash_enabled = !st.trash_enabled,
            "webui-toggle"=>self.c.settings.webui_enabled = !st.webui_enabled,
            "webui-site"=>{
                if let Some(ui)=&self.webui{cx.open_url(&ui.url)}
                else{bail!("Web 管理端未启动，请先开启并重启程序")}
            },
            "trash-root"=>self.ask(id,"回收站目录","仓库内相对路径，例如 .manager-trash。移入回收站只移动文件引用，不下载正文。",vec![("回收站目录", if st.trash_root.trim().is_empty(){".manager-trash".into()}else{st.trash_root.clone()})],false,w,cx),
            #[cfg(windows)]
            "update"=>self.work("正在检查更新…",update::check,|s,v,_|{s.note(v.map_or("已是最新版本".into(),|v|format!("发现新版本 {v}，请前往设置中的维护页下载")));Ok(())}),
            #[cfg(windows)]
            "package"=>if self.updating.is_some(){self.ask(id,"安装更新","将关闭程序并替换便携版文件，保留 data 目录。",vec![],true,w,cx)}else{let app=self.app.clone();self.work("正在下载更新…",move||update::download(&app),|s,path,_|{s.updating=Some(path);s.note("更新已校验，点击安装并重启");Ok(())})},
            "data-dir"=>{std::process::Command::new(if cfg!(windows) {"explorer.exe"} else {"xdg-open"}).arg(&self.data).spawn()?;}
            "guide"|"notices"=>{std::process::Command::new(if cfg!(windows) {"notepad.exe"} else {"xdg-open"}).arg(self.app.join(if id=="guide"{"README.md"}else{"THIRD_PARTY_NOTICES.md"})).spawn()?;}
            "token-site"=>cx.open_url("https://modelscope.cn/my/myaccesstoken"),
            "aria-site"=>cx.open_url("https://github.com/AnInsomniacy/aria2-next/releases/tag/v3.1.5"),
            _=>bail!("无法执行该操作")
        }
        self.save();
        Ok(())
    }
    pub(super) fn settings_submit(
        &mut self,
        id: &'static str,
        v: &[String],
        cx: &mut Cx,
    ) -> Result<()> {
        let a = v.first().map(String::as_str).unwrap_or("");
        let mut st = self.c.settings.clone();
        match id {
            "edit-player" => {
                let path = PathBuf::from(v[1].trim().trim_matches('"'));
                ensure!(
                    path == st.player || integration::is_executable(&path),
                    "请选择有效的播放器程序"
                );
                st.replace_player(
                    &self.c.settings.player,
                    ExternalPlayer {
                        name: a.trim().to_owned(),
                        path,
                    },
                )?;
            }
            "remove-player" => st.remove_player(),
            "font" => {
                st.size = v[1].parse()?;
                ensure!(
                    !a.is_empty() && (11..=22).contains(&st.size),
                    "字体或字号无效"
                );
                st.font = a.into()
            }
            "index-time" => {
                st.index_mins = a.parse()?;
                ensure!(st.index_mins >= 0, "间隔不得为负")
            }
            "threshold" => {
                st.threshold = a.parse()?;
                ensure!(st.threshold >= 128, "工作集回收阈值最低为 128 MiB");
            }
            "legacy" => {
                ensure!(!a.trim().is_empty(), "请输入旧版 data 目录");
                let old = PathBuf::from(a);
                let data = self.data.clone();
                let mut c = self.c.clone();
                let q = self.queue.clone();
                self.work(
                    "正在只读导入旧版数据…",
                    move || {
                        let old = if old.join("data").is_dir() {
                            old.join("data")
                        } else {
                            old
                        };
                        let msg = c.import(&old, &data)?;
                        let n = q.import_legacy(&old)?;
                        Ok((c, format!("{msg} 导入 {n} 条传输记录。")))
                    },
                    |s, (c, msg), cx| {
                        s.c = c;
                        s.settings_inputs.clear();
                        s.clear_current();
                        s.c.save(&s.data)?;
                        s.skin = Skin::load(&s.data, &s.c.skin);
                        s.theme(cx);
                        s.configure()?;
                        s.refresh_gateway()?;
                        s.go(1);
                        s.note(msg);
                        Ok(())
                    },
                );
                return Ok(());
            }
            "speed" => {
                st.down = a.parse()?;
                st.up = v[1].parse()?
            }
            "schedule" => st.schedule = schedule::encode(v)?,
            "segments" => {
                st.segments = [a.parse()?, v[1].parse()?, v[2].parse()?];
                st.limits = [v[3].parse()?, v[4].parse()?];
                ensure!(
                    st.segments.iter().all(|x| (1..=128).contains(x))
                        && st.limits[0] > 0
                        && st.limits[1] > st.limits[0],
                    "连接数或阈值无效"
                )
            }
            "skin-edit" => {
                ensure!(
                    !a.is_empty()
                        && (v[1] == "auto"
                            || (v[1].starts_with('#')
                                && v[1].len() == 7
                                && u32::from_str_radix(&v[1][1..], 16).is_ok())),
                    "请输入皮肤名称与有效主题色"
                );
                self.skin.name = a.into();
                self.skin.color = v[1].clone();
                self.skin.auto = v[2].clone();
                self.skin.top = v[3].clone();
                self.skin.bottom = v[4].clone();
                self.skin.save()?;
                self.pal(cx).apply(cx);
            }
            "mapping" => {
                for part in a.split(',') {
                    let fields: Vec<&str> = part.trim().split('#').collect();
                    let n = fields.first().copied().unwrap_or("");
                    let b = fields.get(1).copied().unwrap_or("100");
                    ensure!(
                        matches!(fields.len(), 2 | 3)
                            && (-1..=10).contains(&n.parse::<i32>()?)
                            && (20..=180).contains(&b.parse::<i32>()?)
                            && fields
                                .get(2)
                                .is_none_or(|o| (0..=100).contains(&o.parse::<i32>().unwrap_or(-1))),
                        "页码、亮度或背景可见度超出范围"
                    )
                }
                self.skin.pictures[self.skin_idx].1 = a.into();
                self.skin.save()?
            }
            "trash-root" => {
                let root = a.trim().trim_matches('/');
                validate_path(root)?;
                ensure!(
                    !root.is_empty() && !root.contains('\\'),
                    "回收站目录不能是仓库根目录"
                );
                st.trash_root = root.to_owned();
            }
            #[cfg(windows)]
            "package" => {
                update::apply(&self.app, self.updating.as_ref().context("未下载更新")?)?;
                self.stop_services();
                cx.quit()
            }
            _ => bail!("未知设置操作"),
        }
        self.c.settings = st;
        self.configure()?;
        self.c.save(&self.data)?;
        self.note("已保存设置");
        Ok(())
    }
}
