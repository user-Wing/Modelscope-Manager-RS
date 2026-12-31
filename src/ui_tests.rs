//! GPUI records debug selectors in debug test builds only.
#![cfg(debug_assertions)]

use super::{Config, FileEntry, Manager, Mount, Queue};
use crate::insight;
use gpui_kit::{
    AppContext, Entity, Focusable, Modifiers, TestAppContext, VisualTestContext, base::Root, px,
    size, test::TestWindowExt,
};
use modelscope_client::Repo;

pub(crate) fn with_explorer(
    cx: &mut TestAppContext,
    check: impl FnOnce(&mut VisualTestContext, &Entity<Manager>),
) {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().to_owned();
    let data = app.join("data");
    let config = Config::load(&data).unwrap();
    let queue = Queue::open(&data, app.join("unused.exe"), |_| {
        anyhow::bail!("UI tests cannot access a remote account")
    })
    .unwrap();
    cx.update(gpui_kit::init);
    let mut view = None;
    let handle = cx.open_window(size(px(1240.), px(800.)), |window, cx| {
        let manager = cx.new(|cx| {
            let mut s = Manager::new(app, config, queue, window, cx);
            // Populate after startup so no repository refresh is scheduled.
            let mount = Mount {
                account: "fixture".into(),
                repo: Repo::new("test/files", "dataset"),
                root: "root".into(),
            };
            s.c.active = mount.key();
            s.c.add_mount(mount.clone());
            s.current = Some(mount);
            s.folder = "root/models/v2".into();
            s.files = std::sync::Arc::new(
                [
                    "root/models",
                    "root/models/v2",
                    "root/models/v2/模型.V2.bin",
                ]
                .into_iter()
                .map(|path| FileEntry {
                    path: path.into(),
                    is_dir: !path.ends_with(".bin"),
                    ..Default::default()
                })
                .collect(),
            );
            s.relist(cx);
            s
        });
        view = Some(manager.clone());
        Root::new(manager, window, cx)
    });
    let mut ui = VisualTestContext::from_window(handle.into(), cx);
    ui.update(|window, cx| window.render_frame(cx));
    check(&mut ui, &view.unwrap());
    ui.update(|window, _| window.remove_window());
    ui.run_until_parked();
    temp.close().unwrap();
}

pub(crate) fn click(ui: &mut VisualTestContext, selector: &'static str) {
    let bounds = ui
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    assert!(bounds.size.width > px(0.) && bounds.size.height > px(0.));
    ui.simulate_mouse_move(bounds.center(), None, Modifiers::none());
    ui.simulate_click(bounds.center(), Modifiers::none());
    ui.update(|window, cx| window.render_frame(cx));
}

#[gpui_kit::test]
fn history_lists_can_drag_and_filter_without_changing_restore_target(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        ui.update(|w, cx| {
            manager.update(cx, |s, cx| {
                s.history.key = s.current.as_ref().unwrap().key();
                s.history.snapshots = (0..100)
                    .map(|i| insight::Snapshot {
                        id: i,
                        name: format!("snapshot-{i}"),
                        note: if i == 85 {
                            "测试Model".into()
                        } else {
                            String::new()
                        },
                        revision: format!("{i:040x}"),
                        ..Default::default()
                    })
                    .collect();
                s.history.browse_rev = "b".repeat(40);
                s.history.browse_files = (0..2_000)
                    .map(|i| FileEntry {
                        path: format!("root/目录/Model-{i}.txt"),
                        ..Default::default()
                    })
                    .collect::<Vec<_>>()
                    .into();
                s.filter_history(cx);
                s.page = 8;
                cx.notify();
            });
            w.render_frame(cx);
        });
        for selector in ["history-left-list", "history-right-list"] {
            let bounds = ui
                .debug_bounds(selector)
                .expect("missing history scroll area");
            let start = gpui_kit::point(bounds.right() - px(5.), bounds.top() + px(9.));
            let end = gpui_kit::point(start.x, bounds.bottom() - px(8.));
            let button = gpui_kit::MouseButton::Left;
            ui.simulate_mouse_move(start, None, Modifiers::none());
            ui.simulate_mouse_down(start, button, Modifiers::none());
            ui.simulate_mouse_move(end, Some(button), Modifiers::none());
            ui.simulate_mouse_up(end, button, Modifiers::none());
            ui.update(|w, cx| w.render_frame(cx));
        }
        ui.update(|w, cx| {
            use gpui_kit::component::scroll::ScrollbarHandle;
            let s = manager.read(cx);
            assert!(
                s.history.side_scroll.offset().y < -px(100.),
                "bookmarks did not scroll"
            );
            assert!(
                s.history.file_scroll.offset().y < -px(500.),
                "files did not scroll"
            );
            s.history_query
                .clone()
                .update(cx, |i, cx| i.replace_all("测试model", w, cx));
            manager
                .read(cx)
                .history_path
                .clone()
                .update(cx, |i, cx| i.replace_all("目录/model-1801.TXT", w, cx));
        });
        ui.run_until_parked();
        ui.update(|w, cx| w.render_frame(cx));
        assert!(ui.debug_bounds("snap-open-85").is_some());
        assert!(ui.debug_bounds("snap-open-84").is_none());
        click(ui, "history-restore-1801");
        ui.update(|_, cx| {
            let s = manager.read(cx);
            assert_eq!(s.history.file_hits.as_deref(), Some(&[1801][..]));
            let (_, _, revision, path) = s.pending_restore.as_ref().unwrap();
            assert_eq!(path, "root/目录/Model-1801.txt");
            assert_eq!(*revision, "b".repeat(40));
        });
    })
}

