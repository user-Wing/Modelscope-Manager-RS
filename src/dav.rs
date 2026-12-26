use super::*;
use integration::{DavConfig, DavMapping, DavMount, DavSource, Gateway, Plugin};
mod overview;
pub(crate) use overview::Overview;

fn source_path(m: &Mount) -> String {
    integration::dav_source_path(&m.repo, m.public(), &m.root)
}

fn mapping_url(host: &str, name: &str) -> String {
    format!("{host}/{}/", integration::encode_dav_path(name))
}

fn plugin_for(id: &str) -> Option<Plugin> {
    match id {
        "dav-ffmpeg" => Some(Plugin::Ffmpeg),
        #[cfg(windows)]
        "dav-vs-player" => Some(Plugin::VsPlayer),
        #[cfg(windows)]
        "dav-rclone" => Some(Plugin::Rclone),
        #[cfg(windows)]
        "dav-winfsp" => Some(Plugin::WinFsp),
        _ => None,
    }
}

#[cfg(any(windows, test))]
fn drive_letter(raw: &str) -> Result<char> {
    let value = raw.strip_suffix(':').unwrap_or(raw);
    ensure!(
        value.len() == 1 && value.as_bytes()[0].is_ascii_alphabetic(),
        "盘符应为单个英文字母"
    );
    Ok(value.as_bytes()[0].to_ascii_uppercase() as char)
}

