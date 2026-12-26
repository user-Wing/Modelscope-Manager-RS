use super::{Access, Kind, Node, current, tree};
use crate::{Account, Config, Mount};
use manager_integrations::{DavMapping, DavMount};
use modelscope_client::Repo;

const HOST: &str = "http://127.0.0.1:15555";

fn link(target: &str, source: &str) -> DavMount {
    DavMount {
        target: target.into(),
        source: source.into(),
    }
}

fn fixture() -> Config {
    let account = Account {
        id: "example".into(),
        label: "Demo".into(),
        cipher: String::new(),
    };
    let personal = Mount {
        account: account.id.clone(),
        repo: Repo::new("alice/photos", "dataset"),
        root: "shared".into(),
    };
    let public = Mount {
        account: String::new(),
        repo: Repo::new("alice/pictures", "model"),
        root: "a/b".into(),
    };
    let mapping = DavMapping {
        name: "Photo #1".into(),
        read_only: false,
        folders: vec!["2026/empty".into()],
        mounts: vec![
            link("2026/album", "datasets/alice/photos/album"),
            link("2026/album/public", "public/alice@pictures [model] [a@b]"),
            link("2026/missing", "models/alice/missing"),
        ],
    };
    Config {
        accounts: vec![account],
        mounts: vec![personal, public],
        mappings: vec![mapping],
        ..Default::default()
    }
}

fn at<'a>(rows: &'a [Node], key: &str) -> &'a Node {
    rows.iter()
        .find(|row| row.path == key)
        .unwrap_or_else(|| panic!("missing node {key}"))
}

#[test]
fn empty_configuration_still_has_all_gateway_namespaces() {
    let rows = tree::build(&Config::default(), HOST, []);
    assert_eq!(
        rows.iter().map(|n| n.path.as_str()).collect::<Vec<_>>(),
        ["", "models", "datasets", "public"]
    );
    assert!(rows[0].branch);
    assert_eq!(rows[3].access, Access::Read);
}

#[test]
fn nested_mounts_permissions_drives_and_encoded_urls_share_one_tree() {
    let c = fixture();
    let rows = tree::build(
        &c,
        HOST,
        [('M', String::new()), ('P', "Photo #1/2026/album".into())],
    );
    let root = &rows[0];
    assert_eq!(root.path, "");
    assert_eq!(root.url(HOST), format!("{HOST}/dav/"));
    assert_eq!(root.letters, "M: ");
    assert_eq!(
        at(&rows, "Photo #1").source,
        format!("{HOST}/Photo%20%231/")
    );
    assert_eq!(at(&rows, "Photo #1/2026").kind, Kind::Parent);
    assert_eq!(at(&rows, "Photo #1/2026/empty").kind, Kind::Folder);
    assert_eq!(at(&rows, "Photo #1/2026/empty").edit, Some((0, 3)));
    let album = at(&rows, "Photo #1/2026/album");
    assert!(album.branch);
    assert_eq!(album.letters, "P: ");
    assert_eq!(album.access, Access::Write);
    assert_eq!(
        album.url(HOST),
        format!("{HOST}/dav/Photo%20%231/2026/album")
    );
    let nested = at(&rows, "Photo #1/2026/album/public");
    assert_eq!(nested.access, Access::Read);
    assert_eq!(nested.source, "/public/alice@pictures [model] [a@b]");
    assert_eq!(at(&rows, "Photo #1/2026/missing").kind, Kind::MissingSource);
    assert_eq!(at(&rows, "datasets/alice/photos").access, Access::Upload);
    assert_eq!(
        at(&rows, "public/alice@pictures [model] [a@b]").access,
        Access::Read
    );
    assert_eq!(
        at(&rows, "datasets/alice/photos").source,
        "Demo  ·  alice/photos/shared"
    );
    let folded = tree::visible(rows, &["Photo #1/2026/album".to_owned()].into());
    assert_eq!(
        current(&folded, "Photo #1/2026/album/public").path,
        "Photo #1/2026/album"
    );
    assert!(folded.iter().any(|r| r.path == "Photo #1/2026/empty"));
}

#[test]
fn namespace_links_respect_nested_overrides_and_missing_accounts() {
    let mut c = fixture();
    c.mappings[0].read_only = true;
    c.mappings[0].mounts = vec![
        link("group", "datasets"),
        link("mirror", "datasets/alice"),
        link("mirror/photos", "public"),
    ];
    c.mounts.push(Mount {
        root: "duplicate".into(),
        ..c.mounts[0].clone()
    });
    let rows = tree::build(&c, HOST, []);
    let group = at(&rows, "Photo #1/group/alice/photos");
    assert_eq!(group.source, "/datasets/alice/photos");
    assert_eq!(group.access, Access::Read);
    assert_eq!(at(&rows, "Photo #1/mirror/photos").source, "/public");
    assert_eq!(
        at(&rows, "Photo #1/mirror/photos/alice@pictures [model] [a@b]").access,
        Access::Read
    );
    assert_eq!(at(&rows, "datasets/alice/photos").kind, Kind::Duplicate);
    c.accounts.clear();
    let missing = tree::build(&c, HOST, []);
    assert_eq!(
        at(&missing, "Photo #1/group/alice/photos").kind,
        Kind::MissingAccount
    );
    assert_eq!(at(&missing, "datasets/alice/photos").access, Access::None);
}

#[cfg(debug_assertions)]
#[gpui_kit::test]
fn all_paths_tab_expands_selects_and_locates_the_mapping(cx: &mut gpui_kit::TestAppContext) {
    use crate::ui_tests::{click, with_explorer};
    use gpui_kit::test::TestWindowExt;
    with_explorer(cx, |ui, manager| {
        ui.update(|w, cx| {
            manager.update(cx, |s, cx| {
                let c = fixture();
                s.c.accounts = c.accounts;
                s.c.mounts = c.mounts;
                s.c.mappings = c.mappings;
                s.go(6);
                cx.notify();
            });
            w.render_frame(cx);
        });
        click(ui, "dav-tree-open");
        let item = "dav-node-Photo #1/2026/album/public";
        assert!(ui.debug_bounds(item).is_some());
        click(ui, "dav-fold-Photo #1/2026/album");
        assert!(ui.debug_bounds(item).is_none());
        click(ui, "dav-fold-Photo #1/2026/album");
        assert!(ui.debug_bounds(item).is_some());
        click(ui, "dav-tree-collapse");
        assert!(ui.debug_bounds(item).is_none());
        assert!(ui.debug_bounds("dav-node-Photo #1").is_some());
        click(ui, "dav-tree-expand");
        click(ui, item);
        ui.update(|_, cx| {
            assert_eq!(
                manager.read(cx).dav_overview.selected,
                "Photo #1/2026/album/public"
            )
        });
        click(ui, "dav-tree-edit");
        ui.update(|_, cx| {
            let s = manager.read(cx);
            assert!(!s.dav_overview.open);
            assert_eq!((s.dav_selected, s.dav_link), (0, 1));
            assert!(s.gateway.is_none());
        });
    });
}