#[gpui_kit::test]
fn history_cache_is_bound_to_commit_and_mount_and_late_requests_are_discarded(
    cx: &mut TestAppContext,
) {
    with_explorer(cx, |ui, manager| {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let store = |s: &Manager, rev: &str| {
            let m = s.current.as_ref().unwrap();
            let files = [
                FileEntry {
                    path: "other/invisible".into(),
                    ..Default::default()
                },
                FileEntry {
                    path: "root/folder".into(),
                    is_dir: true,
                    ..Default::default()
                },
                FileEntry {
                    path: format!("root/{rev}"),
                    sha256: "c".repeat(64),
                    ..Default::default()
                },
            ];
            super::store_index(&s.data, std::slice::from_ref(m), &files, Some(rev)).unwrap();
        };
        ui.update(|_, cx| {
            manager.update(cx, |s, cx| {
                s.history.key = s.current.as_ref().unwrap().key();
                store(s, &a);
                s.history_browse(b.clone(), cx);
                s.history_browse(a.clone(), cx);
            })
        });
        ui.run_until_parked();
        let original = ui.update(|_, cx| {
            manager.update(cx, |s, cx| {
                assert!(!s.history.browse_failed);
                assert_eq!(s.history.browse_files.len(), 1);
                assert_eq!(s.history.browse_files[0].path, format!("root/{a}"));
                let original = s.history.browse_files.clone();
                store(s, &b);
                s.history_browse(b.clone(), cx);
                original
            })
        });
        ui.run_until_parked();
        ui.update(|w, cx| {
            manager.update(cx, |s, cx| {
                assert_eq!(s.history.browse_files[0].path, format!("root/{b}"));
                s.history_browse(a.clone(), cx);
                assert!(std::sync::Arc::ptr_eq(&original, &s.history.browse_files));
                s.history_path
                    .update(cx, |i, cx| i.replace_all("CCCC", w, cx));
                s.current.as_mut().unwrap().root = "other".into();
                s.ensure_history_if_needed(cx);
                s.history_browse(a.clone(), cx);
            })
        });
        ui.run_until_parked();
        ui.update(|_, cx| {
            let h = &manager.read(cx).history;
            assert!(h.browse_failed);
            assert!(h.browse_files.is_empty());
            assert!(h.file_hits.is_none());
        });
    });
}

#[gpui_kit::test]
fn history_search_covers_references_paths_and_hashes(cx: &mut TestAppContext) {
    use super::HistoryRow;
    with_explorer(cx, |ui, manager| {
        ui.update(|w, cx| {
            manager.update(cx, |s, cx| {
                s.history.master = "a".repeat(40);
                s.history.revisions = vec![
                    modelscope_client::RevisionInfo {
                        name: "master".into(),
                        kind: "branch".into(),
                        ..Default::default()
                    },
                    modelscope_client::RevisionInfo {
                        name: "V2.1".into(),
                        kind: "tag".into(),
                        ..Default::default()
                    },
                ];
                s.history.commits = vec![modelscope_client::CommitInfo {
                    id: "b".repeat(40),
                    subject: "Fix".into(),
                    paths: vec!["目录/测试.png".into()],
                    ..Default::default()
                }];
                s.history.browse_files = vec![FileEntry {
                    path: "x".into(),
                    sha256: "C".repeat(64),
                    ..Default::default()
                }]
                .into();
                s.history_path
                    .update(cx, |i, cx| i.replace_all("ccc", w, cx));
            })
        });
        for (q, expected) in [
            ("AAA", 0),
            ("v2.1", 1),
            ("测试", 2),
            ("fix", 2),
            ("BBB", 2),
            ("none", 3),
        ] {
            ui.update(|w, cx| {
                manager
                    .read(cx)
                    .history_query
                    .clone()
                    .update(cx, |i, cx| i.replace_all(q, w, cx))
            });
            ui.run_until_parked();
            ui.update(|_, cx| {
                let h = &manager.read(cx).history;
                let rows: Vec<_> = h
                    .rows
                    .iter()
                    .filter_map(|row| match row {
                        HistoryRow::Revision(i) => Some(*i),
                        HistoryRow::Commit(_) => Some(2),
                        _ => None,
                    })
                    .collect();
                assert_eq!(
                    rows,
                    if expected == 3 {
                        vec![]
                    } else {
                        vec![expected]
                    }
                );
            })
        }
        ui.update(|_, cx| {
            assert_eq!(
                manager.read(cx).history.file_hits.as_deref(),
                Some(&[0][..])
            )
        });
    });
}

