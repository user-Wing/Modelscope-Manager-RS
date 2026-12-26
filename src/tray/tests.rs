use super::{CloseBehavior, Menu, active};
use crate::{Settings, Status};

#[test]
fn legacy_ini_and_native_preferences_round_trip() {
    assert_eq!(Settings::default().close_behavior, CloseBehavior::Ask);
    assert_eq!(
        serde_json::from_str::<Settings>("{}")
            .unwrap()
            .close_behavior,
        CloseBehavior::Ask
    );
    for behavior in [
        CloseBehavior::Ask,
        CloseBehavior::Tray,
        CloseBehavior::Close,
    ] {
        let mut s = Settings::default();
        s.import_ini(&format!(
            "[General]\nclose_behavior={}\n",
            behavior.as_str()
        ));
        assert_eq!(s.close_behavior, behavior);
        assert!(
            s.export_ini()
                .contains(&format!("close_behavior={}\n", behavior.as_str()))
        );
        assert_eq!(
            serde_json::to_value(&s).unwrap()["close_behavior"],
            behavior.as_str()
        );
    }
}

#[test]
fn menu_distinguishes_active_transfers_from_paused_history() {
    for status in [Status::Queued, Status::Running, Status::Verifying] {
        assert!(active(status));
    }
    for status in [
        Status::Paused,
        Status::Cancelled,
        Status::Failed,
        Status::Completed,
    ] {
        assert!(!active(status));
    }
    let mut menu = Menu::default();
    assert_eq!(menu.speed_label(), "当前无任务");
    menu.gateway = true;
    menu.active = true;
    menu.up = 1024;
    menu.down = 1024 * 1024;
    assert!(menu.gateway_label().contains("已开启"));
    let status = menu.speed_label();
    assert!(status.contains("KiB/s") && status.contains("MiB/s"));
}

#[cfg(debug_assertions)]
mod interaction {
    use super::super::{Command, Prompt};
    use super::CloseBehavior;
    use crate::{Config, ui_tests::with_explorer};
    use gpui_kit::{TestAppContext, test::TestWindowExt};

    #[gpui_kit::test]
    fn close_can_be_cancelled_and_does_not_remember_a_rejected_exit(cx: &mut TestAppContext) {
        with_explorer(cx, |ui, manager| {
            assert!(!ui.simulate_close());
            ui.update(|w, cx| {
                assert_eq!(manager.read(cx).tray.prompt, Some(Prompt::Choose));
                w.click("close-remember", cx);
                assert!(manager.read(cx).tray.remember);
                w.press("escape", cx);
                assert!(!manager.read(cx).tray.asking());
                manager.update(cx, |s, _| s.pending = 1);
            });
            assert!(!ui.simulate_close());
            ui.update(|w, cx| {
                assert!(!manager.read(cx).tray.remember);
                w.click("close-remember", cx);
                w.click("close-exit", cx);
                assert_eq!(manager.read(cx).tray.prompt, Some(Prompt::Confirm));
                w.click("close-cancel", cx);
                let s = manager.read(cx);
                assert_eq!(s.c.settings.close_behavior, CloseBehavior::Ask);
                assert!(!s.tray.asking());
                assert_eq!(
                    Config::load(&s.data).unwrap().settings.close_behavior,
                    CloseBehavior::Ask
                );
            });
            assert!(!ui.simulate_close());
            ui.update(|w, cx| {
                w.click("close-remember", cx);
                w.click("close-exit", cx);
                manager.update(cx, |s, cx| {
                    assert!(s.try_exit(true, w, cx));
                    assert_eq!(
                        Config::load(&s.data).unwrap().settings.close_behavior,
                        CloseBehavior::Close
                    );
                });
            });
        });
    }

    #[cfg(windows)]
    #[gpui_kit::test]
    fn missing_shell_does_not_hide_or_remember_the_window(cx: &mut TestAppContext) {
        with_explorer(cx, |ui, manager| {
            assert!(!ui.simulate_close());
            ui.update(|w, cx| {
                w.click("close-remember", cx);
                // GPUI's TestWindow returns HandleError::NotSupported, never an HWND.
                w.click("close-tray", cx);
                let s = manager.read(cx);
                assert!(s.tray.icon.is_none() && s.tray.error && s.tray.asking());
                assert_eq!(s.c.settings.close_behavior, CloseBehavior::Ask);
                w.click("close-cancel", cx);
                manager.update(cx, |s, _| s.c.settings.close_behavior = CloseBehavior::Tray);
            });
            assert!(!ui.simulate_close());
            ui.update(|w, cx| {
                assert!(manager.read(cx).tray.asking());
                w.click("close-cancel", cx);
            });
            assert_eq!(ui.windows().len(), 1);
        });
    }

    #[gpui_kit::test]
    fn tray_quit_and_direct_close_confirm_work_and_leave_the_preference_unchanged(
        cx: &mut TestAppContext,
    ) {
        with_explorer(cx, |ui, manager| {
            ui.update(|w, cx| {
                manager.update(cx, |s, cx| {
                    s.c.settings.close_behavior = CloseBehavior::Tray;
                    s.pending = 1;
                    s.tray_command(Command::Exit, w, cx);
                    assert_eq!(s.tray.prompt, Some(Prompt::Confirm));
                    s.cancel_close(w, cx);
                    assert_eq!(s.c.settings.close_behavior, CloseBehavior::Tray);
                    s.c.settings.close_behavior = CloseBehavior::Close;
                })
            });
            assert!(!ui.simulate_close());
            ui.update(|w, cx| {
                assert_eq!(manager.read(cx).tray.prompt, Some(Prompt::Confirm));
                w.click("close-cancel", cx);
                manager.update(cx, |s, _| s.pending = 0);
            });
            assert!(ui.simulate_close());
        });
    }
}
