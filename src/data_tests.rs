//! Synthetic, isolated fixtures. Never read the user's configuration or credentials.
use crate::{
    data::*,
    skin::{Skin, import_folder},
};
use anyhow::Result;
use modelscope_client::FileEntry;
use rusqlite::Connection;
use std::{fs, path::Path};

#[test]
fn regression_new_and_legacy_settings_keep_safe_defaults() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("manager-rs.json");
    for json in [None, Some("{}"), Some(r#"{"settings":{}}"#)] {
        if let Some(json) = json {
            fs::write(&path, json)?;
        }
        let mut cfg = Config::load(tmp.path())?;
        assert!(cfg.settings.trash_enabled && cfg.settings.webui_enabled);
        cfg.settings.trash_enabled = false;
        cfg.settings.webui_enabled = false;
        cfg.save(tmp.path())?;
        let loaded = Config::load(tmp.path())?;
        assert!(!loaded.settings.trash_enabled && !loaded.settings.webui_enabled);
    }
    Ok(())
}

#[test]
fn repository_urls_preserve_unicode_and_reject_untrusted_paths() -> Result<()> {
    let m =
        Mount::parse("modelscope.cn/datasets/user/set/tree/master/%E7%9B%AE%E5%BD%95/test%20one")?;
    assert_eq!(m.repo.id, "user/set");
    assert_eq!(m.root, "目录/test one");
    assert!(m.public());
    assert_eq!(Mount::parse(&m.url(&m.root, true))?.key(), m.key());
    assert_eq!(
        Mount::parse("https://www.modelscope.cn/models/user/model/files?path=one%2Ftwo")?.root,
        "one/two"
    );
    for url in [
        "https://modelscope.cn.example.org/models/a/b",
        "https://modelscope.cn@other.example.org/models/a/b",
        "https://modelscope.cn/datasets/a/b/files?path=..%2Fprivate",
        "https://modelscope.cn/models/a/b/files?path=C%3A%5CWindows",
        "https://modelscope.cn/models/a",
    ] {
        assert!(Mount::parse(url).is_err(), "{url}");
    }
    for path in [
        "",
        "/a",
        "../a",
        "a/../b",
        "a\\b",
        "a//b",
        "a/.",
        "a/b.",
        "a/b ",
        "file:stream",
        "a\0x",
    ] {
        assert!(validate_path(path).is_err(), "{path:?}");
    }
    Ok(())
}

#[test]
fn tree_excludes_sibling_prefixes_and_aggregates_nested_sizes() {
    let mut files: Vec<_> = [
        ("a/b/one", 5),
        ("a/b/c/two", 7),
        ("ab/file", 100),
        ("a/../file", 100),
    ]
    .into_iter()
    .map(|(path, size)| FileEntry {
        path: path.into(),
        size,
        ..Default::default()
    })
    .collect();
    tree(&mut files, "a");
    assert_eq!(files.len(), 4);
    assert!(
        files
            .iter()
            .any(|e| e.path == "a/b" && e.is_dir && e.size == 12)
    );
    assert!(
        files
            .iter()
            .any(|e| e.path == "a/b/c" && e.is_dir && e.size == 7)
    );
}

#[test]
fn folder_date_uses_latest_nested_file_and_unknown_times_stay_blank() {
    let mut files = vec![
        FileEntry {
            path: "folder".into(),
            is_dir: true,
            ..Default::default()
        },
        FileEntry {
            path: "folder/a.txt".into(),
            last_modified: "2026-01-15T01:02:03Z".into(),
            ..Default::default()
        },
        FileEntry {
            path: "folder/sub/b.txt".into(),
            last_modified: "2026-02-16T12:34:56Z".into(),
            ..Default::default()
        },
    ];
    tree(&mut files, "");
    let dirs: Vec<_> = files.iter().filter(|f| f.is_dir).collect();
    assert_eq!(dirs.len(), 2);
    assert!(
        dirs.iter()
            .all(|f| f.last_modified == "2026-02-16T12:34:56Z")
    );
    assert_eq!(local_time(""), "—");
    assert_eq!(local_time("1970-01-01T00:00:00Z"), "—");
    assert_eq!(local_time("1970-01-01T08:00:00Z"), "—");
    assert_eq!(local_time("2026-02-16T12:34:56Z").len(), 19);
}

#[test]
fn image_target_can_be_the_repository_root() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut c = Config::load(tmp.path())?;
    c.image_target = Some(Mount::default());
    c.settings.image_dir.clear();
    c.save(tmp.path())?;
    assert!(Config::load(tmp.path())?.settings.image_dir.is_empty());
    Ok(())
}