#[gpui_kit::test]
fn dark_purple_skin_keeps_selection_visible_after_hover(cx: &mut TestAppContext) {
    use gpui_kit::component::ActiveTheme;
    with_explorer(cx, |ui, manager| {
        ui.update(|_, cx| {
            manager.update(cx, |s, _| {
                s.c.accounts.push(crate::Account {
                    id: "fixture".into(),
                    label: "Test".into(),
                    cipher: String::new(),
                })
            })
        });
        for mode in ["dark", "light"] {
            ui.update(|w, cx| {
                manager.update(cx, |s, cx| {
                    s.skin.accent = 0x4d3f9e;
                    s.skin.mode = mode.into();
                    s.theme(cx);
                    cx.notify();
                });
                w.render_frame(cx);
            });
            click(ui, "file-2");
            ui.simulate_mouse_move(gpui_kit::point(px(1.), px(1.)), None, Modifiers::none());
            for selector in ["page-1", "repo-0", "file-2"] {
                let bounds = ui.debug_bounds(selector).unwrap();
                ui.update(|w, cx| {
                    w.render_frame(cx);
                    let s = manager.read(cx);
                    let p = s.pal(cx);
                    assert_eq!(s.skin.accent, 0x4d3f9e);
                    assert_eq!(
                        cx.theme().primary,
                        gpui_kit::Hsla::from(gpui_kit::rgb(p.accent))
                    );
                    let area = bounds.scale(w.scale_factor());
                    let quads = w.painted_quads();
                    assert!(
                        quads
                            .iter()
                            .any(|q| q.bounds == area
                                && q.background == gpui_kit::rgb(p.light).into()),
                        "{mode} {selector} fill"
                    );
                    assert!(
                        quads.iter().any(|q| area.contains(&q.bounds.center())
                            && q.background == gpui_kit::rgb(p.accent).into()
                            && q.bounds.size.height > q.bounds.size.width),
                        "{mode} {selector} marker"
                    );
                });
            }
        }
    });
}

#[gpui_kit::test]
fn webdav_eye_only_reveals_new_input_and_resets_on_reopen(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        click(ui, "page-6");
        ui.update(|_, cx| manager.update(cx, |s, _| s.c.dav_password = "encrypted-fixture".into()));
        for action in ["dav-config", "dav-config", "dav-lan"] {
            click(ui, action);
            let field = ui.update(|w, cx| {
                let form = manager.read(cx).form.as_ref().unwrap();
                let field = form.fields.last().unwrap().1.clone();
                assert!(field.read(cx).presentation().is_masked());
                assert!(field.read(cx).value().is_empty());
                field.update(cx, |state, cx| state.set_value("sample", w, cx));
                field
            });
            ui.update(|w, cx| w.render_frame(cx));
            let bounds = ui.debug_bounds("dav-password").unwrap();
            let eye = gpui_kit::point(bounds.right() - px(20.), bounds.center().y);
            for masked in [false, true, false] {
                ui.simulate_mouse_move(eye, None, Modifiers::none());
                ui.simulate_click(eye, Modifiers::none());
                ui.update(|w, cx| {
                    w.render_frame(cx);
                    assert_eq!(field.read(cx).presentation().is_masked(), masked);
                    assert_eq!(field.read(cx).value(), "sample");
                });
            }
            click(ui, "cancel");
            ui.update(|_, cx| assert_eq!(manager.read(cx).c.dav_password, "encrypted-fixture"));
        }
    });
}