impl Manager {
    fn dav_main(&self, cx: &mut Cx) -> impl IntoElement {
        let p = self.pal(cx);
        let settings = &self.c.settings;
        let active = self.gateway.is_some();
        let color = if active { p.green } else { p.muted };
        let address = self.dav_address();
        let panel = || {
            col()
                .flex_shrink_0()
                .bg(rgb(p.panel))
                .border_1()
                .border_color(rgb(p.line))
                .rounded_lg()
                .p_4()
                .gap_3()
        };
        let heading = |icon, name| {
            row()
                .gap_2()
                .child(ico(icon, 17., p.accent))
                .child(txt(name, 15., p.fg).font_weight(FontWeight::SEMIBOLD))
        };
        let gateway = panel()
            .child(
                heading("network", "WebDAV  /  AList V3")
                    .child(div().size(px(7.)).rounded_full().bg(rgb(color)))
                    .child(txt(if active { "运行中" } else { "已停止" }, 12., color))
                    .child(spacer())
                    .child(self.btn("连接设置", "settings-2", "dav-config", false, cx))
                    .child(self.btn(
                        if active {
                            "停止网关"
                        } else {
                            "启动网关"
                        },
                        if active { "square" } else { "play" },
                        "gateway",
                        !active,
                        cx,
                    )),
            )
            .child(
                row()
                    .gap_3()
                    .rounded_md()
                    .bg(rgb(p.bg))
                    .p_3()
                    .child(
                        col()
                            .gap_1()
                            .flex_1()
                            .min_w_0()
                            .child(txt(format!("{address}/dav/"), 14., p.fg).truncate())
                            .child(
                                txt(
                                    format!(
                                        "用户 {}   ·   {}   ·   {} 个仓库入口",
                                        settings.dav_user,
                                        if settings.dav_lan {
                                            "局域网 HTTP"
                                        } else {
                                            "仅本机"
                                        },
                                        self.c.mounts.len()
                                    ),
                                    12.,
                                    p.muted,
                                )
                                .truncate(),
                            ),
                    )
                    .child(self.btn("复制 WebDAV", "copy", "dav-copy", false, cx))
                    .child(self.btn("复制 AList", "copy", "dav-alist", false, cx)),
            )
            .child(
                row()
                    .flex_wrap()
                    .gap_2()
                    .child(self.btn(
                        "随软件启动",
                        if settings.dav_auto {
                            "square-check"
                        } else {
                            "square"
                        },
                        "dav-auto",
                        false,
                        cx,
                    ))
                    .child(self.btn(
                        if settings.dav_lan {
                            "切回本机"
                        } else {
                            "允许局域网"
                        },
                        if settings.dav_lan { "lock" } else { "globe" },
                        "dav-lan",
                        false,
                        cx,
                    ))
                    .child(spacer())
                    .child(self.btn("刷新仓库", "refresh-cw", "dav-refresh", false, cx)),
            );
        #[cfg(windows)]
        let mut disk = panel()
            .child(
                heading("hard-drive", "Windows 盘符")
                    .child(spacer())
                    .child(self.btn("网络驱动器", "plug", "dav-drive", false, cx))
                    .child(self.btn("本地磁盘", "hard-drive", "dav-rclone-drive", false, cx)),
            )
            .child(
                row()
                    .gap_2()
                    .child(
                        txt(
                            i18n::tr(
                                "网络驱动器使用 WebClient，大文件建议使用 rclone 和 WinFsp。"
                                    .into(),
                            ),
                            12.,
                            p.muted,
                        )
                        .flex_1()
                        .truncate(),
                    )
                    .child(self.btn("配置 WebClient", "shield", "dav-webclient", false, cx)),
            );
        #[cfg(windows)]
        if !self.drives.is_empty() {
            let letters = self
                .drives
                .iter()
                .map(|(letter, _)| format!("{letter}:"))
                .collect::<Vec<_>>()
                .join("   ");
            disk = disk.child(
                row()
                    .gap_2()
                    .child(txt(format!("已挂载    {letters}"), 13., p.green))
                    .child(spacer())
                    .child(self.btn("卸载盘符", "unplug", "dav-unmount", false, cx)),
            );
        }
        #[cfg(not(windows))]
        let disk = panel().child(
            heading(
                "folder-open",
                if settings.english {
                    "File manager"
                } else {
                    "系统文件管理器"
                },
            )
            .child(txt(address.replacen("http:", "dav:", 1) + "/dav/", 13., p.muted).flex_1())
            .when(active, |r| {
                r.child(self.btn(
                    if settings.english {
                        "Open WebDAV"
                    } else {
                        "打开 WebDAV"
                    },
                    "external-link",
                    "dav-open",
                    false,
                    cx,
                ))
            }),
        );
        let mut maps = panel().child(
            heading("folder-tree", "虚拟映射")
                .child(txt(self.c.mappings.len().to_string(), 12., p.muted))
                .child(spacer())
                .child(self.btn("新建映射", "plus", "dav-new", true, cx)),
        );
        if let Some(mapping) = self.c.mappings.get(self.dav_selected) {
            let list = row()
                .gap_2()
                .flex_wrap()
                .children(self.c.mappings.iter().enumerate().map(|(i, m)| {
                    let selected = self.dav_selected == i;
                    row()
                        .id(("dav-map", i))
                        .h(px(30.))
                        .px_2()
                        .gap_1()
                        .rounded_md()
                        .cursor_pointer()
                        .when(selected, |el| p.selected_tab(el))
                        .when(!selected, |el| el.hover(move |el| el.bg(rgb(p.hover))))
                        .child(ico(
                            if m.read_only { "lock" } else { "lock-open" },
                            13.,
                            if m.read_only { p.muted } else { p.red },
                        ))
                        .child(txt(&m.name, 13., if selected { p.accent } else { p.fg }))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.dav_selected = i;
                            s.dav_link = 0;
                            cx.notify()
                        }))
                }));
            maps = maps.child(list).child(
                row()
                    .gap_2()
                    .child(
                        txt(mapping_url(&address, &mapping.name), 13., p.fg)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(self.btn("复制", "copy", "dav-map-copy", false, cx))
                    .child(self.btn("改名", "pencil", "dav-rename", false, cx))
                    .child(self.btn(
                        if mapping.read_only {
                            "允许写入"
                        } else {
                            "设为只读"
                        },
                        "shield",
                        "dav-access",
                        false,
                        cx,
                    ))
                    .child(self.btn("移除", "trash", "dav-remove", false, cx)),
            );
            let mut table = col()
                .border_1()
                .border_color(rgb(p.line))
                .rounded_md()
                .overflow_hidden()
                .child(
                    row()
                        .px_3()
                        .gap_2()
                        .h(px(30.))
                        .bg(rgb(p.bg))
                        .child(txt(i18n::tr("映射内路径".into()), 12., p.muted).w(px(160.)))
                        .child(txt(i18n::tr("仓库源路径".into()), 12., p.muted).flex_1()),
                );
            let nodes = mapping
                .mounts
                .iter()
                .map(|m| (&m.target, Some(&m.source)))
                .chain(mapping.folders.iter().map(|name| (name, None)));
            for (i, (target, source)) in nodes.enumerate() {
                table = table.child(
                    row()
                        .id(("dav-link", i))
                        .px_3()
                        .h(px(34.))
                        .gap_2()
                        .border_t_1()
                        .border_color(rgb(p.line))
                        .cursor_pointer()
                        .when(i == self.dav_link, |el| p.selected_row(el))
                        .when(i != self.dav_link, |el| {
                            el.hover(move |el| el.bg(rgb(p.hover)))
                        })
                        .child(
                            row()
                                .w(px(160.))
                                .gap_2()
                                .child(ico(
                                    if source.is_some() { "link" } else { "folder" },
                                    14.,
                                    p.accent,
                                ))
                                .child(txt(target, 13., p.fg).truncate()),
                        )
                        .child(
                            txt(source.map_or("虚拟文件夹", String::as_str), 12., p.muted)
                                .flex_1()
                                .truncate(),
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.dav_link = i;
                            cx.notify()
                        })),
                );
            }
            let has_nodes = !mapping.mounts.is_empty() || !mapping.folders.is_empty();
            if !has_nodes {
                table = table.child(
                    txt(
                        i18n::tr("添加一个仓库目录、单个文件或虚拟文件夹。".into()),
                        13.,
                        p.muted,
                    )
                    .p_3(),
                );
            }
            maps = maps.child(table).child(
                row()
                    .gap_2()
                    .flex_wrap()
                    .child(self.btn("添加来源", "link", "dav-link", false, cx))
                    .child(self.btn("虚拟文件夹", "folder-plus", "dav-folder", false, cx))
                    .when(has_nodes, |el| {
                        el.child(spacer())
                            .child(self.btn("编辑", "pencil", "dav-edit", false, cx))
                            .child(self.btn("取消映射", "unlink", "dav-unlink", false, cx))
                    }),
            );
        } else {
            maps = maps.child(txt(
                i18n::tr("把不同仓库的文件和目录组合成一个入口。默认只读，公共池始终只读。".into()),
                13.,
                p.muted,
            ));
        }
        col()
            .id("dav")
            .overflow_y_scroll()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap_3()
            .p_5()
            .child(gateway)
            .child(maps)
            .child(disk)
    }

    pub(super) fn plugins_view(&self, cx: &mut Cx) -> Div {
        let p = self.pal(cx);
        let tools = self.app.join("embedded-tools");
        #[cfg(windows)]
        let is_player = tools.join("vs-player/VS-Player.exe").is_file();
        #[cfg(windows)]
        let is_winfsp = ["ProgramFiles(x86)", "ProgramFiles"]
            .iter()
            .filter_map(std::env::var_os)
            .any(|dir| {
                PathBuf::from(dir)
                    .join("WinFsp/bin/winfsp-x64.dll")
                    .is_file()
            });
        #[cfg(windows)]
        let ffmpeg = tools.join("ffmpeg/ffmpeg.exe").is_file();
        #[cfg(not(windows))]
        let local = integration::find_ffmpeg(&tools).map(|path| path.display().to_string());
        #[cfg(not(windows))]
        let ffmpeg = local.is_some();
        let rows = [
            #[cfg(windows)]
            (
                "VS-Player",
                if self.c.settings.english {
                    "Single-file player · Requires shared FFmpeg"
                } else {
                    "单文件播放器，需配合 FFmpeg 共享库"
                },
                "circle-play",
                "dav-vs-player",
                is_player,
            ),
            (
                "FFmpeg",
                #[cfg(windows)]
                if self.c.settings.english {
                    "Latest dated build · Playback and AVIF"
                } else {
                    "按日期选择最新包，用于播放和 AVIF 转换"
                },
                #[cfg(not(windows))]
                local.as_deref().unwrap_or(if self.c.settings.english {
                    "AVIF preview and conversion · No local FFmpeg found"
                } else {
                    "用于 AVIF 预览和转换，未检测到本机 FFmpeg"
                }),
                "film",
                "dav-ffmpeg",
                ffmpeg,
            ),
            #[cfg(windows)]
            (
                "rclone",
                "将 WebDAV 挂载为本地磁盘",
                "hard-drive",
                "dav-rclone",
                tools.join("rclone/rclone.exe").is_file(),
            ),
            #[cfg(windows)]
            (
                "WinFsp",
                "rclone 使用的 Windows 文件系统组件",
                "cpu",
                "dav-winfsp",
                is_winfsp,
            ),
        ];
        col()
            .gap_3()
            .child(txt(
                #[cfg(windows)]
                i18n::tr(
                    "按需下载，安装前校验文件大小及 SHA-256。WinFsp 由系统安装程序管理。".into(),
                ),
                #[cfg(not(windows))]
                if self.c.settings.english {
                    "Local FFmpeg is used when available. Choose your own media player under General."
                } else {
                    "优先使用本机 FFmpeg。播放程序可在「常规」中添加。"
                },
                12.,
                p.muted,
            ))
            .child(
                col()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(p.line))
                    .bg(rgb(p.panel))
                    .children(rows.into_iter().enumerate().map(
                        |(i, (name, desc, icon, id, installed))| {
                            row()
                                .px_4()
                                .py_3()
                                .gap_3()
                                .when(i != 0, |el| el.border_t_1().border_color(rgb(p.line)))
                                .child(
                                    row()
                                        .size(px(36.))
                                        .rounded_md()
                                        .justify_center()
                                        .bg(rgb(p.light))
                                        .child(ico(icon, 18., p.accent)),
                                )
                                .child(
                                    col()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            txt(name, 14., p.fg).font_weight(FontWeight::SEMIBOLD),
                                        )
                                        .child(txt(i18n::tr(desc.into()), 12., p.muted).truncate()),
                                )
                                .child(txt(
                                    i18n::tr(if installed { "已安装" } else { "未安装" }.into()),
                                    12.,
                                    if installed { p.green } else { p.muted },
                                ))
                                .when(cfg!(windows) || !installed, |r| r.child(self.btn(
                                    if installed {
                                        "重新安装"
                                    } else {
                                        "下载安装"
                                    },
                                    "download",
                                    id,
                                    false,
                                    cx,
                                )))
                        },
                    )),
            )
    }

    fn dav_address(&self) -> String {
        let port = self
            .gateway
            .as_ref()
            .map_or(self.c.settings.dav_port, Gateway::port);
        format!("http://127.0.0.1:{port}")
    }

    fn dav_config(&self) -> Result<DavConfig> {
        let settings = &self.c.settings;
        let password = open_secret(&self.c.dav_password)?;
        ensure!(!password.is_empty(), "请先设置网关密码");
        ensure!(
            !settings.dav_lan || password.chars().count() >= 12,
            "局域网监听需要至少 12 位的独立密码"
        );
        Ok(DavConfig {
            username: settings.dav_user.clone(),
            password,
            port: self
                .gateway
                .as_ref()
                .map_or(settings.dav_port, Gateway::port),
            host: if settings.dav_lan {
                "0.0.0.0"
            } else {
                "127.0.0.1"
            }
            .into(),
            mappings: self.c.mappings.clone(),
        })
    }

    fn dav_sources(&self) -> Result<Vec<DavSource>> {
        let accounts = self
            .c
            .accounts
            .iter()
            .map(|a| Ok((a.id.as_str(), a.client()?)))
            .collect::<Result<std::collections::HashMap<_, _>>>()?;
        self.c
            .mounts
            .iter()
            .map(|m| {
                let client = if m.public() {
                    Client::public()
                } else {
                    accounts
                        .get(m.account.as_str())
                        .context("找不到仓库账户")?
                        .clone()
                };
                let data = self.data.clone();
                let mount = m.clone();
                Ok(DavSource {
                    client,
                    repo: m.repo.clone(),
                    public: m.public(),
                    root: m.root.clone(),
                    snapshot: Some(Arc::new(move |revision| {
                        gateway_snapshot(&data, &mount, revision)
                    })),
                })
            })
            .collect()
    }

    pub(super) fn refresh_gateway(&mut self) -> Result<()> {
        if self.gateway.is_some() {
            let sources = self.dav_sources()?;
            if let Some(gateway) = &mut self.gateway {
                gateway.refresh(sources, self.c.mappings.clone())?;
            }
        }
        Ok(())
    }

    fn start_gateway(&mut self) -> Result<()> {
        self.gateway = Some(Gateway::start(self.dav_config()?, self.dav_sources()?)?);
        self.note(format!("网关已启动    {}/dav/", self.dav_address()));
        Ok(())
    }

    fn mapping(&self) -> Result<&DavMapping> {
        self.c
            .mappings
            .get(self.dav_selected)
            .context("请先选择映射")
    }

    fn initial_link(&self) -> (String, String) {
        let Some(m) = &self.current else {
            return ("资料".into(), "public".into());
        };
        let mut src = source_path(m);
        let path = if self.archive.is_some() {
            self.folder.as_str()
        } else if self.selected.len() == 1 {
            self.files
                .get(*self.selected.first().unwrap())
                .map_or(self.folder.as_str(), |f| f.path.as_str())
        } else {
            self.folder.as_str()
        };
        let relative = if m.root.is_empty() {
            path
        } else {
            path.strip_prefix(&m.root).unwrap_or("").trim_matches('/')
        };
        src = join(&src, relative);
        let target = if path.is_empty() {
            basename(&m.repo.id)
        } else {
            basename(path)
        };
        (target.into(), src)
    }

    pub(super) fn dav_action(
        &mut self,
        id: &'static str,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        match id {
            id if id.starts_with("dav-tree-") => self.overview_action(id, cx)?,
            "gateway" if self.gateway.is_some() => {
                if self.drives.is_empty() {
                    self.gateway=None;
                    self.note("网关已停止");
                } else {
                    self.ask("dav-stop","停止网关","将同时卸载当前盘符。请确认没有文件正在写入。",vec![],true,w,cx);
                }
            }
            "gateway" if !self.c.dav_password.is_empty() => self.start_gateway()?,
            "gateway" | "dav-config" => {
                ensure!(self.drives.is_empty(), "调整连接设置前请先卸载盘符");
                self.ask(id,"WebDAV 连接设置",if cfg!(windows) {
                    "密码由 Windows 加密保存。端口被占用时会自动尝试相邻端口。"
                } else if self.c.settings.english {
                    "A nearby port is used if the selected port is busy."
                } else {
                    "端口被占用时会自动尝试相邻端口。"
                },
                    vec![("用户名",self.c.settings.dav_user.clone()),("端口",self.c.settings.dav_port.to_string()),
                        (if self.c.dav_password.is_empty() {"密码"} else {"新密码（留空保留）"},String::new())],false,w,cx)
            }
            "dav-auto" => {
                ensure!(self.c.settings.dav_auto || !self.c.dav_password.is_empty(),"请先设置网关密码");
                self.c.settings.dav_auto = !self.c.settings.dav_auto;
                self.save();
            }
            "dav-lan" => {
                ensure!(self.drives.is_empty(),"调整监听地址前请先卸载盘符");
                let lan=self.c.settings.dav_lan;
                self.ask(id,if lan {"仅限本机连接"} else {"允许局域网连接"},
                    if lan {"外部设备将无法连接本机网关。"} else {"将监听所有网卡。HTTP 会以明文发送登录信息，仅限可信网络。请使用独立密码。"},
                    if lan {vec![]} else {vec![("网关密码（至少 12 位）",String::new())]},!lan,w,cx);
            }
            "dav-refresh" => {
                if self.gateway.is_some() { self.refresh_gateway()?;self.note("网关已同步当前仓库和映射"); }
                else { self.note("启动网关时会自动加载当前仓库"); }
            }
            "dav-copy" | "dav-alist" | "dav-map-copy" => {
                let mut url=self.dav_address();
                if id=="dav-copy"{url.push_str("/dav/")}
                if id=="dav-map-copy" {
                    url=mapping_url(&url, &self.mapping()?.name);
                }
                cx.write_to_clipboard(ClipboardItem::new_string(url));
                self.note(if self.c.settings.dav_lan {"已复制本机地址，其他设备连接时请替换为局域网 IP"} else {"已复制连接地址"});
            }
            "dav-new" | "dav-rename" => {
                let new=id=="dav-new";
                self.ask(id,if new {"新建虚拟映射"} else {"修改映射名称"},"可在 /dav/ 下访问映射，也可通过同名根路径直接挂载。",
                    vec![("映射名称", if new {String::new()} else {self.mapping()?.name.clone()})],false,w,cx);
            }
            "dav-access" => {
                let mapping = self.mapping()?;
                if mapping.read_only {
                    self.ask(id, "允许写入映射",
                        &format!("允许客户端向「{}」上传、覆盖、删除、复制和移动文件。操作直接修改远端仓库，公共池仍为只读。",mapping.name),
                        vec![("输入此映射名称确认",String::new())], true,w,cx);
                } else { self.dav_submit(id,&[],cx)?; }
            }
            "dav-remove" | "dav-unlink" => self.ask(id,if id=="dav-remove" {"移除整个虚拟映射"} else {"移除选中项"},
                "只移除本地映射关系，远端文件会保留。",vec![],true,w,cx),
            "dav-link" | "dav-edit" | "dav-folder" => {
                let m=self.mapping()?;
                let editing=id=="dav-edit";
                let folder=id=="dav-folder" || editing && self.dav_link>=m.mounts.len();
                if folder {
                    let value=if editing {m.folders.get(self.dav_link-m.mounts.len()).context("请选择虚拟文件夹")?.clone()} else {String::new()};
                    self.ask(id,"虚拟文件夹","用 / 分隔多级目录。虚拟文件夹仅用于组织入口。",vec![("映射内路径",value)],false,w,cx);
                } else {
                    let (name,source)=if editing {
                        let link=m.mounts.get(self.dav_link).context("请选择映射来源")?;
                        (link.target.clone(),link.source.clone())
                    } else {self.initial_link()};
                    self.ask(id,if editing {"编辑映射来源"} else {"添加映射来源"},
                        "源路径可用 models、datasets 或 public 下的目录或文件。默认填入资源管理中选中的项目。",
                        vec![("映射内路径",name),("源路径",source)],false,w,cx);
                }
            }
            #[cfg(not(windows))]
            "dav-open" => {
                let gateway = self.gateway.as_ref().context("请先启动网关")?;
                cx.open_url(&format!("dav://127.0.0.1:{}/dav/", gateway.port()));
            }
            #[cfg(windows)]
            "dav-drive" | "dav-rclone-drive" => {
                ensure!(self.gateway.is_some(),"请先启动网关");
                ensure!(!self.c.settings.dav_lan,"Windows 直挂仅支持本机监听");
                let path=self.mapping().map(|m|format!("/{}/",m.name)).unwrap_or_else(|_|"/dav/".into());
                let rclone=id=="dav-rclone-drive";
                self.ask(id,if rclone {"挂载为本地磁盘"} else {"映射网络驱动器"},
                    if rclone {"需要 rclone 和 WinFsp。请以普通用户身份运行软件。"} else {"使用 Windows WebClient。单个文件受系统约 4 GiB 限制。"},
                    vec![("盘符","M".into()),("挂载路径（/dav/ 表示全部）",path)],false,w,cx);
            }
            #[cfg(windows)]
            "dav-unmount" => self.ask(id,"卸载盘符","请确认没有文件正在写入。",vec![("盘符",self.drives.last().context("没有挂载的盘符")?.0.to_string())],true,w,cx),
            #[cfg(windows)]
            "dav-webclient" => self.ask(id,"配置系统 WebClient",
                "将允许系统 WebClient 通过 HTTP 使用 Basic 身份验证，增大文件与目录限制并重启服务。此更改影响所有 WebDAV 连接，需要管理员授权。",
                vec![],true,w,cx),
            id if let Some(plugin) = plugin_for(id) => {
                let en=self.c.settings.english;
                let (name,info)=match plugin {
                    #[cfg(windows)]
                    Plugin::VsPlayer=>("VS-Player",if en {
                        "Install VS-GUI/VS-Player.exe as the external player. It requires shared FFmpeg. Existing settings will be kept."
                    } else {
                        "下载 VS-GUI/VS-Player.exe 单文件版并设为外部播放器。需要 FFmpeg 共享库，保留已有播放器与设置。"
                    }),
                    #[cfg(windows)]
                    Plugin::Ffmpeg=>("FFmpeg",if en {
                        "Install the latest dated archive from ffmpeg/. The previous installation will be kept in a backup folder."
                    } else {
                        "从 ffmpeg 目录按文件名日期选择最新压缩包。原版本会备份在插件目录中。"
                    }),
                    #[cfg(not(windows))]
                    Plugin::Ffmpeg=>("FFmpeg",if en {
                        "Download the latest Linux x86-64 build if no local FFmpeg is found. The size and SHA-256 will be checked before installation."
                    } else {
                        "本机未找到 FFmpeg 时，下载最新 Linux x86-64 版本，安装前校验大小及 SHA-256。"
                    }),
                    #[cfg(windows)]
                    Plugin::Rclone=>("rclone",if en {"About 19 MiB. Replaces the rclone directory."} else {"下载约 19 MiB。重新安装会替换 rclone 目录。"}),
                    #[cfg(windows)]
                    Plugin::WinFsp=>("WinFsp",if en {"About 2 MiB. Opens the Windows installer, which may require administrator rights."} else {"下载约 2 MiB。将启动系统 MSI 安装向导，可能需要管理员授权。"})
                };
                let title=if en {format!("Install {name}")} else {format!("安装 {name}")};
                self.ask(id,&title,&format!("{info}\nARXChem/Software-List"),vec![],false,w,cx)
            }
            _=>bail!("未知 WebDAV 操作"),
        }
        Ok(())
    }

    pub(super) fn dav_submit(
        &mut self,
        id: &'static str,
        values: &[String],
        _cx: &mut Cx,
    ) -> Result<()> {
        match id {
            "dav-stop" => {
                self.drives.clear();
                self.gateway = None;
                self.note("网关已停止");
            }
            "dav-config" | "gateway" | "dav-lan" => {
                if id == "dav-lan" {
                    if !self.c.settings.dav_lan {
                        ensure!(values[0].chars().count() >= 12, "局域网密码至少需要 12 位");
                        self.c.dav_password = seal(&values[0])?;
                    }
                    self.c.settings.dav_lan = !self.c.settings.dav_lan;
                } else {
                    let port = values[1].parse::<u16>().context("端口范围为 1 到 65535")?;
                    ensure!(port > 0, "端口不能为 0");
                    ensure!(
                        !values[0].is_empty() && !values[0].contains(':'),
                        "用户名不能为空或包含冒号"
                    );
                    let password = if values[2].is_empty() {
                        open_secret(&self.c.dav_password)?
                    } else {
                        values[2].clone()
                    };
                    ensure!(!password.is_empty(), "请设置网关密码");
                    ensure!(
                        !self.c.settings.dav_lan || password.chars().count() >= 12,
                        "局域网密码至少需要 12 位"
                    );
                    self.c.dav_password = seal(&password)?;
                    self.c.settings.dav_user = values[0].clone();
                    self.c.settings.dav_port = port;
                }
                self.c.save(&self.data)?;
                if self.gateway.take().is_some() || id == "gateway" {
                    self.start_gateway()?
                } else {
                    self.note("网关设置已保存")
                }
            }
            #[cfg(windows)]
            "dav-drive" | "dav-rclone-drive" => {
                let config = self.dav_config()?;
                let letter = drive_letter(&values[0])?;
                ensure!(
                    !self.drives.iter().any(|item| item.0 == letter),
                    "此盘符已挂载"
                );
                let path = values[1].clone();
                let app = self.app.clone();
                let port = config.port;
                let rclone = id == "dav-rclone-drive";
                self.work(
                    "正在挂载…",
                    move || config.mount(&app, letter, &path, rclone),
                    move |s, drive, _| {
                        ensure!(
                            s.gateway
                                .as_ref()
                                .is_some_and(|gateway| gateway.port() == port),
                            "网关配置已更改，请重新挂载"
                        );
                        s.drives.push((letter, drive));
                        s.note(format!("已挂载到 {letter}:"));
                        Ok(())
                    },
                );
            }
            #[cfg(windows)]
            "dav-unmount" => {
                let letter = drive_letter(&values[0])?;
                let index = self
                    .drives
                    .iter()
                    .position(|item| item.0 == letter)
                    .context("此盘符未挂载")?;
                let (_, drive) = self.drives.remove(index);
                self.work(
                    "正在卸载…",
                    move || {
                        drop(drive);
                        Ok(())
                    },
                    move |s, _, _| {
                        s.note(format!("已卸载 {letter}:"));
                        Ok(())
                    },
                );
            }
            #[cfg(windows)]
            "dav-webclient" => self.work(
                "正在等待系统授权…",
                integration::prepare_webclient,
                |s, _, _| {
                    s.note("Windows WebClient 配置完成");
                    Ok(())
                },
            ),
            id if let Some(plugin) = plugin_for(id) => {
                let app = self.app.clone();
                self.work(
                    "正在下载并校验插件…",
                    move || integration::install_plugin(&app, plugin),
                    move |s, path, _| {
                        #[cfg(windows)]
                        if plugin == Plugin::VsPlayer {
                            s.c.settings.select_player(path.clone());
                            s.c.save(&s.data)?;
                        }
                        s.note(format!("已安装 {}", path.display()));
                        Ok(())
                    },
                );
            }
            _ => self.edit_dav_mapping(id, values)?,
        }
        Ok(())
    }

    fn edit_dav_mapping(&mut self, id: &str, v: &[String]) -> Result<()> {
        let mut maps = self.c.mappings.clone();
        let mut index = self.dav_selected;
        let mut link = self.dav_link;
        if id == "dav-new" {
            maps.push(DavMapping {
                name: v[0].trim_matches('/').to_string(),
                ..Default::default()
            });
            index = maps.len() - 1;
            link = 0;
        } else {
            let m = maps.get_mut(index).context("请先选择映射")?;
            match id {
                "dav-rename" => m.name = v[0].trim_matches('/').to_string(),
                "dav-remove" => {
                    maps.remove(index);
                    index = index.min(maps.len().saturating_sub(1));
                    link = 0;
                }
                "dav-access" => {
                    if m.read_only {
                        ensure!(v.first() == Some(&m.name), "输入的名称不匹配");
                    }
                    m.read_only = !m.read_only;
                }
                "dav-unlink" => {
                    ensure!(
                        link < m.mounts.len() + m.folders.len(),
                        "请选择需要移除的映射项"
                    );
                    if link < m.mounts.len() {
                        m.mounts.remove(link);
                    } else {
                        m.folders.remove(link - m.mounts.len());
                    }
                    link = link.saturating_sub(1);
                }
                "dav-link" | "dav-folder" | "dav-edit" => {
                    let target = v[0].trim_matches('/').to_string();
                    if v.len() == 2 {
                        let entry = DavMount {
                            target,
                            source: v[1].trim_matches('/').to_string(),
                        };
                        if id == "dav-edit" {
                            *m.mounts.get_mut(link).context("请选择来源")? = entry;
                        } else {
                            link = m.mounts.len();
                            m.mounts.push(entry);
                        }
                    } else if id == "dav-edit" {
                        let idx = link.checked_sub(m.mounts.len()).context("请选择虚拟目录")?;
                        *m.folders.get_mut(idx).context("请选择虚拟目录")? = target;
                    } else {
                        link = m.mounts.len() + m.folders.len();
                        m.folders.push(target);
                    }
                }
                _ => bail!("未知映射操作"),
            }
        }
        let mut names = HashSet::new();
        for m in &maps {
            m.validate()?;
            ensure!(names.insert(m.name.to_lowercase()), "映射名称已存在");
            let mut paths = HashSet::new();
            ensure!(
                m.folders
                    .iter()
                    .chain(m.mounts.iter().map(|l| &l.target))
                    .all(|s| paths.insert(s.to_lowercase())),
                "映射内路径已存在"
            );
        }
        let old = std::mem::replace(&mut self.c.mappings, maps);
        if let Err(error) = self.c.save(&self.data) {
            self.c.mappings = old;
            return Err(error);
        }
        self.dav_selected = index;
        self.dav_link = link;
        self.refresh_gateway()?;
        self.note("虚拟映射已更新");
        Ok(())
    }
}

