use super::{
    Action, Config, Diff, FileEntry, LOCAL_BIN, Location, Mount, Path, Plan, align, check_roots,
    cloud_files, fs, local_files, scan,
};

fn local(path: &Path) -> Location {
    Location::Local(path.to_owned())
}

fn cloud(repo: &str, dir: &str) -> Location {
    Location::Cloud(
        Mount {
            account: "fixture".into(),
            repo: modelscope_client::Repo::new(repo, "dataset"),
            root: "test".into(),
        },
        dir.into(),
    )
}

fn file(path: &str, size: u64, sha: &str) -> FileEntry {
    FileEntry {
        path: path.into(),
        size,
        sha256: sha.into(),
        ..Default::default()
    }
}

#[test]
fn large_picker_lists_only_immediate_children_and_stays_in_scope() {
    let mut items = (0..20000)
        .map(|i| file(&format!("root/一/series-{i}/sub/file"), 1, ""))
        .collect::<Vec<_>>();
    items.extend([
        file("root/二/leaf", 2, ""),
        file("root/direct-file", 3, ""),
        file("root-other/escape/leaf", 4, ""),
        file("root/.manager-trash/batch/item", 5, ""),
        file("root/hidden/bin/item", 6, ""),
        FileEntry {
            path: "root/empty".into(),
            is_dir: true,
            ..Default::default()
        },
    ]);
    assert_eq!(
        super::child_folders("root", items, "root/hidden"),
        ["empty", "一", "二"]
    );
    assert_eq!(
        super::child_folders(
            "",
            vec![
                FileEntry {
                    path: "根目录".into(),
                    is_dir: true,
                    ..Default::default()
                },
                file("readme", 1, "")
            ],
            ""
        ),
        ["根目录"]
    );
}

#[test]
fn independent_cloud_roots_align_paths_and_distinguish_missing_from_empty() {
    let a = cloud("u/s", "test/left");
    let b = cloud("u/p", "test/right");
    let left = cloud_files(
        &a,
        vec![
            file("test/left/d/same", 2, &"a".repeat(64)),
            file("test/left/d/zero", 0, ""),
            file("test/left/other", 3, ""),
            file("test/leftover/other", 8, ""),
            file("test/left/.manager-trash/x", 5, ""),
        ],
        ".manager-trash",
    )
    .unwrap();
    let right = cloud_files(
        &b,
        vec![
            file("test/right/d/same", 2, &"A".repeat(64)),
            file("test/right/only", 1, ""),
            file("test/right/other", 3, ""),
        ],
        ".manager-trash",
    )
    .unwrap();
    let result = align([a, b], [String::new(), String::new()], [left, right], false).unwrap();
    assert_eq!(result.rows.len(), 5);
    for (name, kind) in [
        ("d/same", Diff::Same),
        ("d/zero", Diff::Left),
        ("other", Diff::Unknown),
        ("only", Diff::Right),
        ("d", Diff::Different),
    ] {
        assert_eq!(
            result.rows.iter().find(|r| r.name() == name).unwrap().kind,
            kind
        );
    }
}

#[test]
fn compare_directory_classifies_and_sorts() {
    let tmp = tempfile::tempdir().unwrap();
    for (name, content) in [
        ("same.txt", "hello"),
        ("diff.txt", "local"),
        ("local-only.txt", "only local"),
    ] {
        fs::write(tmp.path().join(name), content).unwrap();
    }
    let sha = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    let l = local(tmp.path());
    let r = cloud("u/r", "test/cloud");
    let files = cloud_files(
        &r,
        vec![
            file("test/cloud/same.txt", 5, sha),
            file("test/cloud/diff.txt", 5, sha),
            file("test/cloud/remote-only.txt", 4, ""),
            file("test/cloud/nested/ignored.txt", 1, ""),
        ],
        ".manager-trash",
    )
    .unwrap();
    let result = align(
        [l, r],
        Default::default(),
        [local_files(tmp.path()).unwrap(), files],
        false,
    )
    .unwrap();
    assert_eq!(result.counts, [1, 1, 1, 2, 0, 0]);
}