#[gpui_kit::test]
fn rail_and_tree_collapse_independently(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        let initial = ui.debug_bounds("file-2").unwrap().size.width;
        click(ui, "toggle-rail");
        let compact = ui.debug_bounds("file-2").unwrap().size.width;
        assert!(compact > initial);
        assert!(ui.debug_bounds("repo-tree").is_some());
        click(ui, "toggle-tree");
        assert!(ui.debug_bounds("repo-tree").is_none());
        assert!(ui.debug_bounds("file-2").unwrap().size.width > compact);
        ui.update(|_, cx| {
            let settings = Config::load(&manager.read(cx).data).unwrap().settings;
            assert!(settings.rail_collapsed && settings.tree_collapsed);
        });
        click(ui, "toggle-rail");
        assert!(ui.debug_bounds("repo-tree").is_none());
        click(ui, "toggle-tree");
        assert_eq!(ui.debug_bounds("file-2").unwrap().size.width, initial);
    });
}

#[gpui_kit::test]
fn empty_clipboard_shortcuts_stay_in_the_explorer(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        // Put paste between copy and cut so a missing binding cannot reuse the prior error.
        for (key, message) in [
            ("ctrl-c", "请先选择项目"),
            ("ctrl-v", "请先复制或剪切仓库中的文件"),
            ("ctrl-x", "请先选择项目"),
        ] {
            ui.update(|window, cx| {
                let s = manager.read(cx);
                assert!(s.focus.is_focused(window));
                assert!(s.selected.is_empty() && s.clipboard.is_none());
                window.press(key, cx);
                let s = manager.read(cx);
                assert!(s.failure);
                assert_eq!(s.status, message);
                assert!(s.clipboard.is_none() && !s.clipboard_busy);
                assert_eq!(s.pending, 0);
            });
        }
    });
}

#[gpui_kit::test]
fn context_menu_preserves_selection_and_rejects_unchanged_name(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        let point = ui.debug_bounds("file-2").unwrap().center();
        ui.simulate_mouse_move(point, None, Modifiers::none());
        ui.simulate_mouse_down(point, gpui_kit::MouseButton::Right, Modifiers::none());
        ui.simulate_mouse_up(point, gpui_kit::MouseButton::Right, Modifiers::none());
        ui.update(|window, cx| window.render_frame(cx));
        for selector in [
            "ctx-clipboard-copy",
            "ctx-clipboard-cut",
            "ctx-clipboard-paste",
        ] {
            assert!(ui.debug_bounds(selector).is_some());
        }
        click(ui, "ctx-rename");
        ui.update(|w, cx| {
            assert_eq!(manager.read(cx).form.as_ref().unwrap().action, "rename");
            w.press("enter", cx);
        });
        ui.update(|_, cx| {
            let s = manager.read(cx);
            assert_eq!(s.status, "名称未更改，请输入新名称");
            assert!(s.form.is_some() && s.failure);
            assert_eq!(s.pending, 0);
        });
    });
}

#[gpui_kit::test]
fn f2_selects_only_the_file_stem_and_escape_cancels(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        click(ui, "file-2");
        ui.update(|w, cx| w.press("f2", cx));
        ui.update(|window, cx| {
            let form = manager.read(cx).form.as_ref().expect("rename dialog");
            assert_eq!(form.action, "rename");
            assert_eq!(form.title, "重命名（区分大小写）");
            let field = form.fields[0].1.read(cx);
            assert!(field.focus_handle(cx).is_focused(window));
            assert_eq!(field.value(), "模型.V2.bin");
            assert_eq!(field.selected_value(), "模型.V2");
        });
        ui.update(|w, cx| w.input("模型.v2", cx));
        ui.update(|_, cx| {
            let form = manager.read(cx).form.as_ref().unwrap();
            assert_eq!(form.fields[0].1.read(cx).value(), "模型.v2.bin");
        });
        ui.update(|w, cx| w.press("escape", cx));
        ui.update(|window, cx| {
            let s = manager.read(cx);
            assert!(s.form.is_none());
            assert!(s.focus.is_focused(window));
            assert_eq!(s.files[2].path, "root/models/v2/模型.V2.bin");
            assert_eq!(s.pending, 0);
        });
    });
}

