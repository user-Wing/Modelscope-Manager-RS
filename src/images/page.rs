use super::avif_options;
use crate::*;
use gpui_kit::base::{Button, Root};
use std::any::TypeId;

mod encoding;
mod target;
#[cfg(all(test, debug_assertions))]
mod tests;

fn label(en: bool, zh: &'static str, english: &'static str) -> &'static str {
    if en { english } else { zh }
}

fn editor_button(
    id: impl Into<ElementId>,
    title: &'static str,
    p: Palette,
    filled: bool,
) -> Button {
    Button::new(id)
        .accessibility_label(title)
        .h(px(34.))
        .px(px(8.))
        .gap(px(5.))
        .rounded(px(7.))
        .cursor_pointer()
        .border_1()
        .bg(rgb(if filled { p.accent } else { p.panel }))
        .border_color(rgb(if filled { p.accent } else { p.line }))
        .text_size(px(13.))
        .text_color(rgb(if filled { p.on_accent } else { p.fg }))
        .when(filled, |b| b.font_weight(FontWeight::SEMIBOLD))
        .hover(move |b| {
            if filled {
                b.border_color(rgb(p.on_accent)).shadow_sm()
            } else {
                b.bg(rgb(p.hover)).border_color(rgb(p.accent))
            }
        })
        .focus_visible(move |b| b.border_color(rgb(p.fg)))
        .active(move |b| b.border_color(rgb(p.fg)))
}

fn action_button(id: &'static str, title: &'static str, p: Palette, primary: bool) -> Button {
    editor_button(id, title, p, primary)
        .min_w(px(78.))
        .px_3()
        .child(title)
}

fn selection_mark(id: &'static str, index: usize, color: u32) -> Div {
    div()
        .size(px(14.))
        .flex_none()
        .debug_selector(move || format!("{id}-check-{index}"))
        .child(ico("check", 14., color))
}

impl Manager {
    pub(crate) fn images_view(&self, cx: &mut Cx) -> impl IntoElement {
        let p = self.pal(cx);
        let s = &self.c.settings;
        let en = s.english;
        let destination = self
            .c
            .image_target
            .as_ref()
            .map(|m| format!("{}   /{}", m.repo.id, s.image_dir))
            .unwrap_or_else(|| label(en, "尚未选择上传目录", "No upload folder selected").into());
        let format = if s.avif {
            format!(
                "AVIF  ·  {}  ·  Q{}",
                avif_options(s).pixel_format(),
                s.quality
            )
        } else {
            i18n::tr("保留原图".into())
        };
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
                    .child(self.btn(
                        label(en, "仓库和文件夹", "Repository and folder"),
                        "folder",
                        "job-image-target",
                        false,
                        cx,
                    ))
                    .child(self.btn(
                        label(en, "编码方式", "Encoding"),
                        "settings-2",
                        "job-image-settings",
                        false,
                        cx,
                    ))
                    .child(spacer())
                    .child(self.btn("Typora 命令", "terminal", "job-command", false, cx)),
            )
            .child(
                row()
                    .gap_2()
                    .flex_none()
                    .child(ico("folder-check", 15., p.muted))
                    .child(txt(destination, 13., p.fg).flex_1().min_w_0())
                    .child(txt(format, 12., p.accent).flex_none()),
            )
            .child(
                row()
                    .flex_none()
                    .p_5()
                    .gap_3()
                    .border_1()
                    .border_color(rgb(p.line))
                    .rounded_lg()
                    .bg(rgb(p.light))
                    .child(ico("image-plus", 30., p.accent))
                    .child(
                        col()
                            .min_w_0()
                            .gap_1()
                            .child(strong(
                                i18n::tr("拖入图片或按 Ctrl + V 粘贴".into()),
                                15.,
                                p.fg,
                            ))
                            .child(txt(
                                i18n::tr("按年月归档，上传成功后自动复制链接".into()),
                                12.,
                                p.muted,
                            )),
                    )
                    .child(spacer())
                    .child(self.btn("粘贴", "clipboard", "job-paste", false, cx))
                    .child(self.btn("选择图片", "upload", "job-image-select", true, cx)),
            )
            .child(
                row()
                    .gap_2()
                    .flex_none()
                    .child(strong(i18n::tr("图片记录".into()), 14., p.fg))
                    .child(spacer())
                    .child(self.btn("Markdown", "copy", "job-markdown", false, cx))
                    .child(self.btn("定位缓存", "folder-open", "job-reveal", false, cx))
                    .child(div().w(px(210.)).child(Input::new(&self.task_query))),
            )
            .child(
                col()
                    .flex_1()
                    .min_h_0()
                    .border_1()
                    .border_color(rgb(p.line))
                    .rounded_lg()
                    .overflow_hidden()
                    .bg(rgb(p.panel))
                    .child(self.job_table(cx)),
            )
    }

    pub(crate) fn image_options(
        &mut self,
        id: &'static str,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Result<()> {
        match id {
            "job-image-target" => open::<target::Target>(w, cx, 760., 540.),
            "job-image-settings" => open::<encoding::Encoding>(w, cx, 600., 490.),
            _ => unreachable!(),
        }
    }
}