#[test]
fn mirror_never_removes_hidden_or_unselected_rows_and_rechecks_changes() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    fs::write(a.path().join("common"), b"new data").unwrap();
    fs::write(b.path().join("common"), b"old").unwrap();
    fs::write(b.path().join("extra"), b"recover me").unwrap();
    fs::write(b.path().join("keep"), b"excluded").unwrap();
    let ends = [local(a.path()), local(b.path())];
    let cfg = Config::default();
    let data = tempfile::tempdir().unwrap();
    let result = scan(&cfg, data.path(), ends, false, None).unwrap();
    let scope: Vec<_> = result
        .rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| (r.name() != "keep").then_some(i))
        .collect();
    let plan = Plan::build(&result, &scope, Action::Mirror(0)).unwrap();
    assert_eq!(plan.copy[0].len(), 1);
    assert_eq!(plan.remove[1].len(), 1);
    plan.run(&cfg, data.path(), &result).unwrap();
    assert_eq!(fs::read(b.path().join("common")).unwrap(), b"new data");
    assert_eq!(fs::read(b.path().join("keep")).unwrap(), b"excluded");
    assert!(!b.path().join("extra").exists());
    assert!(b.path().join(LOCAL_BIN).is_dir());
    assert!(plan.run(&cfg, data.path(), &result).is_err());
}

#[test]
fn rejects_overlapping_roots_unsafe_paths_and_case_collisions() {
    assert!(check_roots(&[cloud("u/r", "test"), cloud("u/r", "test/child")]).is_err());
    assert!(check_roots(&[cloud("u/r", "outside"), cloud("u/p", "test")]).is_err());
    let a = cloud("u/s", "test");
    let b = cloud("u/p", "test");
    assert!(cloud_files(&a, vec![file("test/../bad", 1, "")], ".manager-trash").is_err());
    let files = cloud_files(
        &a,
        vec![file("test/A", 1, ""), file("test/a", 2, "")],
        ".manager-trash",
    )
    .unwrap();
    assert!(align([a, b], Default::default(), [files, vec![]], true).is_err());
}

#[test]
fn update_respects_timestamps_unknown_hashes_and_read_only_destinations() {
    let a = cloud("u/s", "test");
    let mut b = cloud("u/p", "test");
    let items = |side: usize| {
        ["left-new", "right-new", "tie", "unknown"]
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let mut f = file(name, if i == 3 { 1 } else { 1 + side as u64 }, "");
                f.last_modified = if i == side {
                    "2026-12-31T10:00:00Z"
                } else {
                    "2026-11-30T12:00:00Z"
                }
                .into();
                f
            })
            .collect()
    };
    let result = align(
        [a.clone(), b.clone()],
        Default::default(),
        [items(0), items(1)],
        false,
    )
    .unwrap();
    let plan = Plan::build(&result, &[0, 1, 2, 3], Action::Update(None)).unwrap();
    assert_eq!(plan.copy, [vec![0], vec![1]]);
    assert_eq!(plan.skipped, 2);
    if let Location::Cloud(m, _) = &mut b {
        m.account.clear();
    }
    let result = align([a, b], Default::default(), [items(0), items(1)], false).unwrap();
    assert!(Plan::build(&result, &[0], Action::Update(None)).is_err());
    assert!(Plan::build(&result, &[1], Action::Copy(1)).is_ok());
}

#[test]
fn moving_local_empty_folders_to_git_never_discards_them() {
    let a = tempfile::tempdir().unwrap();
    fs::create_dir(a.path().join("empty")).unwrap();
    let result = align(
        [local(a.path()), cloud("u/p", "test")],
        Default::default(),
        [local_files(a.path()).unwrap(), vec![]],
        false,
    )
    .unwrap();
    assert!(Plan::build(&result, &[0], Action::Move(0)).is_err());
}

#[cfg(unix)]
#[test]
fn skipped_symlink_is_never_a_write_target() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir(a.path().join("nested")).unwrap();
    fs::write(a.path().join("nested/sample"), "stay inside").unwrap();
    std::os::unix::fs::symlink(outside.path(), b.path().join("nested")).unwrap();
    let cfg = Config::default();
    let r = scan(
        &cfg,
        a.path(),
        [local(a.path()), local(b.path())],
        false,
        None,
    )
    .unwrap();
    assert!(
        Plan::build(&r, &[0, 1], Action::Copy(0))
            .unwrap()
            .run(&cfg, a.path(), &r)
            .is_err()
    );
    assert!(!outside.path().join("sample").exists());
}