#[gpui_kit::test]
fn breadcrumbs_navigate_in_place_and_blank_space_edits(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        let windows = ui.windows();
        click(ui, "crumb-1");
        assert_eq!(ui.windows(), windows);
        ui.update(|_, cx| {
            let s = manager.read(cx);
            assert_eq!(s.folder, "root/models");
            assert_eq!(s.visible, [1]);
            assert!(!s.editing);
        });
        click(ui, "address-blank");
        ui.update(|window, cx| {
            let s = manager.read(cx);
            assert!(s.editing && s.form.is_none());
            let field = s.address.read(cx);
            assert!(field.focus_handle(cx).is_focused(window));
            assert_eq!(field.selected_value(), "/root/models");
        });
        ui.update(|w, cx| w.input("/root", cx));
        ui.update(|w, cx| w.press("escape", cx));
        ui.update(|window, cx| {
            let s = manager.read(cx);
            assert!(!s.editing);
            assert!(s.focus.is_focused(window));
            assert_eq!(s.folder, "root/models");
        });
        click(ui, "address-blank");
        ui.update(|w, cx| w.input("/root/models/v2", cx));
        ui.update(|w, cx| w.press("enter", cx));
        ui.update(|_, cx| {
            let s = manager.read(cx);
            assert!(!s.editing);
            assert_eq!(s.folder, "root/models/v2");
            assert_eq!(s.visible, [2]);
        });
        assert_eq!(ui.windows(), windows);
    });
}

#[gpui_kit::test]
fn search_updates_as_you_type_and_does_not_leak_parent_names(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        ui.update(|_, cx| {
            let s = manager.read(cx);
            crate::data::cache(&s.data, s.current.as_ref().unwrap(), Some(&s.files)).unwrap();
        });
        click(ui, "page-2");
        ui.update(|w, cx| w.input("models", cx));
        ui.run_until_parked();
        ui.update(|w, cx| {
            let s = manager.read(cx);
            assert_eq!(s.hits.len(), 1);
            assert_eq!(s.search_hit(0).unwrap().file.path, "root/models");
            w.press("ctrl-a", cx);
        });
        ui.update(|w, cx| w.input("path:models", cx));
        ui.run_until_parked();
        ui.update(|_, cx| assert_eq!(manager.read(cx).hits.len(), 3));
        ui.update(|w, cx| {
            w.press("ctrl-a", cx);
            w.input("模型", cx);
            w.input(".V2", cx);
        });
        ui.run_until_parked();
        ui.update(|_, cx| {
            let s = manager.read(cx);
            assert_eq!(s.hits.len(), 1);
            assert_eq!(
                s.search_hit(0).unwrap().file.path,
                "root/models/v2/模型.V2.bin"
            );
        });
    });
}

#[gpui_kit::test]
fn settings_inline_edits_save_on_enter_and_blur_and_revert_invalid_values(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        click(ui, "page-0");
        let edit = |ui: &mut VisualTestContext, selector, value: &str| {
            click(ui, selector);
            ui.update(|w, cx| w.press("ctrl-a", cx));
            ui.update(|w, cx| w.input(value, cx));
        };
        edit(ui, "field-index-time-0", "27");
        ui.update(|w, cx| w.press("enter", cx));
        ui.update(|_, cx| assert_eq!(manager.read(cx).c.settings.index_mins, 27));
        edit(ui, "field-font-1", "16");
        ui.update(|w, cx| {
            let field = manager.read(cx).settings_inputs["font"][1].read(cx);
            assert_eq!(field.value(), "16");
            assert!(field.focus_handle(cx).is_focused(w));
        });
        click(ui, "settings-tab-2");
        ui.run_until_parked();
        ui.update(|w, cx| {
            let s = manager.read(cx);
            assert_eq!(s.settings_tab, 2);
            assert!(s.focus.is_focused(w));
        });
        ui.update(|_, cx| assert_eq!(manager.read(cx).c.settings.size, 16));
        assert!(ui.debug_bounds("field-segments-0").is_none());
        click(ui, "toggle-segments");
        edit(ui, "field-segments-1", "129");
        ui.update(|w, cx| w.press("enter", cx));
        ui.update(|_, cx| {
            let s = manager.read(cx);
            assert!(s.failure && s.form.is_none());
            assert_eq!(s.c.settings.segments[1], 32);
            assert_eq!(s.settings_inputs["segments"][1].read(cx).value(), "32");
        });
        edit(ui, "field-segments-1", "12");
        click(ui, "toggle-segments");
        assert!(ui.debug_bounds("field-segments-0").is_none());
        ui.update(|_, cx| {
            let s = manager.read(cx);
            assert!(s.form.is_none());
            assert_eq!(Config::load(&s.data).unwrap().settings.segments[1], 12);
        });
    });
}

#[gpui_kit::test]
fn cached_name_sort_keeps_folders_first_in_both_directions(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        ui.update(|_, cx| {
            manager.update(cx, |s, cx| {
                let files = std::sync::Arc::make_mut(&mut s.files);
                for (name, is_dir) in [("z", true), ("A", true), ("a.bin", false), ("B.bin", false)]
                {
                    files.push(FileEntry {
                        path: format!("root/models/v2/{name}"),
                        is_dir,
                        ..Default::default()
                    });
                }
                s.relist(cx);
                assert_eq!(s.visible, [4, 3, 5, 6, 2]);
                s.desc = true;
                s.relist(cx);
                assert_eq!(s.visible, [3, 4, 2, 6, 5]);
            })
        });
    });
}