struct Editor<T> {
    manager: WeakEntity<Manager>,
    focus: FocusHandle,
    draft: T,
    error: String,
}

type EditorCx<'a, T> = Context<'a, Editor<T>>;

trait Draft: Sized + 'static {
    fn title(en: bool) -> &'static str;
    fn new(manager: &Entity<Manager>, window: &mut Window, cx: &mut EditorCx<Self>) -> Self;
    fn controls(&self, en: bool, p: Palette, cx: &EditorCx<Self>) -> Div;
    fn apply(&self, config: &mut Config, cx: &App) -> Result<()>;
}

fn open<T: Draft>(w: &Window, cx: &mut Cx, width: f32, height: f32) -> Result<()> {
    // Bring back an existing draft instead of allowing two editors to overwrite it.
    for handle in cx.windows() {
        if let Some(root) = handle.downcast::<Root>()
            && root
                .read(cx)
                .is_ok_and(|v| v.view().entity_type() == TypeId::of::<Editor<T>>())
        {
            return cx.update_window(handle, |_, w, _| w.activate_window());
        }
    }
    let manager = cx.entity();
    let display = w.display(cx).map(|d| d.id());
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::centered(
            display,
            size(px(width), px(height)),
            cx,
        )),
        window_min_size: Some(size(px(width - 32.), px(height - 32.))),
        ..TitleBar::window_options()
    };
    let opened = gpui_kit::open_window(opts, cx, move |window, cx| {
        cx.new(|cx| {
            cx.observe_release_in(&manager, window, |_, _, w, _| w.remove_window())
                .detach();
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            Editor {
                manager: manager.downgrade(),
                focus,
                draft: T::new(&manager, window, cx),
                error: String::new(),
            }
        })
    });
    cx.spawn(async move |owner, cx| {
        if let Err(e) = opened.await {
            let _ = owner.update(cx, |s, cx| {
                s.error(e);
                cx.notify();
            });
        }
    })
    .detach();
    Ok(())
}

impl<T: Draft> Editor<T> {
    fn save(&mut self, w: &mut Window, cx: &mut EditorCx<T>) {
        let saved = self.manager.update(cx, |manager, cx| -> Result<()> {
            let mut config = manager.c.clone();
            self.draft.apply(&mut config, cx)?;
            config.save(&manager.data)?;
            manager.c = config;
            manager.note("已更新图床设置");
            cx.notify();
            Ok(())
        });
        match saved.and_then(|v| v) {
            Ok(()) => w.remove_window(),
            Err(e) => {
                self.error = i18n::tr(format!("{e:#}"));
                cx.notify();
            }
        }
    }
}

impl<T: Draft> Render for Editor<T> {
    fn render(&mut self, w: &mut Window, cx: &mut EditorCx<T>) -> impl IntoElement {
        let Some(owner) = self.manager.upgrade() else {
            return div();
        };
        let manager = owner.read(cx);
        let p = manager.pal(cx);
        let en = manager.c.settings.english;
        let title = T::title(en);
        w.set_window_title(title);
        col()
            .size_full()
            .track_focus(&self.focus)
            .bg(rgb(p.panel))
            .text_color(rgb(p.fg))
            .font_family(manager.c.settings.font.clone())
            .text_size(px(13.))
            .capture_key_down(|e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    w.remove_window()
                }
            })
            .child(
                TitleBar::new()
                    .bg(rgb(p.bg))
                    .border_color(rgb(p.line))
                    .child(
                        row()
                            .w_full()
                            .justify_center()
                            .child(strong(title, 13., p.fg)),
                    ),
            )
            .child(self.draft.controls(en, p, cx))
            .child(
                row()
                    .flex_none()
                    .gap_2()
                    .p_4()
                    .border_t_1()
                    .border_color(rgb(p.line))
                    .child(txt(self.error.clone(), 12., p.red).flex_1().min_w_0())
                    .child(
                        action_button("image-cancel", label(en, "取消", "Cancel"), p, false)
                            .on_click(|_, w, _| w.remove_window()),
                    )
                    .child(
                        action_button("image-save", label(en, "保存", "Save"), p, true)
                            .on_click(cx.listener(|s, _, w, cx| s.save(w, cx))),
                    ),
            )
    }
}
