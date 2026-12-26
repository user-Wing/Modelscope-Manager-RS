use super::*;
use gpui_kit::component::tooltip::Tooltip;
use std::collections::BTreeSet;

pub(super) struct Target {
    mounts: Vec<(Mount, String)>,
    selected: usize,
    folders: Vec<String>,
    path: Entity<InputState>,
    load: Option<Task<()>>,
}

pub(super) fn destination(text: &str, root: &str) -> Result<String> {
    let path = text.trim().trim_matches('/');
    if !path.is_empty() {
        validate_path(path)?;
    }
    ensure!(path == root || inside(path, root), "无法跳出当前挂载目录");
    Ok(path.to_owned())
}

pub(super) fn directories(files: &[FileEntry], root: &str) -> Vec<String> {
    let mut folders = BTreeSet::from([root.to_owned()]);
    for file in files {
        if !inside(&file.path, root) || validate_path(&file.path).is_err() {
            continue;
        }
        let mut path = if file.is_dir {
            &file.path[..]
        } else {
            parent(&file.path)
        };
        while !path.is_empty() && path != root && folders.insert(path.into()) {
            path = parent(path);
        }
    }
    folders.into_iter().collect()
}

impl Target {
    fn browse(&mut self, owner: &Entity<Manager>, refresh: bool, cx: &mut EditorCx<Self>) {
        self.load = None;
        let Some((mount, _)) = self.mounts.get(self.selected) else {
            return;
        };
        let mount = mount.clone();
        self.folders = vec![mount.root.clone()];
        let manager = owner.read(cx);
        let current = (!refresh
            && manager.archive.is_none()
            && manager
                .current
                .as_ref()
                .is_some_and(|m| m.key() == mount.key())
            && !manager.files.is_empty())
        .then(|| manager.files.clone());
        let account = manager
            .c
            .accounts
            .iter()
            .find(|a| a.id == mount.account)
            .cloned();
        let data = manager.data.clone();
        let folders = cx.background_spawn(async move {
            if let Some(files) = current {
                return Ok(directories(&files, &mount.root));
            }
            if !refresh {
                let files = cache(&data, &mount, None)?;
                if !files.is_empty() {
                    return Ok(directories(&files, &mount.root));
                }
            }
            let files = account
                .context("请重新选择图床账户")?
                .client()?
                .list_files_with_dates(&mount.repo)?;
            cache(&data, &mount, Some(&files))?;
            Ok::<_, anyhow::Error>(directories(&files, &mount.root))
        });
        // Replacing the task cancels delivery of an older repository's list.
        self.load = Some(cx.spawn(async move |editor, cx| {
            let folders = folders.await;
            let _ = editor.update(cx, |s, cx| {
                s.draft.load = None;
                match folders {
                    Ok(paths) => s.draft.folders = paths,
                    Err(e) => s.error = i18n::tr(format!("{e:#}")),
                }
                cx.notify();
            });
        }));
    }

    fn set_path(&self, path: String, w: &mut Window, cx: &mut EditorCx<Self>) {
        self.path
            .update(cx, |input, cx| input.set_value(format!("/{path}"), w, cx));
    }

    fn list(&self, repo: bool, p: Palette, cx: &EditorCx<Self>) -> Div {
        let id = if repo { "image-repo" } else { "image-folder" };
        let count = if repo {
            self.mounts.len()
        } else {
            self.folders.len()
        };
        col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .h_full()
            .border_1()
            .border_color(rgb(p.line))
            .rounded_md()
            .overflow_hidden()
            .child(
                uniform_list(
                    id,
                    count,
                    cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                        let draft = &s.draft;
                        let path = draft.path.read(cx).value();
                        range
                            .map(|i| {
                                let (title, selected) = if repo {
                                    let (m, label) = &draft.mounts[i];
                                    (
                                        format!("{label}  ·  {}", join(&m.repo.id, &m.root)),
                                        draft.selected == i,
                                    )
                                } else {
                                    let folder = &draft.folders[i];
                                    (format!("/{folder}"), folder == path.trim_matches('/'))
                                };
                                row()
                                    .id((id, i))
                                    .debug_selector(move || format!("{id}-{i}"))
                                    .h(px(36.))
                                    .w_full()
                                    .gap_2()
                                    .px_2()
                                    .cursor_pointer()
                                    .aria_selected(selected)
                                    .border_l_2()
                                    .border_color(rgb(if selected { p.accent } else { p.panel }))
                                    .when(selected, |e| {
                                        e.bg(rgb(p.light)).font_weight(FontWeight::SEMIBOLD)
                                    })
                                    .hover(move |e| e.bg(rgb(p.hover)).border_color(rgb(p.accent)))
                                    .child(ico(
                                        if repo { "database" } else { "folder" },
                                        15.,
                                        if selected { p.accent } else { p.muted },
                                    ))
                                    .child(txt(&title, 13., p.fg).flex_1().min_w_0())
                                    .when(selected, |e| e.child(selection_mark(id, i, p.accent)))
                                    .tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx))
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        s.error.clear();
                                        if repo {
                                            if let Some(owner) = s.manager.upgrade() {
                                                s.draft.selected = i;
                                                s.draft.set_path(
                                                    s.draft.mounts[i].0.root.clone(),
                                                    w,
                                                    cx,
                                                );
                                                s.draft.browse(&owner, false, cx);
                                            }
                                        } else {
                                            s.draft.set_path(s.draft.folders[i].clone(), w, cx);
                                        }
                                        cx.notify();
                                    }))
                            })
                            .collect()
                    }),
                )
                .flex_1()
                .min_h_0(),
            )
    }
}

