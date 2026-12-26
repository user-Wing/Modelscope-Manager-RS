use super::*;
use manager_transfers::AvifOptions;

pub(super) struct Encoding {
    avif: bool,
    quality: Entity<InputState>,
    speed: Entity<InputState>,
    options: AvifOptions,
}

impl Encoding {
    fn choices(
        &self,
        title: &'static str,
        id: &'static str,
        items: &[&'static str],
        selected: &str,
        p: Palette,
        cx: &EditorCx<Self>,
    ) -> Div {
        let disabled = !self.avif && id != "image-format";
        row()
            .w_full()
            .gap_2()
            .child(
                txt(title, 13., if disabled { p.muted } else { p.fg })
                    .w(px(126.))
                    .flex_none(),
            )
            .children(items.iter().copied().enumerate().map(|(index, item)| {
                let chosen = item == selected;
                editor_button((id, index), item, p, chosen && !disabled)
                    .flex_1()
                    .min_w_0()
                    .disabled(disabled)
                    .when(disabled, |b| {
                        b.cursor_not_allowed()
                            .bg(rgb(p.bg))
                            .text_color(rgb(p.muted).opacity(0.72))
                    })
                    .selected(chosen)
                    .aria_selected(chosen)
                    .when(chosen, |b| {
                        b.child(selection_mark(
                            id,
                            index,
                            if disabled { p.muted } else { p.on_accent },
                        ))
                    })
                    .child(item)
                    .on_click(cx.listener(move |editor, _, _, cx| {
                        let draft = &mut editor.draft;
                        match id {
                            "image-format" => draft.avif = index == 1,
                            "image-chroma" => {
                                draft.options.chroma = if index == 0 { "auto" } else { item }.into()
                            }
                            "image-depth" => draft.options.depth = [0, 8, 10, 12][index],
                            "image-metadata" => draft.options.keep_metadata = index == 1,
                            _ => unreachable!(),
                        }
                        editor.error.clear();
                        cx.notify();
                    }))
            }))
    }
}

impl Draft for Encoding {
    fn title(en: bool) -> &'static str {
        label(en, "图床编码方式", "Image encoding")
    }

    fn new(manager: &Entity<Manager>, window: &mut Window, cx: &mut EditorCx<Self>) -> Self {
        let s = &manager.read(cx).c.settings;
        let avif = s.avif;
        let options = avif_options(s);
        let quality =
            cx.new(|cx| InputState::new(window, cx).default_value(options.quality.to_string()));
        let speed =
            cx.new(|cx| InputState::new(window, cx).default_value(options.speed.to_string()));
        Self {
            avif,
            options,
            quality,
            speed,
        }
    }

    fn controls(&self, en: bool, p: Palette, cx: &EditorCx<Self>) -> Div {
        let formats = [label(en, "原图", "Original"), "AVIF"];
        let metadata = [label(en, "移除", "Strip"), label(en, "保留", "Keep")];
        let options = &self.options;
        let field_label = if self.avif { p.fg } else { p.muted };
        let auto = label(en, "自动", "Auto");
        let sampling = if options.sampling() == "auto" {
            auto
        } else {
            options.sampling()
        };
        let depth = crate::images::depth_label(options.depth);
        let depth = if options.depth == 0 { auto } else { &depth };
        let format = if self.avif {
            format!("AVIF  ·  {}", options.pixel_format())
        } else {
            label(
                en,
                "原图上传，不转换格式",
                "Original upload · No conversion",
            )
            .into()
        };
        col()
            .flex_1()
            .min_h_0()
            .p_5()
            .gap_3()
            .child(self.choices(
                label(en, "上传格式", "Upload format"),
                "image-format",
                &formats,
                formats[self.avif as usize],
                p,
                cx,
            ))
            .child(
                row()
                    .gap_2()
                    .h(px(36.))
                    .rounded_md()
                    .px_3()
                    .bg(rgb(p.light))
                    .child(ico(
                        if self.avif { "settings-2" } else { "image" },
                        16.,
                        p.accent,
                    ))
                    .child(strong(format, 13., p.fg).debug_selector(|| {
                        if self.avif {
                            "image-avif-summary"
                        } else {
                            "image-original-summary"
                        }
                        .into()
                    }))
                    .child(spacer())
                    .when(self.avif, |bar| {
                        bar.child(txt(format!("{auto} = yuv420p10"), 12., p.fg))
                    }),
            )
            .child(self.choices(
                label(en, "色度采样", "Chroma"),
                "image-chroma",
                &[auto, "yuv420p", "yuv422p", "yuv444p"],
                sampling,
                p,
                cx,
            ))
            .child(self.choices(
                label(en, "位深", "Bit depth"),
                "image-depth",
                &[auto, "8", "10", "12"],
                depth,
                p,
                cx,
            ))
            .child(
                row()
                    .gap_2()
                    .child(
                        txt(
                            label(en, "质量（1–100）", "Quality (1–100)"),
                            13.,
                            field_label,
                        )
                        .w(px(126.)),
                    )
                    .child(
                        div().w(px(92.)).child(
                            Input::new(&self.quality)
                                .id("image-quality")
                                .disabled(!self.avif),
                        ),
                    )
                    .child(spacer())
                    .child(txt(
                        label(en, "速度（0–10）", "Speed (0–10)"),
                        13.,
                        field_label,
                    ))
                    .child(
                        div().w(px(92.)).child(
                            Input::new(&self.speed)
                                .id("image-speed")
                                .disabled(!self.avif),
                        ),
                    ),
            )
            .child(self.choices(
                label(en, "元数据", "Metadata"),
                "image-metadata",
                &metadata,
                metadata[options.keep_metadata as usize],
                p,
                cx,
            ))
            .child(txt(
                if self.avif {
                    label(
                        en,
                        "AVIF 转码需要 FFmpeg。",
                        "AVIF conversion requires FFmpeg.",
                    )
                } else {
                    label(
                        en,
                        "原图模式已禁用转换参数。选择 AVIF 后可编辑。",
                        "Conversion settings are disabled. Select AVIF to edit them.",
                    )
                },
                12.,
                p.muted,
            ))
    }

    fn apply(&self, config: &mut Config, cx: &App) -> Result<()> {
        let s = &mut config.settings;
        if !self.avif {
            s.avif = false;
            return Ok(());
        }
        let o = AvifOptions {
            quality: self.quality.read(cx).value().trim().parse().context(label(
                s.english,
                "质量应为 1–100 的整数",
                "Quality must be an integer from 1 to 100",
            ))?,
            speed: self.speed.read(cx).value().trim().parse().context(label(
                s.english,
                "速度应为 0–10 的整数",
                "Speed must be an integer from 0 to 10",
            ))?,
            ..self.options.clone()
        };
        o.validate()?;
        s.avif = true;
        s.quality = o.quality;
        s.avif_speed = Some(o.speed);
        s.avif_chroma = o.sampling().into();
        s.avif_depth = o.depth;
        s.avif_metadata = o.keep_metadata;
        Ok(())
    }
}
