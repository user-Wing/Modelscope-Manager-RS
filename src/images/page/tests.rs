use super::target::{destination, directories};
use crate::{
    Account, Config, FileEntry, Manager, Mount, cache,
    ui_tests::{click, with_explorer},
};
use gpui_kit::{Entity, TestAppContext, VisualTestContext, test::TestWindowExt};
use modelscope_client::Repo;

fn images_page(ui: &mut VisualTestContext, manager: &Entity<Manager>) {
    ui.update(|w, cx| {
        manager.update(cx, |s, cx| {
            s.c.accounts.push(Account {
                id: "fixture".into(),
                label: "Sample".into(),
                cipher: String::new(),
            });
            s.go(5);
            cx.notify();
        });
        w.render_frame(cx);
    });
}

fn open_panel(ui: &mut VisualTestContext, button: &'static str) -> VisualTestContext {
    let before = ui.windows();
    click(ui, button);
    ui.run_until_parked();
    let after = ui.windows();
    assert_eq!(after.len(), before.len() + 1);
    let panel = after
        .into_iter()
        .find(|handle| !before.contains(handle))
        .unwrap();
    let mut child = VisualTestContext::from_window(panel, &ui.cx);
    child.update(|w, cx| w.render_frame(cx));
    child
}

#[gpui_kit::test]
fn folder_choice_and_files_location_persist_separately_from_encoding(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        images_page(ui, manager);
        let mut target = open_panel(ui, "job-image-target");
        assert_eq!(target.window_title().as_deref(), Some("图床仓库和文件夹"));
        click(&mut target, "image-folder-1");
        target.update(|w, cx| w.click("image-save", cx));
        assert_eq!(ui.windows().len(), 1);
        ui.update(|_, cx| {
            let c = Config::load(&manager.read(cx).data).unwrap();
            assert_eq!(c.image_target.unwrap().repo.id, "test/files");
            assert_eq!(c.settings.image_dir, "root/models");
            assert!(!c.settings.avif);
        });
        let mut target = open_panel(ui, "job-image-target");
        target.update(|w, cx| {
            w.click("image-current", cx);
            w.click("image-save", cx);
        });
        ui.update(|_, cx| {
            let c = Config::load(&manager.read(cx).data).unwrap();
            assert_eq!(c.settings.image_dir, "root/models/v2");
        });
    });
}

#[gpui_kit::test]
fn switching_repositories_loads_their_own_folders_and_keeps_an_empty_root(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        images_page(ui, manager);
        ui.update(|_, cx| {
            manager.update(cx, |s, _| {
                let mount = Mount {
                    account: "fixture".into(),
                    repo: Repo::new("test/second", "model"),
                    root: String::new(),
                };
                let file = FileEntry {
                    path: "releases/v1/icon.png".into(),
                    ..Default::default()
                };
                cache(&s.data, &mount, Some(&[file])).unwrap();
                s.c.add_mount(mount);
                s.c.add_mount(Mount {
                    repo: Repo::new("test/public", "model"),
                    ..Default::default()
                });
            })
        });
        let mut target = open_panel(ui, "job-image-target");
        assert!(target.debug_bounds("image-repo-2").is_none());
        click(&mut target, "image-repo-1");
        click(&mut target, "image-folder-2");
        target.update(|w, _| assert_eq!(w.find("image-path").value(), Some("/releases/v1")));
        click(&mut target, "image-folder-0");
        target.update(|w, cx| w.click("image-save", cx));
        ui.update(|_, cx| {
            let c = Config::load(&manager.read(cx).data).unwrap();
            assert_eq!(c.image_target.unwrap().repo.id, "test/second");
            assert!(c.settings.image_dir.is_empty());
        });
    });
}

fn assert_fill(w: &gpui_kit::Window, id: impl Into<gpui_kit::ElementId>, color: u32) {
    let bounds = w.find(id).bounds().scale(w.scale_factor());
    let expected: gpui_kit::Background = gpui_kit::rgb(color).into();
    assert!(
        w.painted_quads()
            .iter()
            .any(|q| q.bounds == bounds && q.background == expected),
        "expected a painted fill {color:#x} at {bounds:?}"
    );
}