#[test]
fn fresh_configuration_persists_encrypted_values_and_separate_indexes() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let data = tmp.path().join("data");
    let mut c = Config::load(&data)?;
    assert_eq!(c.settings.segments, [1, 32, 64]);
    assert_eq!(c.settings.quality, 70);
    c.accounts.push(Account {
        id: "a".into(),
        label: "测试".into(),
        cipher: seal("fixture-token")?,
    });
    c.dav_password = seal("fixture-password")?;
    let public = Mount::parse("modelscope.cn/models/u/repo")?;
    let mut private = public.clone();
    private.account = "a".into();
    for m in [&public, &public, &private] {
        c.add_mount(m.clone());
    }
    c.save(&data)?;
    c.settings.down = 256;
    c.save(&data)?;
    let raw = fs::read_to_string(data.join("manager-rs.json"))?;
    assert!(!raw.contains("fixture-"));
    let loaded = Config::load(&data)?;
    assert_eq!(loaded.settings.down, 256);
    assert_eq!(loaded.mounts.len(), 2);
    assert_eq!(open_secret(&loaded.accounts[0].cipher)?, "fixture-token");
    assert_eq!(open_secret(&loaded.dav_password)?, "fixture-password");
    assert!(loaded.client("unknown").is_err());
    assert!(open_secret("u:invalid!").is_err());
    cache(
        &data,
        &private,
        Some(&[FileEntry {
            path: "private.bin".into(),
            ..Default::default()
        }]),
    )?;
    assert!(cache(&data, &public, None)?.is_empty());
    assert_eq!(cache(&data, &private, None)?[0].path, "private.bin");
    Ok(())
}

#[test]
fn gateway_only_reads_complete_snapshots_for_the_exact_mount_and_commit() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let data = tmp.path();
    let mut m = Mount::parse("modelscope.cn/datasets/u/repo")?;
    assert!(gateway_snapshot(data, &m, "v1").is_none());
    assert!(!data.join("index.sqlite3").exists());
    store_index(data, std::slice::from_ref(&m), &[], Some("v1"))?;
    assert_eq!(gateway_snapshot(data, &m, "v1"), Some(vec![]));
    m.account = "account".into();
    assert!(gateway_snapshot(data, &m, "v1").is_none());
    let files = vec![FileEntry {
        path: "a/x".into(),
        ..Default::default()
    }];
    store_index(data, std::slice::from_ref(&m), &files, Some("v2"))?;
    assert!(gateway_snapshot(data, &m, "v1").is_none());
    assert_eq!(gateway_snapshot(data, &m, "v2"), Some(files));
    m.root = "a".into();
    assert!(gateway_snapshot(data, &m, "v2").is_none());
    m.root.clear();
    let db = Connection::open(data.join("index.sqlite3"))?;
    db.execute("UPDATE file_heads SET count=2", [])?;
    assert!(gateway_snapshot(data, &m, "v2").is_none());
    db.execute("UPDATE files SET items=x'00'", [])?;
    assert!(gateway_snapshot(data, &m, "v2").is_none());
    Ok(())
}

#[test]
fn ini_import_export_preserves_settings_without_secrets() {
    let mut s = Settings::default();
    assert!(!s.rail_collapsed && !s.tree_collapsed);
    s.rail_collapsed = true;
    s.tree_collapsed = true;
    s.import_ini("\u{feff}[General]\r\ndownload_path=C:\\\\Example Dir\r\nfont_size=16\r\nlanguage=en_US\r\n[alist]\r\nusername=test\r\npassword=never-copy\r\nport=9876\r\n[image]\r\nauto_avif=true\r\navif_quality=75\r\n");
    assert!(s.english && s.avif);
    assert_eq!(s.download, Path::new(r"C:\Example Dir"));
    assert_eq!(s.dav_port, 9876);
    let text = s.export_ini();
    assert!(!text.contains("never-copy"));
    let mut loaded = Settings::default();
    loaded.import_ini(&text);
    assert!(loaded.rail_collapsed && loaded.tree_collapsed);
    assert_eq!(loaded.quality, 75);
    assert_eq!(loaded.size, 16);
    assert_eq!(loaded.dav_user, "test");
}

