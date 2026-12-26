use super::*;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    menu::{DropdownMenu, PopupMenuItem},
    tooltip::Tooltip,
};

impl Manager {
    pub(super) fn player_settings(&self, line: Div, cx: &Cx) -> Div {
        line.child(
            div()
                .flex_1()
                .min_w_0()
                .child(self.player_picker(false, cx)),
        )
        .when(self.c.settings.default_player().is_some(), |r| {
            r.child(
                self.btn("", "pencil", "edit-player", false, cx)
                    .tooltip(|w, cx| Tooltip::new(i18n::tr("编辑播放器".into())).build(w, cx)),
            )
            .child(
                self.btn("", "trash", "remove-player", false, cx)
                    .tooltip(|w, cx| Tooltip::new(i18n::tr("移除播放器".into())).build(w, cx)),
            )
        })
        .child(self.btn("添加程序", "", "player", false, cx))
    }

    pub(crate) fn can_choose_player(&self) -> bool {
        self.archive.is_none()
            && self.selected.len() == 1
            && self
                .selected
                .first()
                .and_then(|i| self.files.get(*i))
                .is_some_and(preview::playable)
    }

    // 设置页选择默认程序，文件菜单只为当前媒体指定一次播放器。
    pub(crate) fn player_picker(&self, play: bool, cx: &Cx) -> impl IntoElement {
        let p = self.pal(cx);
        let owner = cx.weak_entity();
        let st = &self.c.settings;
        let current = st.player.clone();
        let players = st.external_players.clone();
        let id = if play {
            "ctx-player-picker"
        } else {
            "player-picker"
        };
        let label = if play {
            i18n::tr("使用播放器打开".into())
        } else {
            st.default_player()
                .map(|p| p.name.clone())
                .unwrap_or_else(|| i18n::tr("请选择播放器".into()))
        };
        let trigger = row()
            .min_w_0()
            .flex_1()
            .gap_2()
            .when(play, |r| r.child(ico("play", 15., p.fg)))
            .child(txt(label, 13., p.fg).min_w_0().truncate())
            .when(!play && !current.as_os_str().is_empty(), |r| {
                r.child(
                    txt(current.display().to_string(), 12., p.muted)
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
            })
            .when(play || current.as_os_str().is_empty(), |r| {
                r.child(spacer())
            })
            .child(ico("chevron-down", 15., p.muted));
        Button::new(id)
            .ghost()
            .debug_selector(move || id.into())
            .w_full()
            .h(px(32.))
            .rounded(px(7.))
            .when(!play, |el| {
                el.border_1()
                    .border_color(rgb(p.line))
                    .bg(rgb(p.panel))
                    .tooltip(i18n::tr("首选播放器".into()))
            })
            .child(trigger)
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu
                    .min_w(px(300.))
                    .max_w(px(430.))
                    .max_h(px(320.))
                    .scrollable(true);
                if players.is_empty() {
                    let owner = owner.clone();
                    return menu.item(PopupMenuItem::new(i18n::tr("选择程序".into())).on_click(
                        move |_, w, cx| {
                            let _ = owner.update(cx, |s, cx| {
                                s.dispatch(if play { "play" } else { "player" }, w, cx)
                            });
                        },
                    ));
                }
                for (i, player) in players.iter().enumerate() {
                    let owner = owner.clone();
                    let name = player.name.clone();
                    let path = player.path.clone();
                    let display = path.display().to_string();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            row()
                                .id(("player-choice", i))
                                .debug_selector(move || format!("{id}-{i}"))
                                .gap_2()
                                .w(px(330.))
                                .min_w_0()
                                .child(txt(name.clone(), 13., p.fg).max_w(px(145.)).truncate())
                                .child(
                                    txt(display.clone(), 12., p.muted)
                                        .flex_1()
                                        .min_w_0()
                                        .truncate(),
                                )
                        })
                        .accessibility_label(player.name.clone())
                        .checked(path == current)
                        .on_click(move |_, w, cx| {
                            let _ = owner.update(cx, |s, cx| {
                                s.popup = None;
                                if play {
                                    if let Err(err) = s.play_with(path.clone(), w, cx) {
                                        s.error(err);
                                    }
                                } else {
                                    s.c.settings.select_player(path.clone());
                                    s.save();
                                }
                                cx.notify();
                            });
                        }),
                    );
                }
                menu
            })
    }
}