#[gpui_kit::test]
fn encoding_selection_is_visible_in_light_and_dark_themes(cx: &mut TestAppContext) {
    use crate::{Theme, ThemeMode};
    with_explorer(cx, |ui, manager| {
        images_page(ui, manager);
        for (mode, en) in [(ThemeMode::Light, false), (ThemeMode::Dark, true)] {
            ui.update(|_, cx| {
                Theme::change(mode, None, cx);
                manager.update(cx, |s, cx| {
                    s.c.settings.english = en;
                    cx.notify();
                });
            });
            let mut panel = open_panel(ui, "job-image-settings");
            assert!(panel.debug_bounds("image-original-summary").is_some());
            panel.update(|w, cx| {
                let p = manager.read(cx).pal(cx);
                for (ink, fill) in [
                    (p.on_accent, p.accent),
                    (p.fg, p.panel),
                    (p.fg, p.hover),
                    (p.fg, p.light),
                ] {
                    assert!(crate::view::contrast(ink, fill) >= 4.5);
                }
                assert_eq!(
                    w.find(("image-format", 0usize)).label(),
                    Some(if en { "Original" } else { "原图" })
                );
                assert_eq!(
                    w.find(("image-depth", 0usize)).label(),
                    Some(if en { "Auto" } else { "自动" })
                );
                for (id, n) in [
                    ("image-format", 2usize),
                    ("image-chroma", 4),
                    ("image-depth", 4),
                    ("image-metadata", 2),
                ] {
                    if id == "image-chroma" {
                        w.click(("image-format", 1usize), cx);
                    }
                    for chosen in 1..=n {
                        let chosen = chosen % n;
                        w.hover((id, chosen), cx);
                        assert_fill(w, (id, chosen), p.hover);
                        w.click((id, chosen), cx);
                        assert_fill(w, (id, chosen), p.accent);
                        w.hover("image-cancel", cx);
                        for i in 0..n {
                            let active = i == chosen;
                            assert_eq!(w.find((id, i)).selected(), Some(active));
                            assert_fill(w, (id, i), if active { p.accent } else { p.panel });
                        }
                    }
                }
                assert_fill(w, "image-save", p.accent);
            });
            assert!(panel.debug_bounds("image-avif-summary").is_some());
            assert!(panel.debug_bounds("image-format-check-1").is_some());
            assert!(panel.debug_bounds("image-format-check-0").is_none());
            panel.update(|w, cx| w.click(("image-format", 0usize), cx));
            assert!(panel.debug_bounds("image-original-summary").is_some());
            assert!(panel.debug_bounds("image-format-check-0").is_some());
            assert!(panel.debug_bounds("image-format-check-1").is_none());
            panel.update(|w, cx| w.click("image-cancel", cx));
            assert_eq!(ui.windows().len(), 1);
        }
    });
}

#[gpui_kit::test]
fn original_disables_avif_controls_and_skips_validation(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        images_page(ui, manager);
        let mut panel = open_panel(ui, "job-image-settings");
        panel.update(|w, cx| {
            let p = manager.read(cx).pal(cx);
            let groups = [
                ("image-chroma", 4usize),
                ("image-depth", 4),
                ("image-metadata", 2),
            ];
            for (id, count) in groups {
                for i in 0..count {
                    assert_eq!(w.find((id, i)).disabled(), Some(true), "{id}-{i}");
                    w.hover((id, i), cx);
                    assert_fill(w, (id, i), p.bg);
                    w.click((id, i), cx);
                    assert_eq!(w.find((id, 0usize)).selected(), Some(true));
                }
            }
            for id in ["image-quality", "image-speed"] {
                let before = w.find(id).value().unwrap().to_owned();
                w.click(id, cx);
                assert_ne!(w.find(id).focused(), Some(true), "{id}");
                w.press("ctrl-a", cx);
                w.press("backspace", cx);
                assert_eq!(w.find(id).value(), Some(before.as_str()));
            }
            w.click(("image-format", 1usize), cx);
            for (id, count) in groups {
                assert_ne!(w.find((id, 0usize)).disabled(), Some(true));
                w.click((id, count - 1), cx);
            }
            w.click("image-speed", cx);
            w.press("ctrl-a", cx);
            w.input("8", cx);
            assert_eq!(w.find("image-speed").value(), Some("8"));
            w.click("image-quality", cx);
            w.press("ctrl-a", cx);
            w.input("101", cx);
            w.click(("image-format", 0usize), cx);
            w.press("backspace", cx);
            assert_eq!(w.find("image-quality").value(), Some("101"));
            w.click(("image-depth", 0usize), cx);
            w.click(("image-format", 1usize), cx);
            for (id, count) in groups {
                assert_eq!(w.find((id, count - 1)).selected(), Some(true));
            }
            assert_eq!(w.find("image-quality").value(), Some("101"));
            w.click(("image-format", 0usize), cx);
            w.click("image-save", cx);
        });
        assert_eq!(ui.windows().len(), 1);
        ui.update(|_, cx| {
            let saved = Config::load(&manager.read(cx).data).unwrap().settings;
            assert!(!saved.avif);
            assert_ne!(saved.quality, 101);
        });
    });
}