#[cfg(debug_assertions)]
#[gpui_kit::test]
fn comparison_picks_cloud_folders_and_previews_only_selected_changes(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::ui_tests::{click, with_explorer};
    use gpui_kit::{Modifiers, MouseButton, VisualTestContext, test::TestWindowExt};
    with_explorer(cx, |ui, manager| {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        fs::write(a.path().join("a"), "one\ntwo\n").unwrap();
        fs::write(b.path().join("a"), "added\none\ntwo\n").unwrap();
        fs::write(a.path().join("b"), "leave me").unwrap();
        fs::create_dir(a.path().join("dir")).unwrap();
        fs::write(a.path().join("dir/nested"), "ignore").unwrap();
        let wait = |ui: &mut VisualTestContext| {
            for _ in 0..200 {
                if ui.update(|w, cx| {
                    manager.update(cx, |s, cx| s.tick(cx));
                    w.render_frame(cx);
                    manager.read(cx).pending == 0
                        && manager
                            .read(cx)
                            .queue
                            .jobs()
                            .iter()
                            .all(|j| j.status.finished())
                }) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("comparison did not finish");
        };
        let right_click = |ui: &mut VisualTestContext| {
            let point = ui.debug_bounds("cmp-cell-0-0").unwrap().center();
            ui.simulate_mouse_move(point, None, Modifiers::none());
            ui.simulate_mouse_down(point, MouseButton::Right, Modifiers::none());
            ui.simulate_mouse_up(point, MouseButton::Right, Modifiers::none());
            ui.update(|w, cx| w.render_frame(cx));
        };
        ui.update(|w, cx| {
            manager.update(cx, |s, cx| {
                s.go(9);
                s.compare.ends = [None, None];
                cx.notify();
            });
            w.render_frame(cx);
        });
        click(ui, "cmp-cloud-l");
        ui.update(|w, cx| {
            manager.update(cx, |s, cx| {
                let p = s.compare.picker.as_mut().unwrap();
                p.mount = s.current.clone();
                p.dir = "root".into();
                p.levels
                    .insert("root".into(), vec!["first".into(), "second".into()]);
                p.levels.insert("root/second".into(), vec!["leaf".into()]);
                p.levels.insert("root/second/leaf".into(), vec![]);
                s.folder_query
                    .update(cx, |q, cx| q.set_value("second", w, cx));
                s.filter_cloud_dirs(cx);
                assert_eq!(s.compare.picker.as_ref().unwrap().hits, [1]);
            });
            w.render_frame(cx);
        });
        click(ui, "cmp-choice-1");
        ui.update(|_, cx| {
            let ui = &manager.read(cx).compare;
            assert!(
                ui.picker.is_some(),
                "entering a folder should not select it"
            );
            assert!(ui.ends[0].is_none());
            let p = ui.picker.as_ref().unwrap();
            assert_eq!(p.names(), ["leaf"]);
            assert_eq!(p.hits, [0]);
        });
        click(ui, "cmp-choice-0");
        assert!(ui.debug_bounds("cmp-choice-0").is_none());
        assert!(ui.debug_bounds("cmp-use-folder").is_some());
        click(ui, "cmp-picker-up");
        click(ui, "cmp-choice-0");
        click(ui, "cmp-crumb-0");
        assert!(ui.debug_bounds("cmp-picker-up").is_none());
        click(ui, "cmp-choice-1");
        click(ui, "cmp-use-folder");
        ui.update(|w, cx| {
            manager.update(cx, |s, cx| {
                assert!(
                    matches!(&s.compare.ends[0],Some(Location::Cloud(_,dir)) if dir=="root/second")
                );
                assert!(s.compare.ends[1].is_none());
                let r = scan(
                    &s.c,
                    &s.data,
                    [local(a.path()), local(b.path())],
                    false,
                    None,
                )
                .unwrap();
                s.compare.ends = r.ends.clone().map(Some);
                s.compare.result = Some(std::sync::Arc::new(r));
                s.filter_comparison(cx);
            });
            w.render_frame(cx);
        });
        click(ui, "cmp-filter-2");
        ui.update(|_, cx| assert_eq!(manager.read(cx).compare.visible, [1, 3]));
        click(ui, "cmp-filter-0");
        click(ui, "cmp-expand-0-2");
        ui.update(|_, cx| assert_eq!(manager.read(cx).compare.visible, [2, 3, 0, 1]));
        click(ui, "cmp-expand-0-2");
        ui.update(|_, cx| assert_eq!(manager.read(cx).compare.visible, [2, 0, 1]));
        let body = ui.debug_bounds("cmp-body").unwrap();
        let left = ui.debug_bounds("cmp-cell-0-1").unwrap();
        let right = ui.debug_bounds("cmp-cell-1-1").unwrap();
        assert!(left.size.width > body.size.width * 0.4);
        assert_eq!(right.size.width, left.size.width);
        assert_eq!(
            right.origin.x,
            ui.debug_bounds("cmp-cell-1-0").unwrap().origin.x
        );
        right_click(ui);
        click(ui, "menu-cmp-sync");
        assert!(ui.debug_bounds("menu-cmp-both").is_some());
        click(ui, "menu-cmp-mirror-r");
        ui.update(|_, cx| {
            let c = &manager.read(cx).compare;
            assert_eq!(c.preview.as_ref().unwrap().1.copy[0], [0]);
        });
        click(ui, "cmp-close");
        assert_eq!(
            fs::read_to_string(b.path().join("a")).unwrap(),
            "added\none\ntwo\n"
        );
        right_click(ui);
        click(ui, "menu-cmp-copy-r");
        click(ui, "cmp-close");
        ui.update(|w, cx| w.press("f7", cx));
        wait(ui);
        ui.update(|_, cx| {
            let s = manager.read(cx);
            assert_eq!(s.compare.panel.as_ref().expect("diff").lines.len(), 3);
            assert!(!s.compare.panel.as_ref().unwrap().lines[1].1);
        });
        click(ui, "cmp-close");
        ui.update(|w, cx| w.press("shift-f5", cx));
        wait(ui);
        ui.update(|w, cx| {
            assert!(manager.read(cx).compare.selection.contains(&0));
            w.press("ctrl-r", cx);
            w.render_frame(cx);
        });
        click(ui, "cmp-apply");
        ui.update(|_, cx| {
            let s = manager.read(cx);
            assert!(!s.compare.busy);
            assert_eq!(s.queue.jobs().len(), 1);
            assert!(s.status.contains("已添加任务"));
        });
        wait(ui);
        assert_eq!(
            fs::read_to_string(b.path().join("a")).unwrap(),
            "one\ntwo\n"
        );
        assert!(!b.path().join("b").exists());
        click(ui, "cmp-cell-0-2");
        ui.update(|w, cx| {
            w.press("enter", cx);
            assert_eq!(manager.read(cx).compare.visible, [3]);
        });
    });
}

#[test]
fn empty_directory_deletion_can_be_recovered() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let cfg = Config::default();
    fs::create_dir(a.path().join("empty")).unwrap();
    let result = scan(
        &cfg,
        b.path(),
        [local(a.path()), local(b.path())],
        false,
        None,
    )
    .unwrap();
    Plan::build(&result, &[0], Action::Delete(0))
        .unwrap()
        .run(&cfg, b.path(), &result)
        .unwrap();
    assert!(!a.path().join("empty").exists());
    assert!(
        a.path()
            .join(LOCAL_BIN)
            .read_dir()
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
            .join("empty")
            .is_dir()
    );
}