#[cfg(test)]
mod tests {
    use crate::data::{Config, ExternalPlayer, Settings};
    use std::path::{Path, PathBuf};

    #[cfg(windows)]
    #[test]
    fn legacy_player_json_and_qsettings_keep_names_default_and_order() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("manager-rs.json");
        let old = serde_json::json!({"settings":{"player":r"C:\Old\Player.exe"}});
        std::fs::write(path, serde_json::to_vec(&old)?)?;
        let mut config = Config::load(dir.path())?;
        let s = &mut config.settings;
        assert_eq!(s.default_player().unwrap().name, "Player");
        s.import_ini(r#"[General]
external_players="[{\"name\":\"本地, 播放器\", \"path\":\"C:\\\\App 1\\\\mpv.exe\"}, {\"name\":\"VLC\", \"path\":\"D:\\\\Apps\\\\VLC.exe\"}, {\"path\":\"\"}]"
"#);
        assert_eq!(s.external_players.len(), 2);
        assert_eq!(s.default_player().unwrap().name, "本地, 播放器");
        assert_eq!(s.player, Path::new(r"C:\App 1\mpv.exe"));
        s.select_player(PathBuf::from("d:/apps/vlc.exe"));
        assert_eq!(s.external_players.len(), 2);
        assert_eq!(s.default_player().unwrap().name, "VLC");
        let mut copy = Settings::default();
        copy.import_ini(&s.export_ini());
        assert_eq!(copy.external_players, s.external_players);
        assert_eq!(copy.player, s.player);
        config.save(dir.path())?;
        let saved = Config::load(dir.path())?.settings;
        assert_eq!(saved.player, copy.player);
        assert_eq!(saved.external_players, copy.external_players);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn adding_vs_player_and_removing_defaults_preserves_other_programs() {
        let mut settings = Settings::default();
        settings.import_ini(
            r"[General]
external_player=C:\Old\mpv.exe",
        );
        settings.select_player(PathBuf::from(r"C:\app\vs-player\VS-Player.exe"));
        assert_eq!(settings.external_players.len(), 2);
        assert_eq!(settings.default_player().unwrap().name, "VS-Player");
        let current = settings.player.clone();
        let duplicate = ExternalPlayer::new(PathBuf::from(r"c:\old\MPV.exe"));
        assert!(settings.replace_player(&current, duplicate).is_err());
        settings.select_player(current);
        assert_eq!(settings.external_players.len(), 2);
        settings.remove_player();
        assert_eq!(settings.default_player().unwrap().name, "mpv");
        settings.remove_player();
        assert!(settings.player.as_os_str().is_empty() && settings.external_players.is_empty());
        settings.import_ini(
            r#"[General]
external_players=[{"name":"播放器","path":"C:\\Program Files\\mpv.exe"}]"#,
        );
        assert_eq!(settings.player, Path::new(r"C:\Program Files\mpv.exe"));
    }

    #[cfg(unix)]
    #[test]
    fn unix_players_preserve_case_and_support_extensionless_programs() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut config = Config::load(dir.path())?;
        let settings = &mut config.settings;
        settings.import_ini("[General]\nexternal_player=/opt/My Player/mpv");
        assert_eq!(settings.default_player().unwrap().name, "mpv");
        settings.select_player(PathBuf::from("/opt/My Player/MPV"));
        assert_eq!(settings.external_players.len(), 2);
        settings.replace_player(
            Path::new("/opt/My Player/MPV"),
            ExternalPlayer::new("/usr/bin/vlc".into()),
        )?;
        assert_eq!(settings.default_player().unwrap().name, "vlc");
        let mut imported = Settings::default();
        imported.import_ini(&settings.export_ini());
        assert_eq!(imported.external_players, settings.external_players);
        assert_eq!(imported.player, settings.player);
        config.save(dir.path())?;
        assert_eq!(Config::load(dir.path())?.settings.player, imported.player);
        imported.remove_player();
        assert_eq!(imported.player, Path::new("/opt/My Player/mpv"));
        Ok(())
    }

