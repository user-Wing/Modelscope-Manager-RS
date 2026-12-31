use super::*;

pub(super) fn crumbs(root: &str, folder: &str) -> Vec<(String, String)> {
    let mut path = root.to_owned();
    folder
        .strip_prefix(root)
        .unwrap_or("")
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|part| {
            path = join(&path, part);
            (part.to_owned(), path.clone())
        })
        .collect()
}

fn resolve(input: &str, root: &str, files: &[FileEntry]) -> Result<String> {
    let raw = input.trim().replace('\\', "/");
    let value = raw.trim_matches('/');
    if value.is_empty() {
        return Ok(root.to_owned());
    }
    validate_path(value)?;
    ensure!(value == root || inside(value, root), "无法跳出当前挂载目录");
    ensure!(
        value == root || files.iter().any(|e| e.is_dir && e.path == value),
        "目录不存在，请检查路径"
    );
    Ok(value.to_owned())
}
impl Manager {
    pub(super) fn begin_address(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.page != 1 || self.current.is_none() || self.form.is_some() {
            return;
        }
        self.editing = true;
        self.popup = None;
        let value = format!("/{}", self.folder);
        self.address.update(cx, |i, cx| {
            i.set_value(value, w, cx);
            i.focus(w, cx);
            i.select_all(w, cx)
        });
        cx.notify();
    }
    pub(super) fn enter_address(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(m) = &self.current else { return };
        let root = if self.archive.is_some() { "" } else { &m.root };
        match resolve(&self.address.read(cx).value(), root, &self.files) {
            Ok(path) => {
                self.navigate(path, w, cx);
                self.note("就绪")
            }
            Err(e) => self.error(e),
        }
        cx.notify();
    }
    pub(super) fn address_bar(&self, m: &Mount, cx: &Cx) -> Div {
        let p = self.pal(cx);
        let base = row()
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .rounded_md()
            .bg(rgb(p.bg));
        if self.editing {
            return base
                .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                    s.editing = false;
                    cx.notify()
                }))
                .child(div().flex_1().min_w_0().child(Input::new(&self.address)));
        }
        let (label, root) = if let Some(path) = &self.archive {
            (basename(path).to_string(), String::new())
        } else {
            (join(&m.repo.id, &m.root), m.root.clone())
        };
        let mut links = row()
            .id("crumb-links")
            .h_full()
            .min_w_0()
            .overflow_x_scroll();
        for (i, (name, path)) in std::iter::once((label, root.clone()))
            .chain(crumbs(&root, &self.folder))
            .enumerate()
        {
            let current = path == self.folder;
            links = links.child(
                row()
                    .id(("crumb", i))
                    .debug_selector(|| format!("crumb-{i}"))
                    .map(|el| self.folder_drop(el, &path, cx))
                    .h_full()
                    .cursor_pointer()
                    .px_1()
                    .gap_1()
                    .rounded_md()
                    .flex_none()
                    .hover(move |d| d.bg(rgb(p.light)))
                    .child(ico(
                        if i == 0 {
                            if self.archive.is_some() {
                                "archive"
                            } else {
                                "folder"
                            }
                        } else {
                            "chevron-right"
                        },
                        14.,
                        if i == 0 { p.accent } else { p.muted },
                    ))
                    .child(txt(name, 13., if current { p.fg } else { p.muted }).max_w(px(220.)))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        s.navigate(path.clone(), w, cx)
                    })),
            );
        }
        base.child(links).child(
            div()
                .id("address-blank")
                .debug_selector(|| "address-blank".into())
                .flex_1()
                .min_w(px(42.))
                .h_full()
                .cursor_text()
                .on_click(cx.listener(|s, _, w, cx| s.begin_address(w, cx))),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::{FileEntry, crumbs, resolve};
    #[test]
    fn clicks_target_exact_ancestors_without_leaving_mount() {
        assert_eq!(
            crumbs("models/one", "models/one/目录/子目录"),
            [
                ("目录".into(), "models/one/目录".into()),
                ("子目录".into(), "models/one/目录/子目录".into())
            ]
        );
        assert!(crumbs("a", "a").is_empty());
        assert_eq!(crumbs("", "a/b")[0].1, "a");
    }
    #[test]
    fn typed_path_selects_folders_and_respects_scope() {
        let files = [
            FileEntry {
                path: "a/b".into(),
                is_dir: true,
                ..Default::default()
            },
            FileEntry {
                path: "a/b/x".into(),
                ..Default::default()
            },
        ];
        assert_eq!(resolve(r"\a\b\", "a", &files).unwrap(), "a/b");
        assert_eq!(resolve("/", "a", &files).unwrap(), "a");
        for p in ["a/b/x", "a/c", "a/../c", "ab", "/x"] {
            assert!(resolve(p, "a", &files).is_err())
        }
    }
}
