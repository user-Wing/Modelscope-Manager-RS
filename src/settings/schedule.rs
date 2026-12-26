use super::*;

const COLUMNS: usize = 4;

fn clock(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

// 保留既有配置格式与从上到下的顺序。运行时从末行开始匹配。
pub(super) fn cells(text: &str) -> Vec<String> {
    text.split(';')
        .filter_map(data::parse_schedule)
        .flat_map(|(a, b, down, up)| [clock(a), clock(b), down.to_string(), up.to_string()])
        .collect()
}

pub(super) fn encode(values: &[String]) -> Result<String> {
    let mut rows = Vec::new();
    for row in values.chunks(COLUMNS) {
        let [start, end, down, up] = row else {
            bail!("时段格式无效")
        };
        ensure!(
            [start, end]
                .iter()
                .all(|s| s.bytes().all(|b| b.is_ascii_digit() || b == b':')),
            "时段格式无效"
        );
        ensure!(
            [down, up]
                .iter()
                .all(|s| s.parse::<u64>().is_ok_and(|v| v <= u64::MAX / 1024)),
            "请填写有效的非负整数限速"
        );
        let line = format!("{start}-{end},{down},{up}");
        let (a, b, d, u) = data::parse_schedule(&line).context("起止时间须有效且不能相同")?;
        rows.push(format!("{}-{},{d},{u}", clock(a), clock(b)));
    }
    Ok(rows.join(";"))
}

impl Manager {
    fn change_schedule(&mut self, remove: Option<usize>, w: &mut Window, cx: &mut Cx) {
        self.focus.focus(w, cx);
        let st = &self.c.settings;
        let mut values = cells(&st.schedule);
        if let Some(i) = remove {
            values.drain(i * COLUMNS..(i + 1) * COLUMNS);
        } else {
            // 默认继承常规限速，后续时段从上一个时段的终点开始。
            let (start, end) = st
                .schedule
                .split(';')
                .rev()
                .find_map(data::parse_schedule)
                .map(|(_, b, _, _)| (b % 1440, (b + 60) % 1440))
                .unwrap_or((8 * 60, 18 * 60));
            values.extend([
                clock(start),
                clock(end),
                st.down.to_string(),
                st.up.to_string(),
            ]);
        }
        match self.settings_submit("schedule", &values, cx) {
            Ok(()) => self.init_setting_group("schedule", w, cx),
            Err(e) => self.error(e),
        }
        cx.notify();
    }

    pub(super) fn schedule_summary(&self) -> String {
        let mut rules = self
            .c
            .settings
            .schedule
            .split(';')
            .filter_map(data::parse_schedule);
        let Some((a, b, _, _)) = rules.next() else {
            return i18n::tr("已关闭".into());
        };
        let count = 1 + rules.count();
        if count == 1 {
            format!("{} – {}", clock(a), clock(b))
        } else if self.c.settings.english {
            format!("{count} daily intervals")
        } else {
            format!("每天 {count} 个时段")
        }
    }

    pub(super) fn schedule_table(
        &self,
        field: impl Fn(&'static str, usize, f32) -> Stateful<Div>,
        cx: &Cx,
    ) -> Div {
        let p = self.pal(cx);
        let columns = ["开始时间", "结束时间", "下载 KiB/s", "上传 KiB/s"];
        let mut table = self.settings_panel(cx).child(
            row()
                .gap_3()
                .children(
                    columns
                        .map(|label| txt(i18n::tr(label.into()), 12., p.muted).flex_1().min_w_0()),
                )
                .child(div().w(px(32.)).flex_none()),
        );
        for i in 0..self.settings_inputs["schedule"].len() / COLUMNS {
            table = table.child(
                row()
                    .gap_3()
                    .h(px(36.))
                    .flex_none()
                    .children((0..COLUMNS).map(|n| field("schedule", i * COLUMNS + n, 0.)))
                    .child(
                        row()
                            .id(("schedule-remove", i))
                            .debug_selector(move || format!("schedule-remove-{i}"))
                            .justify_center()
                            .size(px(32.))
                            .flex_none()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(move |el| el.bg(rgb(p.hover)))
                            .child(ico("trash", 15., p.red))
                            .on_click(
                                cx.listener(move |s, _, w, cx| s.change_schedule(Some(i), w, cx)),
                            ),
                    ),
            );
        }
        table.child(
            row()
                .gap_3()
                .flex_none()
                .child(
                    row()
                        .id("schedule-add")
                        .debug_selector(|| "schedule-add".into())
                        .h(px(32.))
                        .px_3()
                        .gap_2()
                        .rounded(px(7.))
                        .flex_none()
                        .cursor_pointer()
                        .border_1()
                        .border_color(rgb(p.line))
                        .bg(rgb(p.panel))
                        .hover(move |el| el.bg(rgb(p.hover)).border_color(rgb(p.accent)))
                        .child(ico("plus", 15., p.accent))
                        .child(txt(i18n::tr("添加时段".into()), 13., p.fg))
                        .on_click(cx.listener(|s, _, w, cx| s.change_schedule(None, w, cx))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.))
                        .text_color(rgb(p.muted))
                        .child(i18n::tr(
                            "本地时间，每日重复。可跨午夜，重叠时下方优先。0 表示不限。".into(),
                        )),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Settings, cells, encode};

    #[cfg(debug_assertions)]
    #[gpui_kit::test]
    fn settings_import_rebuilds_open_fields_and_refreshes_language(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::ui_tests::{click, with_explorer};
        use gpui_kit::test::TestWindowExt;
        with_explorer(cx, |ui, manager| {
            click(ui, "page-0");
            click(ui, "settings-tab-2");
            click(ui, "toggle-schedule");
            click(ui, "schedule-add");
            click(ui, "toggle-segments");
            ui.update(|w, cx| {
                manager.update(cx, |s, cx| {
                    let path = s.data.join("test.ini");
                    std::fs::write(&path, "[General]\nlanguage=en\n[transfer]\nschedule=8-8,0,0").unwrap();
                    assert!(s.apply_setting_path("import-settings", path.clone(), w, cx).is_err());
                    assert!(!s.c.settings.english && s.schedule_open && s.segments_open);
                    std::fs::write(&path, "[General]\nlanguage=en\n[transfer]\nschedule=23-5,2048,256;1-2,64,0\n[aria2]\nsmall_segments=6").unwrap();
                    s.apply_setting_path("import-settings", path, w, cx).unwrap();
                    assert!(s.c.settings.english && !s.schedule_open && !s.segments_open);
                    assert_eq!(s.find.read(cx).presentation().placeholder().as_ref(), "Filter this folder");
                    cx.notify();
                });
                w.render_frame(cx);
            });
            click(ui, "toggle-schedule");
            click(ui, "toggle-segments");
            ui.update(|_, cx| {
                let s = manager.read(cx);
                assert_eq!(s.settings_inputs["schedule"].len(), 8);
                assert_eq!(s.settings_inputs["schedule"][0].read(cx).value(), "23:00");
                assert_eq!(s.settings_inputs["segments"][0].read(cx).value(), "6");
            });
        });
    }

    #[test]
    fn legacy_hours_round_trip_overnight_and_last_row_wins() {
        let schedule = encode(&cells("23:30-6,2048,512;0-0:30,0,128;22-24,256,0")).unwrap();
        assert_eq!(
            schedule,
            "23:30-06:00,2048,512;00:00-00:30,0,128;22:00-24:00,256,0"
        );
        let settings = Settings {
            schedule,
            down: 9,
            up: 4,
            ..Default::default()
        };
        let mut restored = Settings::default();
        restored.import_ini(&settings.export_ini());
        assert_eq!(restored.schedule, settings.schedule);
        assert_eq!(restored.limits_at(23 * 60 + 45), (256, 0));
        assert_eq!(restored.limits_at(0), (0, 128));
        assert_eq!(restored.limits_at(30), (2048, 512));
        assert_eq!(restored.limits_at(360), (9, 4));
    }

    #[test]
    fn rejects_bad_time_rate_and_extra_fields() {
        assert_eq!(encode(&[]).unwrap(), "");
        for (index, value) in [
            (0, "24:00"),
            (1, "24:01"),
            (1, "09:60"),
            (1, "08:00"),
            (2, "-1"),
            (2, ""),
            (3, "3.2"),
            (3, "18446744073709551615"),
            (3, "1;12-17,1,2"),
            (0, "8-13"),
        ] {
            let mut row = cells("08:00-18:00,0,0");
            row[index] = value.to_string();
            assert!(encode(&row).is_err(), "{row:?}");
        }
    }
}