    #[cfg(debug_assertions)]
    #[gpui_kit::test]
    fn media_context_player_is_temporary(cx: &mut gpui_kit::TestAppContext) {
        use crate::ui_tests::{click, with_explorer};
        use gpui_kit::{Modifiers, MouseButton, test::TestWindowExt};
        with_explorer(cx, |ui, manager| {
            ui.update(|w, cx| {
                manager.update(cx, |s, cx| {
                    for exe in ["first.exe", "second.exe"] {
                        s.c.settings.select_player(s.data.join(exe));
                    }
                    s.selected.insert(2);
                    assert!(!s.can_choose_player());
                    std::sync::Arc::make_mut(&mut s.files)[2].path =
                        "root/models/v2/image.AVIF".into();
                    assert!(s.can_choose_player());
                    s.selected.insert(1);
                    assert!(!s.can_choose_player());
                    s.selected.clear();
                    std::sync::Arc::make_mut(&mut s.files)[2].path =
                        "root/models/v2/music.OPUS".into();
                    s.relist(cx);
                    cx.notify();
                });
                w.render_frame(cx);
            });
            let point = ui.debug_bounds("file-2").unwrap().center();
            ui.simulate_mouse_move(point, None, Modifiers::none());
            ui.simulate_mouse_down(point, MouseButton::Right, Modifiers::none());
            ui.simulate_mouse_up(point, MouseButton::Right, Modifiers::none());
            ui.update(|w, cx| w.render_frame(cx));
            click(ui, "ctx-player-picker");
            ui.run_until_parked();
            click(ui, "ctx-player-picker-0");
            ui.run_until_parked();
            ui.update(|_, cx| {
                let s = manager.read(cx);
                assert!(s.popup.is_none());
                assert_eq!(s.c.settings.default_player().unwrap().name, "second");
                // The fixture account has no credentials, so no file picker or player is launched.
                assert_eq!(s.status, "请重新登录此账户");
                assert_eq!(s.pending, 0);
            });
        });
    }

    #[cfg(debug_assertions)]
    #[gpui_kit::test]
    fn player_dropdown_select_rename_and_remove(cx: &mut gpui_kit::TestAppContext) {
        use crate::ui_tests::{click, with_explorer};
        use gpui_kit::{point, px, test::TestWindowExt};
        with_explorer(cx, |ui, manager| {
            click(ui, "page-0");
            let add = ui.debug_bounds("player").unwrap();
            assert!(add.contains(&point(px(1240. - 69.), px(245.))), "{add:?}");
            ui.update(|w, cx| {
                manager.update(cx, |s, cx| {
                    for exe in ["first.exe", "second.exe"] {
                        let path = s.data.join(exe);
                        std::fs::write(&path, b"fixture").unwrap();
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
                                .unwrap();
                        }
                        s.apply_setting_path("player", path, w, cx).unwrap();
                    }
                    cx.notify();
                });
                w.render_frame(cx);
            });
            let add = ui.debug_bounds("player").unwrap();
            assert!(add.contains(&point(px(1240. - 69.), px(245.))), "{add:?}");
            click(ui, "player-picker");
            ui.run_until_parked();
            ui.update(|w, cx| w.press("down", cx));
            ui.update(|w, cx| w.press("enter", cx));
            ui.run_until_parked();
            ui.update(|w, cx| {
                assert_eq!(
                    manager.read(cx).c.settings.default_player().unwrap().name,
                    "first"
                );
                w.render_frame(cx);
            });
            click(ui, "player-picker");
            ui.run_until_parked();
            click(ui, "player-picker-1");
            ui.run_until_parked();
            ui.update(|_, cx| {
                assert_eq!(
                    manager.read(cx).c.settings.default_player().unwrap().name,
                    "second"
                )
            });
            click(ui, "player-picker");
            ui.run_until_parked();
            click(ui, "player-picker-0");
            ui.run_until_parked();
            ui.update(|_, cx| {
                let s = manager.read(cx);
                let saved = Config::load(&s.data).unwrap().settings;
                assert_eq!(saved.default_player().unwrap().name, "first");
                assert_eq!(saved.external_players.len(), 2);
            });
            click(ui, "edit-player");
            ui.update(|w, cx| w.press("ctrl-a", cx));
            ui.update(|w, cx| w.input("Custom", cx));
            ui.update(|w, cx| w.press("enter", cx));
            ui.update(|_, cx| {
                assert_eq!(
                    manager.read(cx).c.settings.default_player().unwrap().name,
                    "Custom"
                )
            });
            click(ui, "remove-player");
            click(ui, "ok");
            ui.update(|_, cx| {
                let s = manager.read(cx);
                let saved = Config::load(&s.data).unwrap().settings;
                assert_eq!(saved.default_player().unwrap().name, "second");
                assert_eq!(saved.external_players.len(), 1);
                assert!(s.data.join("first.exe").is_file());
            });
        });
    }
}