#[cfg(windows)]
#[test]
fn windows_copy_rejects_case_collisions_before_writing_anything() {
    let a = cloud("u/s", "test");
    let b = tempfile::tempdir().unwrap();
    let files = cloud_files(&a, vec![file("test/X", 1, ""), file("test/x", 2, "")], "").unwrap();
    let result = align(
        [a, local(b.path())],
        Default::default(),
        [files, vec![]],
        false,
    )
    .unwrap();
    assert!(Plan::build(&result, &[0, 1], Action::Copy(0)).is_err());
}

#[test]
fn bidirectional_update_splits_without_unselected_files() {
    let dir = tempfile::tempdir().unwrap();
    let result = align(
        [local(dir.path()), cloud("test/r", "test")],
        ["".into(), "head".into()],
        [
            vec![file("up", 20, ""), file("other", 33, "")],
            vec![file("down", 10, "")],
        ],
        false,
    )
    .unwrap();
    let jobs = Plan::build(
        &result,
        &[result.index["up"], result.index["down"]],
        Action::Update(None),
    )
    .unwrap()
    .into_jobs(&result)
    .unwrap();
    assert_eq!(jobs.len(), 2);
    assert_eq!(
        (jobs[0].direction, jobs[0].total),
        (super::Direction::Upload, 20)
    );
    assert_eq!(
        (jobs[1].direction, jobs[1].total),
        (super::Direction::Download, 10)
    );
    assert!(
        jobs.iter()
            .all(|j| !j.comparison.as_ref().unwrap().contains("other"))
    );
}
