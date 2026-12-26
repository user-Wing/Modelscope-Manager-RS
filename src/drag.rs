use super::*;

// Keep the listing alive while dragging so a refresh cannot retarget row indices.
struct Dragged {
    listing: Arc<Vec<FileEntry>>,
    index: usize,
    mount: String,
}
struct Badge {
    text: String,
    accent: u32,
    on_accent: u32,
}
impl Render for Badge {
    fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pt_3().pl_3().child(
            row()
                .gap_2()
                .px_3()
                .h(px(32.))
                .max_w(px(280.))
                .rounded_md()
                .shadow_md()
                .bg(rgb(self.accent))
                .child(ico(
                    if w.modifiers().control {
                        "copy"
                    } else {
                        "folder-input"
                    },
                    15.,
                    self.on_accent,
                ))
                .child(strong(&self.text, 13., self.on_accent)),
        )
    }
}

impl Manager {
    pub(super) fn drag_source(&self, el: Stateful<Div>, index: usize, cx: &Cx) -> Stateful<Div> {
        if self.archive.is_some() || self.current.as_ref().is_none_or(Mount::public) {
            return el;
        }
        let info = Dragged {
            listing: self.files.clone(),
            index,
            mount: self.c.active.clone(),
        };
        let p = self.pal(cx);
        let text = if self.selected.contains(&index) && self.selected.len() > 1 {
            format!(
                "{} {}",
                self.selected.len(),
                if self.c.settings.english {
                    "items"
                } else {
                    "项"
                }
            )
        } else {
            basename(&self.files[index].path).to_owned()
        };
        el.on_drag(info, move |_, _, _, cx| {
            cx.new(|_| Badge {
                text: text.clone(),
                accent: p.accent,
                on_accent: p.on_accent,
            })
        })
    }

    pub(super) fn folder_drop(&self, el: Stateful<Div>, dest: &str, cx: &Cx) -> Stateful<Div> {
        if self.archive.is_some() || self.current.as_ref().is_none_or(Mount::public) {
            return el;
        }
        let p = self.pal(cx);
        let folder = dest.to_owned();
        let upload = folder.clone();
        el.drag_over::<Dragged>(move |style, _, _, _| {
            style
                .bg(rgb(p.light))
                .border_1()
                .border_color(rgb(p.accent))
        })
        .drag_over::<ExternalPaths>(move |style, _, _, _| {
            style
                .bg(rgb(p.light))
                .border_1()
                .border_color(rgb(p.accent))
        })
        .on_drop(cx.listener(move |s, drag: &Dragged, w, cx| {
            cx.stop_propagation();
            if let Err(err) = s.drop_remote(drag, &folder, !w.modifiers().control) {
                s.error(err);
            }
            s.focus.focus(w, cx);
            cx.notify();
        }))
        .on_drop(cx.listener(move |s, paths: &ExternalPaths, _, cx| {
            cx.stop_propagation();
            if s.form.is_none()
                && let Err(err) = s.upload_to(paths.paths().to_vec(), upload.clone())
            {
                s.error(err);
            }
            cx.notify();
        }))
    }

    fn drop_remote(&mut self, drag: &Dragged, dest: &str, move_source: bool) -> Result<()> {
        let m = self.mount(true)?;
        ensure!(
            Arc::ptr_eq(&self.files, &drag.listing),
            "源目录已变化，请刷新后重试"
        );
        let paths = if self.selected.contains(&drag.index) {
            self.selected
                .iter()
                .map(|i| self.files[*i].path.clone())
                .collect()
        } else {
            vec![self.files[drag.index].path.clone()]
        };
        let changes = file_clipboard::destinations(&drag.mount, &m, dest, &paths)?;
        self.change_paths(m, changes, move_source)
    }
}