/// Old QSettings stored JSON in an INI string. New destructive DAV verbs
/// require a fresh opt-in even for mappings that previously allowed PUT.
pub(super) fn import_legacy_dav(c: &mut Config, text: &str) -> Result<()> {
    let values = ini(text);
    if c.dav_password.is_empty()
        && let Some(raw) = values.get("alist/password")
        && let Some(password) = raw
            .strip_prefix("p:")
            .map(str::to_owned)
            .or_else(|| open_secret(raw).ok())
        && !password.is_empty()
    {
        c.dav_password = seal(&password)?;
    }
    if let Some(raw) = values.get("webdav/custom_mappings") {
        let maps = serde_json::from_str::<Vec<DavMapping>>(raw)
            .or_else(|_| serde_json::from_str(&raw.replace("\\\"", "\"")))
            .unwrap_or_default();
        for mut mapping in maps {
            mapping.read_only = true;
            if mapping.validate().is_ok()
                && !c
                    .mappings
                    .iter()
                    .any(|m| m.name.eq_ignore_ascii_case(&mapping.name))
            {
                c.mappings.push(mapping);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Config, Mount, Result, drive_letter, import_legacy_dav, source_path};

    #[cfg(debug_assertions)]
    #[gpui_kit::test]
    fn platform_plugin_and_drive_buttons(cx: &mut gpui_kit::TestAppContext) {
        use crate::ui_tests::{click, with_explorer};
        with_explorer(cx, |ui, manager| {
            click(ui, "page-6");
            for id in ["dav-webclient", "dav-drive", "dav-rclone-drive"] {
                assert_eq!(ui.debug_bounds(id).is_some(), cfg!(windows), "{id}");
            }
            click(ui, "page-0");
            click(ui, "settings-tab-4");
            for id in ["dav-vs-player", "dav-rclone", "dav-winfsp"] {
                assert_eq!(ui.debug_bounds(id).is_some(), cfg!(windows), "{id}");
                assert_eq!(super::plugin_for(id).is_some(), cfg!(windows));
            }
            let local = ui.update(|_, cx| {
                let tools = manager.read(cx).app.join("embedded-tools");
                manager_integrations::find_ffmpeg(&tools).is_some()
            });
            assert_eq!(
                ui.debug_bounds("dav-ffmpeg").is_some(),
                cfg!(windows) || !local
            );
            if cfg!(windows) || !local {
                click(ui, "dav-ffmpeg");
                ui.update(|_, cx| {
                    assert_eq!(manager.read(cx).form.as_ref().unwrap().action, "dav-ffmpeg")
                });
                click(ui, "cancel");
            }
        });
    }

    #[test]
    fn legacy_dav_preserves_paths_without_enabling_deletes() -> Result<()> {
        let raw = r#"[webdav]
custom_mappings="[{\"name\":\"资料\",\"read_only\":false,\"mounts\":[{\"target\":\"说明\",\"source\":\"datasets/a/b/README.md\"}]}]"
"#;
        let mut c = Config::default();
        import_legacy_dav(&mut c, raw)?;
        import_legacy_dav(&mut c, raw)?;
        assert_eq!(c.mappings.len(), 1);
        assert!(c.mappings[0].read_only);
        assert_eq!(c.mappings[0].mounts[0].source, "datasets/a/b/README.md");
        Ok(())
    }

    #[test]
    fn drive_and_public_path() -> Result<()> {
        assert_eq!(drive_letter("m:")?, 'M');
        assert!(drive_letter("m:folder").is_err());
        let m = Mount::parse("https://modelscope.cn/datasets/owner/data/files/a/b")?;
        assert_eq!(source_path(&m), "public/owner@data [dataset] [a@b]");
        Ok(())
    }
}