fn old_snapshot(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir.join("skin/night"))?;
    fs::write(
        dir.join("skin/night/skin.ini"),
        "skin_name=深空\ncolor_mode=dark\ncolor=#135ACE\n",
    )?;
    fs::write(
        dir.join("settings.ini"),
        "[skin]\nactive_folder=night\n[image]\ndestination=图床\n",
    )?;
    fs::write(
        dir.join("public_pools.json"),
        r#"{"version":1,"pools":[{"url":"https://modelscope.cn/datasets/user/set/files/sub"}]}"#,
    )?;
    let device = "68b855ae-3b69-44e9-b326-ac4fa9d9af48";
    fs::write(
        dir.join("device.id"),
        serde_json::to_vec(&serde_json::json!({"version":1,"protected_id":seal(device)?}))?,
    )?;
    let db = Connection::open(dir.join("manager.sqlite3"))?;
    db.execute_batch("
        CREATE TABLE accounts(account_id,label,token_cipher,token_device_id,enabled);
        CREATE TABLE repositories(account_id,repo_type,repo_id,visibility,updated_at);
        CREATE TABLE entries(account_id,repo_type,repo_id,path,size,sha256,is_dir);
        CREATE TABLE entry_tags(account_id,repo_type,repo_id,path,tag_name);
        CREATE TABLE backup_jobs(account_id,repo_type,repo_id,local_path,dest_dir,mode);
        CREATE TABLE account_web_sessions(account_id,session_cipher);
        INSERT INTO account_web_sessions VALUES('web','never-copy');
        INSERT INTO accounts VALUES('other','Other','p:other-device','other-device',1);
        INSERT INTO repositories VALUES('a','model','user/model','private','');
        INSERT INTO entries VALUES('a','model','user/model','weights.bin',123,'',0);
        INSERT INTO entries VALUES('__public__','dataset','user/set','sub/record.csv',43,'',0);
        INSERT INTO entry_tags VALUES('a','model','user/model','weights.bin','训练');
        INSERT INTO entry_tags VALUES('__public__','dataset','user/set','sub/record.csv','示范');
        INSERT INTO backup_jobs VALUES('a','model','user/model','test-folder','backup','incremental');
    ")?;
    db.execute(
        "INSERT INTO accounts VALUES('a','本机',?1,?2,1)",
        [&seal("fixture-saved-token")?, device],
    )?;
    db.execute(
        "INSERT INTO accounts VALUES('disabled','Disabled','p:disabled-token',?1,0)",
        [device],
    )?;
    Ok(())
}

#[test]
fn migration_is_read_only_idempotent_and_skips_foreign_accounts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let old = tmp.path().join("old/data");
    old_snapshot(&old)?;
    let before = fs::read(old.join("manager.sqlite3"))?;
    let data = tmp.path().join("new/data");
    let mut c = Config::load(&data)?;
    c.settings.dav_auto = true;
    c.import(old.parent().unwrap(), &data)?;
    c.import(&old, &data)?;
    assert!(c.import(&data, &data).is_err());
    assert_eq!(c.accounts.len(), 1);
    assert_eq!(open_secret(&c.accounts[0].cipher)?, "fixture-saved-token");
    assert_eq!(c.mounts.len(), 2);
    assert_eq!(c.backups.len(), 1);
    assert!(c.backups[0].incremental);
    assert_eq!(c.backups[0].minutes, 0);
    assert!(!c.settings.dav_auto);
    assert_eq!(c.settings.image_dir, "图床");
    assert_eq!(Skin::load(&data, &c.skin).accent, 0x135ACE);
    let m = c.mounts.iter().find(|m| !m.public()).unwrap();
    assert_eq!(cache(&data, m, None)?[0].size, 123);
    assert_eq!(c.tags[&format!("{}:weights.bin", m.key())].trim(), "训练");
    let public = c.mounts.iter().find(|m| m.public()).unwrap();
    assert_eq!(public.root, "sub");
    assert_eq!(c.tags[&format!("{}:sub/record.csv", public.key())], "示范");
    assert!(
        cache(&data, public, None)?
            .iter()
            .any(|f| f.path == "sub/record.csv")
    );
    c.save(&data)?;
    assert!(!fs::read_to_string(data.join("manager-rs.json"))?.contains("never-copy"));
    assert_eq!(fs::read(old.join("manager.sqlite3"))?, before);
    assert!(!old.join("manager-rs.json").exists());
    Ok(())
}

#[test]
fn default_skin_has_release_notes_without_background_and_respects_edits() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let data = temp.path();
    let config = Config::load(data)?;
    let mut skin = Skin::load(data, &config.skin);
    assert_eq!(skin.name, "默认皮肤");
    assert_eq!(
        skin.top,
        "ModelScope Manager - An Open Mind is the Best Way to Look at the World."
    );
    assert_eq!(
        skin.bottom,
        "上传速度：[US] | 下载速度：[DS] | [VER] | CPU占用：[CPU] | 内存占用：[RAM] | 全局上传：[AU] | 全局下载 [AD]"
    );
    assert!(skin.pictures.is_empty() && !skin.random);
    assert!((-1..=6).all(|page| skin.background(page, 0).is_none()));
    skin.top.clear();
    skin.bottom = "custom".into();
    skin.save()?;
    let saved = Skin::load(data, &config.skin);
    assert!(saved.top.is_empty());
    assert_eq!(saved.bottom, "custom");
    Ok(())
}