#[gpui_kit::test]
fn drops_hit_folder_rows_and_parent_crumbs_without_changing_view(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        ui.update(|w, cx| {
            manager.update(cx, |s, cx| {
                let files = std::sync::Arc::make_mut(&mut s.files);
                for (path, is_dir) in [
                    ("root/models/v2/target", true),
                    ("root/models/v2/target/模型.V2.bin", false),
                    ("root/models/模型.V2.bin", false),
                    ("root/models/v2/dir", true),
                    ("root/models/v2/target/dir", true),
                ] {
                    files.push(FileEntry {
                        path: path.into(),
                        is_dir,
                        ..Default::default()
                    });
                }
                s.relist(cx);
                cx.notify();
            });
            w.render_frame(cx);
        });
        for (from, to) in [
            ("file-2", "file-3"),
            ("file-6", "file-3"),
            ("file-2", "crumb-1"),
            ("file-2", "up"),
        ] {
            let start = ui.debug_bounds(from).unwrap().center();
            let end = ui.debug_bounds(to).unwrap().center();
            ui.update(|w, cx| {
                manager.update(cx, |s, _| s.note("ready"));
                w.drag(start, end, cx);
            });
            ui.update(|_, cx| {
                let s = manager.read(cx);
                assert_eq!(s.status, "目标已存在，请更换名称或目录", "{from} to {to}");
                assert_eq!(s.folder, "root/models/v2");
                assert_eq!(s.pending, 0);
            });
        }
    });
}

#[gpui_kit::test]
fn settings_schedule_edits_persist_and_rows_reindex(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        let edit = |ui: &mut VisualTestContext, selector, value: &str| {
            click(ui, selector);
            ui.update(|w, cx| w.press("ctrl-a", cx));
            ui.update(|w, cx| w.input(value, cx));
            ui.update(|w, cx| w.press("enter", cx));
        };
        click(ui, "page-0");
        click(ui, "settings-tab-2");
        assert!(ui.debug_bounds("schedule-add").is_none());
        edit(ui, "field-speed-0", "4096");
        edit(ui, "field-speed-1", "1024");
        click(ui, "toggle-schedule");
        assert!(ui.debug_bounds("field-schedule-0").is_none());
        click(ui, "schedule-add");
        edit(ui, "field-schedule-0", "23:30");
        edit(ui, "field-schedule-1", "6");
        edit(ui, "field-schedule-2", "2048");
        edit(ui, "field-schedule-3", "512");
        edit(ui, "field-schedule-1", "23:30");
        ui.update(|_, cx| {
            let s = manager.read(cx);
            assert!(s.failure && s.form.is_none());
            assert_eq!(s.settings_inputs["schedule"][1].read(cx).value(), "06:00");
            assert_eq!(s.c.settings.schedule, "23:30-06:00,2048,512");
        });
        click(ui, "schedule-add");
        edit(ui, "field-schedule-4", "00:00");
        edit(ui, "field-schedule-5", "00:30");
        edit(ui, "field-schedule-6", "0");
        click(ui, "field-schedule-7");
        ui.update(|w, cx| w.press("ctrl-a", cx));
        ui.update(|w, cx| w.input("128", cx));
        click(ui, "toggle-schedule");
        ui.run_until_parked();
        assert!(ui.debug_bounds("schedule-add").is_none());
        ui.update(|_, cx| {
            let s = manager.read(cx);
            let saved = Config::load(&s.data).unwrap().settings;
            assert_eq!(saved.schedule, "23:30-06:00,2048,512;00:00-00:30,0,128");
            assert_eq!(saved.limits_at(15), (0, 128));
            assert_eq!(saved.limits_at(30), (2048, 512));
            assert_eq!(saved.limits_at(360), (4096, 1024));
        });
        click(ui, "toggle-schedule");
        click(ui, "schedule-remove-0");
        assert!(ui.debug_bounds("field-schedule-4").is_none());
        edit(ui, "field-schedule-2", "64");
        ui.update(|_, cx| assert_eq!(manager.read(cx).c.settings.schedule, "00:00-00:30,64,128"));
        click(ui, "schedule-remove-0");
        ui.update(|_, cx| {
            let saved = Config::load(&manager.read(cx).data).unwrap().settings;
            assert!(saved.schedule.is_empty());
            assert_eq!(saved.limits_at(15), (4096, 1024));
        });
    });
}

