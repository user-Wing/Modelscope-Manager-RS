use super::{
    Config, Duration, Flyout, HEIGHT, Job, Manager, Panel, PathBuf, Queue, SAMPLES, Status, WIDTH,
    options,
};
#[cfg(debug_assertions)]
use super::{Prompt, TestAppContext, VisualTestContext};
use gpui_kit::{AppContext, px, size, test::TestWindowExt};

#[std::prelude::v1::test]
fn samples_follow_real_ticks_and_drop_stale_values_after_sleep() {
    let mut panel = Panel::default();
    for t in 1..=40 {
        panel.sample(t, [t as f32; 4]);
        panel.sample(t, [0.; 4]);
    }
    assert_eq!(panel.history.len(), SAMPLES);
    assert_eq!(panel.history.front(), Some(&[11.; 4]));
    assert_eq!(panel.history.back(), Some(&[40.; 4]));
    panel.sample(100, [12.; 4]);
    assert_eq!(panel.history.len(), 1);
}

#[cfg(debug_assertions)]
#[gpui_kit::test]
fn actions_open_the_main_view_and_keep_existing_confirmation_flows(cx: &mut TestAppContext) {
    use crate::ui_tests::click;
    crate::ui_tests::with_explorer(cx, |ui, manager| {
        let handle = ui
            .cx
            .open_window(size(px(WIDTH as f32), px(HEIGHT as f32)), |w, cx| {
                Flyout::new(manager, w, cx)
            });
        let mut child = VisualTestContext::from_window(handle.into(), &ui.cx);
        child.update(|w, cx| w.render_frame(cx));
        for (action, page) in [
            ("tray-transfers", 3),
            ("tray-dav", 6),
            ("tray-settings", 0),
            ("tray-open", 0),
        ] {
            click(&mut child, action);
            ui.run_until_parked();
            ui.update(|_, cx| assert_eq!(manager.read(cx).page, page));
        }
        click(&mut child, "tray-gateway");
        ui.run_until_parked();
        ui.update(|_, cx| {
            let m = manager.read(cx);
            assert_eq!(m.form.as_ref().unwrap().action, "gateway");
            assert!(m.gateway.is_none());
        });
        click(&mut child, "tray-settings");
        ui.run_until_parked();
        ui.update(|_, cx| {
            manager.update(cx, |m, _| {
                assert!(m.form.take().is_some());
                m.pending = 1;
            })
        });
        click(&mut child, "tray-quit");
        ui.run_until_parked();
        ui.update(|_, cx| assert_eq!(manager.read(cx).tray.prompt, Some(Prompt::Confirm)));
        child.update(|w, _| w.remove_window());
    });
}

#[std::prelude::v1::test]
#[ignore = "Requires Direct3D and a Windows desktop session"]
fn capture_native_panel() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().to_owned();
    let out = std::env::var_os("MSM_TRAY_SCREENSHOTS").map_or_else(|| app.clone(), PathBuf::from);
    std::fs::create_dir_all(&out).unwrap();
    let data = app.join("data");
    let c = Config::load(&data).unwrap();
    let queue = Queue::open(&data, app.join("unused.exe"), |_| anyhow::bail!("offline")).unwrap();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let hidden = cx.open_window(options(cx), move |w, cx| {
                cx.new(|cx| Manager::new(app, c, queue, w, cx))
            });
            cx.spawn(async move |cx| {
                let main = hidden.await.unwrap();
                let manager = main.entity(cx).unwrap();
                let owner = manager.clone();
                let window = cx
                    .update(|cx| {
                        cx.open_window(options(cx), move |w, cx| {
                            cx.new(|cx| Flyout::new(&owner, w, cx))
                        })
                    })
                    .await
                    .unwrap();
                window
                    .update(cx, |_, w, _| {
                        w.resize(size(px(WIDTH as f32), px(HEIGHT as f32)));
                    })
                    .unwrap();
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                for (mode, english) in [("dark", false), ("light", true)] {
                    manager.update(cx, |s, cx| {
                        s.skin.mode = mode.into();
                        s.c.settings.english = english;
                        s.theme(cx);
                        s.jobs.clear();
                        if !english {
                            for t in 1..=30 {
                                s.down = (t * 7 % 23 + 5) * 1048576;
                                s.up = (t * 3 % 10 + 2) * 1048576;
                                s.cpu = (t * 2 % 17 + 1) as f64;
                                s.rss = (128 + t) * 1048576;
                                s.tray.panel.sample(
                                    t as i64,
                                    [s.down as f32, s.up as f32, s.cpu as f32, s.rss as f32],
                                );
                            }
                            for path in
                                ["test/Qwen3-00001-of-00004.safetensors", "test/模型说明.md"]
                            {
                                let mut j = Job::download(
                                    "fixture",
                                    "model",
                                    "sample/repo",
                                    path,
                                    "local",
                                    24,
                                    "",
                                );
                                j.status = if s.jobs.is_empty() {
                                    Status::Running
                                } else {
                                    Status::Queued
                                };
                                j.speed = s.down;
                                s.jobs.push(j);
                            }
                        } else {
                            s.down = 0;
                            s.up = 0;
                            s.tray.panel.history.clear();
                        }
                    });
                    window
                        .update(cx, |s, w, cx| {
                            let anchor = super::native::simulate_dpi_change(w);
                            s.toggle(anchor, w, cx).unwrap();
                            assert!(s.shown);
                        })
                        .unwrap();
                    cx.update_window(window.into(), |_, w, cx| {
                        w.render_frame(cx);
                        let frame = w.render_to_image().unwrap();
                        frame.save(out.join(format!("tray-{mode}.png"))).unwrap();
                        let viewport = w.viewport_size();
                        assert!(
                            (viewport.width - px(WIDTH as f32)).abs() < px(1.)
                                && (viewport.height - px(HEIGHT as f32)).abs() < px(1.),
                            "{viewport:?}"
                        );
                    })
                    .unwrap();
                    window.update(cx, |s, w, _| s.dismiss(w)).unwrap();
                    cx.background_executor()
                        .timer(Duration::from_millis(350))
                        .await;
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
}