#[test]
fn old_current_skin_remains_available_alongside_the_default() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let data = temp.path();
    fs::create_dir_all(data.join("skin/current"))?;
    fs::write(
        data.join("skin/current/skin.ini"),
        "skin_name=旧主题\ntop_note=existing\n",
    )?;
    let config = Config::load(data)?;
    assert_eq!(config.skin, "current");
    assert_eq!(Skin::load(data, &config.skin).top, "existing");
    assert_eq!(
        crate::skin::choices(data),
        [
            ("default".into(), "默认皮肤".into()),
            ("current".into(), "旧主题".into())
        ]
    );
    Ok(())
}

#[test]
fn skin_maps_pages_limits_images_and_avoids_overwrite() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let source = tmp.path().join("night");
    fs::create_dir_all(&source)?;
    fs::write(
        source.join("skin.ini"),
        "skin_name=深空\ncolor_mode=dark\ncolor=auto\nauto_color_image=bg.png\nrandom_bg=0\nbg.png=-1#75,0#2,1#220#60,3\n../other.png=2#90\noversize.jpg=5\n",
    )?;
    image::RgbImage::from_pixel(4, 4, image::Rgb([255, 0, 0])).save(source.join("bg.png"))?;
    fs::File::create(source.join("oversize.jpg"))?.set_len(10 * 1024 * 1024 + 1)?;
    fs::write(source.join("other.exe"), b"ignored")?;
    let data = tmp.path().join("data");
    let folder = import_folder(&data, &source)?;
    assert_ne!(folder, import_folder(&data, &source)?);
    let mut skin = Skin::load(&data, &folder);
    assert_eq!(skin.name, "深空");
    assert_eq!(skin.mode, "dark");
    assert_eq!(skin.accent, 0xff0000);
    assert_eq!(skin.pictures.len(), 1);
    assert!(!skin.dir.join("other.exe").exists());
    assert!(!skin.dir.join("oversize.jpg").exists());
    for (page, expected) in [(-1, 75), (0, 20), (1, 180), (3, 100)] {
        assert_eq!(skin.background(page, 0).unwrap().brightness, expected);
    }
    assert_eq!(skin.background(1, 0).unwrap().visibility, 0.6);
    assert_eq!(skin.background(3, 0).unwrap().visibility, 0.0);
    assert!(skin.background(2, 0).is_none());
    skin.random = true;
    skin.save()?;
    assert_eq!(
        Skin::load(&data, &folder)
            .background(2, 0)
            .unwrap()
            .brightness,
        100
    );
    assert_eq!(Skin::load(&data, "../night").dir, data.join("skin/current"));
    Ok(())
}

#[test]
fn old_qsettings_json_and_midnight_schedule() {
    let mut s = Settings::default();
    s.import_ini(r#"[General]
external_players="[{\"name\":\"播放器\", \"path\":\"C:\\\\App\\\\player.exe\"}]"
[aria2]
small_limit_mb=2.0
large_limit_mb=120.0
small_segments=3
medium_segments=16
large_segments=40
[transfer]
speed_policy="{\"enabled\":true,\"upload_mib\":0.25,\"download_mib\":2,\"rules\":[{\"start\":\"23:15\",\"end\":\"06:45\",\"upload_mib\":1,\"download_mib\":3},{\"start\":\"00:00\",\"end\":\"00:30\",\"upload_mib\":0,\"download_mib\":0}]}"
"#);
    assert_eq!(s.player, Path::new(r"C:\App\player.exe"));
    assert_eq!(s.limits, [2, 120]);
    assert_eq!(s.segments, [3, 16, 40]);
    assert_eq!(s.limits_at(15), (0, 0));
    assert_eq!(s.limits_at(6 * 60 + 44), (3072, 1024));
    assert_eq!(s.limits_at(6 * 60 + 45), (2048, 256));
    assert_eq!(s.limits_at(23 * 60 + 15), (3072, 1024));
    assert_eq!(
        parse_schedule("8-24,2048,512"),
        Some((480, 1440, 2048, 512))
    );
    for invalid in [
        "24-1,0,0",
        "9:60-11,1,2",
        "11-11,1,2",
        "8-9,0,0,1",
        "8-9,0,-1",
    ] {
        assert_eq!(parse_schedule(invalid), None);
    }
    let mut copy = Settings::default();
    copy.import_ini(&s.export_ini());
    assert_eq!(copy.limits, s.limits);
    assert_eq!(copy.segments, s.segments);
    assert_eq!(copy.schedule, s.schedule);
}