impl Draft for Target {
    fn title(en: bool) -> &'static str {
        label(en, "图床仓库和文件夹", "Image repository and folder")
    }

    fn new(owner: &Entity<Manager>, window: &mut Window, cx: &mut EditorCx<Self>) -> Self {
        let manager = owner.read(cx);
        let c = &manager.c;
        let mounts = c
            .mounts
            .iter()
            .filter(|m| !m.public())
            .filter_map(|m| {
                let account = c.accounts.iter().find(|a| a.id == m.account)?;
                let kind = if m.repo.kind == "dataset" {
                    label(c.settings.english, "数据集", "Dataset")
                } else {
                    label(c.settings.english, "模型", "Model")
                };
                Some((m.clone(), format!("{} · {kind}", account.label)))
            })
            .collect::<Vec<_>>();
        let index = |m: &Mount| mounts.iter().position(|(item, _)| item.key() == m.key());
        let saved = c.image_target.as_ref().and_then(index);
        let selected = saved
            .or_else(|| manager.current.as_ref().and_then(index))
            .unwrap_or(0);
        let path = if saved.is_some() {
            c.settings.image_dir.clone()
        } else {
            mounts
                .get(selected)
                .map(|(m, _)| join(&m.root, &c.settings.image_dir))
                .unwrap_or_default()
        };
        let path = cx.new(|cx| InputState::new(window, cx).default_value(format!("/{path}")));
        cx.subscribe(&path, |editor, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                editor.error.clear();
                cx.notify();
            }
        })
        .detach();
        let mut draft = Self {
            mounts,
            selected,
            folders: vec![],
            path,
            load: None,
        };
        draft.browse(owner, false, cx);
        draft
    }

    fn controls(&self, en: bool, p: Palette, cx: &EditorCx<Self>) -> Div {
        if self.mounts.is_empty() {
            return col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_2()
                .child(ico("folder", 28., p.muted))
                .child(txt(
                    label(
                        en,
                        "请先添加有写权限的账户仓库",
                        "Add an account with a writable repository first",
                    ),
                    14.,
                    p.fg,
                ));
        }
        col()
            .flex_1()
            .min_h_0()
            .gap_3()
            .p_5()
            .child(
                row()
                    .gap_2()
                    .child(
                        action_button(
                            "image-current",
                            label(en, "使用文件页当前位置", "Use current Files location"),
                            p,
                            false,
                        )
                        .on_click(cx.listener(move |s, _, w, cx| {
                            let Some(owner) = s.manager.upgrade() else {
                                return;
                            };
                            let manager = owner.read(cx);
                            let index = manager
                                .current
                                .as_ref()
                                .filter(|_| manager.archive.is_none())
                                .and_then(|m| {
                                    s.draft
                                        .mounts
                                        .iter()
                                        .position(|(item, _)| item.key() == m.key())
                                });
                            if let Some(i) = index {
                                let folder = manager.folder.clone();
                                s.error.clear();
                                s.draft.selected = i;
                                s.draft.set_path(folder, w, cx);
                                s.draft.browse(&owner, false, cx);
                            } else {
                                s.error = label(
                                    en,
                                    "请在文件页打开可写仓库中的目录",
                                    "Open a writable repository folder in Files",
                                )
                                .into();
                            }
                            cx.notify();
                        })),
                    )
                    .child(spacer())
                    .when(self.load.is_some(), |d| {
                        d.child(txt(
                            label(en, "正在读取目录…", "Loading folders…"),
                            12.,
                            p.muted,
                        ))
                    })
                    .child(
                        action_button(
                            "image-refresh",
                            label(en, "刷新目录", "Refresh folders"),
                            p,
                            false,
                        )
                        .on_click(cx.listener(|s, _, _, cx| {
                            if let Some(owner) = s.manager.upgrade() {
                                s.error.clear();
                                s.draft.browse(&owner, true, cx);
                                cx.notify();
                            }
                        })),
                    ),
            )
            .child(
                row()
                    .gap_3()
                    .child(
                        strong(label(en, "账户仓库", "Account repositories"), 13., p.fg).flex_1(),
                    )
                    .child(strong(label(en, "文件夹", "Folders"), 13., p.fg).flex_1()),
            )
            .child(
                row()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .child(self.list(true, p, cx))
                    .child(self.list(false, p, cx)),
            )
            .child(
                row()
                    .gap_3()
                    .child(txt(label(en, "仓库内路径", "Repository path"), 13., p.fg))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.path).id("image-path")),
                    ),
            )
            .child(txt(
                label(
                    en,
                    "可输入新目录，首次上传时按年、月创建子目录。",
                    "You can enter a new folder. Uploads are grouped by year and month.",
                ),
                12.,
                p.muted,
            ))
    }

    fn apply(&self, config: &mut Config, cx: &App) -> Result<()> {
        let (m, _) = self
            .mounts
            .get(self.selected)
            .context("请先打开有写权限的账户仓库")?;
        ensure!(
            config.mounts.iter().any(|item| item.key() == m.key())
                && config.accounts.iter().any(|a| a.id == m.account),
            "请重新选择图床账户"
        );
        let dir = destination(&self.path.read(cx).value(), &m.root)?;
        config.image_target = Some(m.clone());
        config.settings.image_dir = dir;
        Ok(())
    }
}