#[gpui_kit::test]
fn theme_dropdown_selects_by_folder_and_persists_across_reloads(cx: &mut TestAppContext) {
    use gpui_kit::component::ActiveTheme;
    with_explorer(cx, |ui, manager| {
        click(ui, "page-0");
        click(ui, "settings-tab-3");
        let data = ui.update(|_, cx| manager.read(cx).data.clone());
        let original = ui.update(|_, cx| manager.read(cx).c.skin.clone());
        click(ui, "skin-picker");
        ui.run_until_parked();
        assert!(ui.debug_bounds("skin-choice-default").is_some());
        ui.update(|w, cx| w.press("escape", cx));
        ui.run_until_parked();
        for (folder, mode) in [("A", "light"), ("B", "dark")] {
            let dir = data.join("skin").join(folder);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("skin.ini"),
                format!(
                    "skin_name=测试主题\ncolor_mode={mode}\ntop_note={folder}\nbottom_note={mode}\n"
                ),
            )
            .unwrap();
        }
        std::fs::create_dir_all(data.join("skin/empty")).unwrap();
        click(ui, "skin-picker");
        ui.run_until_parked();
        assert!(ui.debug_bounds("skin-choice-empty").is_none());
        assert!(ui.debug_bounds("skin-choice-A").is_some());
        assert!(ui.debug_bounds("skin-choice-B").is_some());
        ui.update(|_, cx| assert_eq!(manager.read(cx).c.skin, original));
        for (id, folder, dark) in [("skin-choice-B", "B", true), ("skin-choice-A", "A", false)] {
            click(ui, id);
            ui.run_until_parked();
            ui.update(|_, cx| {
                let s = manager.read(cx);
                assert_eq!(s.c.skin, folder);
                assert_eq!(s.skin.top, folder);
                assert_eq!(cx.theme().is_dark(), dark);
                let saved = Config::load(&data).unwrap();
                assert_eq!(saved.skin, folder);
                assert_eq!(crate::Skin::load(&data, &saved.skin).bottom, s.skin.bottom);
            });
            click(ui, "skin-picker");
            ui.run_until_parked();
        }
        click(ui, "skin-choice-default");
        ui.run_until_parked();
        ui.update(|_, cx| {
            let s = manager.read(cx);
            assert_eq!(s.c.skin, original);
            assert_eq!(s.skin.name, "默认皮肤");
            assert!(s.skin.pictures.is_empty());
            assert_eq!(Config::load(&data).unwrap().skin, original);
        });
    });
}

#[gpui_kit::test]
fn settings_close_behavior_and_disclosures_in_both_themes(cx: &mut TestAppContext) {
    use crate::tray::CloseBehavior;
    use gpui_kit::component::ActiveTheme;
    with_explorer(cx, |ui, manager| {
        click(ui, "page-0");
        for expected in [
            CloseBehavior::Tray,
            CloseBehavior::Close,
            CloseBehavior::Ask,
        ] {
            click(ui, "close-behavior");
            ui.update(|_, cx| {
                let s = manager.read(cx);
                assert_eq!(s.c.settings.close_behavior, expected);
                assert_eq!(
                    Config::load(&s.data).unwrap().settings.close_behavior,
                    expected
                );
            });
        }
        for mode in ["dark", "light"] {
            click(ui, "settings-tab-3");
            click(ui, mode);
            ui.update(|_, cx| assert_eq!(cx.theme().is_dark(), mode == "dark"));
            click(ui, "settings-tab-2");
            let height = ui.debug_bounds("field-speed-0").unwrap().size.height;
            assert_eq!(height, px(32.));
            for id in [
                "field-speed-0",
                "toggle-schedule-control",
                "toggle-segments-control",
            ] {
                let bounds = ui.debug_bounds(id).unwrap();
                assert_eq!(bounds.size.height, height);
                ui.update(|w, cx| {
                    let p = manager.read(cx).pal(cx);
                    let expected = bounds.scale(w.scale_factor());
                    let quads = w.painted_quads();
                    // GPUI 分开绘制圆角控件的填充与边框。
                    assert!(
                        quads.iter().any(|q| q.bounds == expected
                            && q.background == gpui_kit::rgb(p.panel).into()),
                        "{mode} {id} background"
                    );
                    assert!(
                        quads.iter().any(|q| q.bounds == expected
                            && q.border_color == gpui_kit::rgb(p.line).into()),
                        "{mode} {id} border"
                    );
                });
            }
            click(ui, "toggle-schedule");
            click(ui, "toggle-segments");
            assert!(ui.debug_bounds("schedule-add").is_some());
            assert_eq!(
                ui.debug_bounds("field-segments-0").unwrap().size.height,
                height
            );
            click(ui, "toggle-segments");
            click(ui, "toggle-schedule");
        }
    });
}