#[gpui_kit::test]
fn folder_marker_tracks_manual_path_edits_and_cancel_discards_them(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        images_page(ui, manager);
        let mut panel = open_panel(ui, "job-image-target");
        click(&mut panel, "image-folder-1");
        assert!(panel.debug_bounds("image-folder-check-1").is_some());
        panel.update(|w, cx| {
            w.click("image-path", cx);
            w.press("ctrl-a", cx);
            w.input("/root/models/v2", cx);
        });
        assert!(panel.debug_bounds("image-folder-check-1").is_none());
        assert!(panel.debug_bounds("image-folder-check-2").is_some());
        panel.update(|w, cx| w.click("image-cancel", cx));
        ui.update(|_, cx| assert!(manager.read(cx).c.image_target.is_none()));
    });
}

#[gpui_kit::test]
fn encoding_can_be_set_without_a_target_and_cancel_preserves_it(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        images_page(ui, manager);
        let mut encoder = open_panel(ui, "job-image-settings");
        assert_eq!(encoder.window_title().as_deref(), Some("图床编码方式"));
        click(ui, "job-image-settings");
        assert_eq!(ui.windows().len(), 2);
        encoder.update(|w, cx| {
            w.click(("image-format", 1usize), cx);
            w.click(("image-chroma", 2usize), cx);
            w.click(("image-depth", 3usize), cx);
            w.click(("image-metadata", 1usize), cx);
            w.click("image-quality", cx);
            w.press("ctrl-a", cx);
            w.input("101", cx);
            w.click("image-save", cx);
        });
        assert_eq!(ui.windows().len(), 2);
        ui.update(|_, cx| assert!(!manager.read(cx).c.settings.avif));
        encoder.update(|w, cx| {
            w.click("image-quality", cx);
            w.press("ctrl-a", cx);
            w.input("78", cx);
            w.click("image-save", cx);
        });
        assert_eq!(ui.windows().len(), 1);
        let mut encoder = open_panel(ui, "job-image-settings");
        encoder.update(|w, cx| {
            w.click(("image-format", 0usize), cx);
            w.press("escape", cx);
        });
        assert_eq!(ui.windows().len(), 1);
        ui.update(|_, cx| {
            let c = &manager.read(cx).c;
            assert!(c.image_target.is_none());
            assert!(c.settings.avif && c.settings.avif_metadata);
            assert_eq!(c.settings.avif_chroma, "yuv422p");
            assert_eq!(c.settings.avif_depth, 12);
            assert_eq!(c.settings.quality, 78);
            assert_eq!(super::avif_options(&c.settings).pixel_format(), "yuv422p12");
        });
        let mut encoder = open_panel(ui, "job-image-settings");
        encoder.update(|w, cx| {
            w.click(("image-format", 0usize), cx);
            w.click("image-save", cx);
        });
        ui.update(|_, cx| {
            let saved = Config::load(&manager.read(cx).data).unwrap().settings;
            assert!(!saved.avif);
            assert_eq!(super::avif_options(&saved).pixel_format(), "yuv422p12");
            assert!(saved.avif_metadata);
            assert_eq!(saved.quality, 78);
        });
    });
}

#[test]
fn folders_are_confined_to_the_selected_mount() {
    let files: Vec<_> = [
        "root/a/b/pic.png",
        "root/a/other",
        "root/x",
        "root/../private",
        "root2/wrong/file",
    ]
    .map(|path| FileEntry {
        path: path.into(),
        ..Default::default()
    })
    .into();
    assert_eq!(directories(&files, "root"), ["root", "root/a", "root/a/b"]);
    assert_eq!(destination("/root/a/", "root").unwrap(), "root/a");
    assert_eq!(destination("/", "").unwrap(), "");
    for invalid in ["root/../x", "root2/x", "x", "root//x", "/"] {
        assert!(destination(invalid, "root").is_err());
    }
}