#[gpui_kit::test]
fn archive_extraction_validates_selection_while_browsing(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        ui.update(|w, cx| {
            manager.update(cx, |s, cx| {
                s.archive = Some("root/data.zip".into());
                s.selected.clear();
                s.dispatch("archive-extract", w, cx);
                assert_eq!(s.status, "请先选择压缩包内文件");
                assert!(s.mount(true).is_err());
            });
        });
    });
}

#[gpui_kit::test]
fn workspace_views_render_with_data(cx: &mut TestAppContext) {
    with_explorer(cx, |ui, manager| {
        ui.update(|window, cx| {
            manager.update(cx, |s, cx| {
                let mount = s.current.clone().unwrap();
                let path = "root/models/v2/模型.V2.bin".to_string();
                let file_ref = insight::FileRef {
                    mount: mount.clone(),
                    path: path.clone(),
                    size: 10,
                    sha256: "a".repeat(64),
                    lfs: true,
                    modified: "2026-12-20T00:00:00Z".into(),
                };
                let mut analytics = insight::Analytics {
                    generated_at: 100,
                    files: 1,
                    dirs: 1,
                    size: 10,
                    lfs_files: 1,
                    lfs_size: 10,
                    ..Default::default()
                };
                analytics.repos.push(insight::RepoStat {
                    mount_key: mount.key(),
                    label: "fixture".into(),
                    repo_label: "dataset / test/files".into(),
                    repo_kind: "dataset".into(),
                    repo_id: "test/files".into(),
                    files: 1,
                    size: 10,
                    lfs_files: 1,
                    lfs_size: 10,
                    no_hash: 0,
                    no_date: 0,
                    trash_files: 0,
                    trash_size: 0,
                });
                analytics.extensions.push(insight::ExtStat {
                    ext: "bin".into(),
                    files: 1,
                    size: 10,
                });
                analytics.largest.push(file_ref.clone());
                analytics.duplicates.push(insight::DupGroup {
                    sha256: "a".repeat(64),
                    size: 10,
                    files: vec![file_ref.clone(), file_ref],
                });
                analytics.duplicate_files = 2;
                analytics.duplicate_bytes = 10;
                s.analytics = Some(analytics);
                s.history = super::HistoryUi {
                    key: mount.key(),
                    master: "a".repeat(40),
                    meta: Some(modelscope_client::RepoMeta {
                        display_name: "Files".into(),
                        description: "demo".into(),
                        file_size: 10,
                        downloads: 1,
                        license: "MIT".into(),
                        ..Default::default()
                    }),
                    revisions: vec![modelscope_client::RevisionInfo {
                        name: "master".into(),
                        kind: "branch".into(),
                        ..Default::default()
                    }],
                    commits: vec![modelscope_client::CommitInfo {
                        id: "b".repeat(40),
                        timestamp: 100,
                        subject: "init".into(),
                        paths: vec!["x".into()],
                    }],
                    snapshots: vec![insight::Snapshot {
                        id: 1,
                        ts: 100,
                        name: "snap".into(),
                        revision: "b".repeat(40),
                        note: "demo".into(),
                        ..Default::default()
                    }],
                    browse_rev: "b".repeat(40),
                    browse_files: vec![FileEntry {
                        path,
                        size: 10,
                        lfs: true,
                        ..Default::default()
                    }]
                    .into(),
                    ..Default::default()
                };
                s.filter_history(cx);
                s.compare.ends[1] = Some(super::compare::Location::Cloud(
                    mount,
                    "root/models/v2".into(),
                ));
                s.operations = vec![insight::OpRecord {
                    id: 1,
                    ts: 100,
                    kind: "rename".into(),
                    account: "fixture".into(),
                    repo_kind: "dataset".into(),
                    repo_id: "test/files".into(),
                    title: "批量重命名 · 1 个文件".into(),
                    file_count: 1,
                    payload: serde_json::json!({"changes": [["a", "b"]]}).to_string(),
                    state: 0,
                }];
                s.ops_loaded = true;
                cx.notify();
            });
            window.render_frame(cx);
        });
        for page in [7, 8, 9, 10] {
            ui.update(|_, cx| {
                manager.update(cx, |s, cx| {
                    s.go(page);
                    cx.notify();
                })
            });
            ui.update(|window, cx| window.render_frame(cx));
        }
    });
}
