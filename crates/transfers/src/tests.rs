use super::*;
use sha2::{Digest, Sha256};
use std::time::Instant;
use tempfile::tempdir;
use tiny_http::{Response, Server};

fn queue(root: &Path) -> Result<Queue> {
    let exe = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../embedded-tools/aria2-next")
        .join(if cfg!(windows) {
            "aria2-next.exe"
        } else {
            "aria2-next"
        });
    Queue::open(root, exe, |_| Ok(Client::public()))
}

fn wait(q: &Queue, id: u64) -> Job {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let job = q.job(id).unwrap();
        if job.status.finished() {
            return job;
        }
        assert!(Instant::now() < deadline, "{job:?}");
        thread::sleep(Duration::from_millis(30));
    }
}

#[test]
fn controls_and_restart() -> Result<()> {
    let dir = tempdir()?;
    let q = queue(dir.path())?;
    let file = dir.path().join("ok.txt");
    fs::write(&file, b"abc")?;
    let mut job = Job::download(
        "",
        "dataset",
        "test/a",
        "ok.txt",
        &file,
        3,
        &format!("{:x}", Sha256::digest(b"abc")),
    );
    job.id = 99;
    job.status = Status::Running;
    save(&q.0.records.lock().unwrap().db, &job)?;
    drop(q);
    let q = queue(dir.path())?;
    assert_eq!(q.jobs()[0].status, Status::Paused);
    q.cancel(99)?;
    assert_eq!(q.job(99).unwrap().status, Status::Cancelled);
    q.resume(99)?;
    assert_eq!(wait(&q, 99).status, Status::Completed);
    drop(q);
    let q = queue(dir.path())?;
    assert_eq!(q.jobs()[0].completed, 3);
    q.remove(99)?;
    assert!(q.jobs().is_empty());
    Ok(())
}

#[test]
fn speed_and_thresholds() -> Result<()> {
    let dir = tempdir()?;
    let q = queue(dir.path())?;
    assert_eq!(q.segments(1024 * 1024), 1);
    assert_eq!(q.segments(1024 * 1024 + 1), 32);
    assert_eq!(q.segments(100 * 1024 * 1024), 64);
    q.set_segments(1, 8, 16)?;
    q.set_thresholds(2, 10)?;
    assert_eq!(q.segments(10 * 1024 * 1024), 16);
    assert!(q.set_segments(0, 8, 16).is_err());
    assert!(q.set_thresholds(10, 10).is_err());
    Ok(())
}

#[test]
fn backups_exclude_unchanged_files() -> Result<()> {
    let dir = tempdir()?;
    let q = queue(dir.path())?;
    let local = dir.path().join("photos");
    fs::create_dir_all(local.join("nested"))?;
    fs::write(local.join("nested/image.jpg"), b"abc")?;
    let ids = q.backup("account", "dataset", "test/a", "backup", &local, true)?;
    assert_eq!(ids.len(), 1);
    let job = wait(&q, ids[0]);
    assert!(job.remote.starts_with("backup/") && job.remote.ends_with("/nested/image.jpg"));
    // 本地测试无上传凭据，以成功记录模拟首次备份完成。
    assert_eq!(job.status, Status::Failed);
    q.0.records
        .lock()
        .unwrap()
        .jobs
        .get_mut(&job.id)
        .unwrap()
        .status = Status::Completed;
    assert!(
        q.backup("account", "dataset", "test/a", "backup", &local, true)?
            .is_empty()
    );
    fs::write(local.join("nested/image.jpg"), b"abcd")?;
    let changed = q.backup("account", "dataset", "test/a", "backup", &local, true)?;
    assert_eq!(changed.len(), 1);
    wait(&q, changed[0]);
    Ok(())
}

#[test]
fn image_cache_and_address() -> Result<()> {
    let dir = tempdir()?;
    let q = queue(dir.path())?;
    let path = dir.path().join("hello #.png");
    fs::write(&path, b"abc")?;
    let id = q.image("", "dataset", "user/photos", "images", &path, None)?;
    let job = wait(&q, id);
    assert!(job.is_image && job.local.is_file());
    assert!(
        job.direct_url()
            .starts_with("https://modelscope.cn/datasets/user/photos/resolve/master/images/")
    );
    assert!(job.direct_url().ends_with("hello%20%23.png"));
    assert!(
        job.clone()
            .with_revision("old-commit")
            .direct_url()
            .contains("/resolve/old-commit/images/")
    );
    Ok(())
}

#[test]
fn encrypted_http_imports() -> Result<()> {
    assert!(Job::import_url("", "model", "u/r", "a", "file:///tmp/foo").is_err());
    assert!(
        Job::import_url(
            "",
            "model",
            "u/r",
            "a",
            "https://user:password@localhost/file"
        )
        .is_err()
    );
    let raw = "https://localhost/file?private-marker";
    let job = Job::import_url("", "model", "u/r", "a", raw)?;
    let payload = serde_json::to_string(&job)?;
    assert!(!payload.contains("private-marker"));
    assert_eq!(task::protect_url(&job.import_source, true)?, raw.as_bytes());
    Ok(())
}

#[test]
fn aria_local_rpc() -> Result<()> {
    let dir = tempdir()?;
    let q = queue(dir.path())?;
    let server = Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}/file.txt", server.server_addr());
    let output = dir.path().join("中文 文件.txt");
    let mut job = Job::download("", "model", "test/a", "file.txt", &output, 3, "");
    job.status = Status::Running;
    q.0.records.lock().unwrap().jobs.insert(job.id, job.clone());
    thread::spawn(move || {
        while let Ok(Some(req)) = server.recv_timeout(Duration::from_secs(5)) {
            let _ = req.respond(Response::from_string("abc"));
        }
    });
    q.set_limits(1024 * 1024, 0);
    let aria = aria::Aria::get(&q)?;
    aria.download(&q, &job, &url, vec![], &output)?;
    assert_eq!(fs::read(&output)?, b"abc");
    assert_eq!(q.job(job.id).unwrap().completed, 3);
    Ok(())
}

#[test]
fn legacy_import_is_paused_and_idempotent() -> Result<()> {
    use serde_json::json;
    let legacy = tempdir()?;
    let old = legacy.path();
    let db = Connection::open(old.join("manager.sqlite3"))?;
    db.execute_batch("CREATE TABLE transfer_history (transfer_id,direction,source,destination,success,message,started_at,completed_at,account_id,repo_type,repo_id);
        INSERT INTO transfer_history VALUES ('h1','download','file.txt','C:\\temp\\file.txt',1,'',10,13,'__public__','dataset','owner/repo');
        CREATE TABLE image_records (image_id,account_id,repo_type,repo_id,remote_path,cache_path,size,created_at);
        INSERT INTO image_records VALUES ('i1','token','model','test/a','photos/copy.png','copy.png',3,12);")?;
    fs::create_dir(old.join("image_cache"))?;
    fs::write(old.join("image_cache/copy.png"), b"abc")?;
    let upload = old.join("上传");
    fs::create_dir(&upload)?;
    fs::write(upload.join("file.txt"), b"foo")?;
    fs::write(upload.join("done.txt"), b"bar")?;
    let uploads =
        json!([{"path":upload,"target":"dir","completed_files":[upload.join("done.txt")]}]);
    let downloads = json!([{"repo_id":"owner/test","repo_type":"dataset","local_path":old.join("file.bin"),"remote_path":"file.bin","size":100,"conflict_mode":"skip","account_id":"__public__","url":"https://example.org/?secret=private"}]);
    let ini = format!(
        "[transfer]\npending_downloads={}\npending_uploads={}",
        serde_json::to_string(&downloads.to_string())?,
        serde_json::to_string(&uploads.to_string())?
    );
    fs::write(old.join("settings.ini"), &ini)?;
    let root = tempdir()?;
    let q = queue(root.path())?;
    assert_eq!(q.import_legacy(old)?, 4);
    assert_eq!(q.import_legacy(old)?, 0);
    assert_eq!(
        q.jobs()
            .iter()
            .filter(|j| j.status == Status::Paused)
            .count(),
        2
    );
    let jobs = q.jobs();
    let up = jobs.iter().find(|j| j.repo_id.is_empty()).unwrap();
    assert_eq!(up.remote, "dir/上传/file.txt");
    assert!(q.resume(up.id).is_err());
    q.bind_upload(
        up.id,
        "account",
        &modelscope_client::Repo::new("test/a", "model"),
    )?;
    assert_eq!(q.job(up.id).unwrap().repo_id, "test/a");
    let down = jobs.iter().find(|j| j.remote == "file.bin").unwrap();
    assert!(down.account.is_empty() && down.conflict == Conflict::Skip);
    assert!(!serde_json::to_string(&jobs)?.contains("secret=private"));
    let pic = jobs.iter().find(|j| j.is_image).unwrap();
    assert_eq!(fs::read(&pic.local)?, b"abc");
    assert!(pic.local.starts_with(root.path()));
    assert_eq!(ini, fs::read_to_string(old.join("settings.ini"))?);
    Ok(())
}

#[test]
fn real_aria_pause_resume_and_sha_mismatch() -> Result<()> {
    let root = tempdir()?;
    let q = queue(root.path())?;
    let http = Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}/plain.bin", http.server_addr());
    let size = 2 * 1024 * 1024;
    thread::spawn(move || {
        while let Ok(Some(req)) = http.recv_timeout(Duration::from_secs(6)) {
            let _ = req.respond(Response::from_data(vec![123u8; size]));
        }
    });
    q.set_limits(128 * 1024, 0);
    let mut job = Job::import_url("", "dataset", "test/repo", "test.bin", &url)?;
    job.sha256 = format!("{:x}", Sha256::digest([1u8]));
    let id = q.enqueue(job)?;
    let start = Instant::now();
    loop {
        let j = q.job(id).unwrap();
        assert!(!j.status.finished(), "{j:?}");
        if j.completed > 0 {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(6));
        thread::sleep(Duration::from_millis(50));
    }
    q.pause(id)?;
    let done = q.job(id).unwrap().completed;
    let at_pause = q.job(id).unwrap().elapsed_ms().unwrap();
    thread::sleep(Duration::from_millis(600));
    assert_eq!(q.job(id).unwrap().completed, done);
    assert_eq!(q.job(id).unwrap().elapsed_ms(), Some(at_pause));
    q.set_limits(0, 0);
    q.resume(id)?;
    let failed = wait(&q, id);
    assert!(failed.error.contains("SHA-256"), "{}", failed.error);
    let stats = failed.stats.unwrap();
    assert_eq!(stats.download_limit, 128 * 1024);
    assert_eq!(stats.transferred, size as u64);
    assert!(failed.average_speed().is_some());
    assert!(!failed.local.exists());
    Ok(())
}

#[test]
#[ignore = "手动联网验证公开模型，测试不会访问账户或写入云端"]
fn public_model_download() -> Result<()> {
    let dir = tempdir()?;
    let q = queue(dir.path())?;
    let output = dir.path().join("README.md");
    let repo = modelscope_client::Repo::new("Qwen/Qwen3-0.6B", "model");
    let file = Client::public()
        .list_files(&repo)?
        .into_iter()
        .find(|j| j.path == "README.md")
        .context("没有 README.md")?;
    let id = q.download_tree(
        "",
        &repo,
        &[file],
        "README.md",
        dir.path(),
        Conflict::Resume,
    )?[0];
    let start = Instant::now();
    while !q.job(id).unwrap().status.finished() && start.elapsed() < Duration::from_secs(90) {
        thread::sleep(Duration::from_millis(100));
    }
    let job = q.job(id).unwrap();
    assert_eq!(job.status, Status::Completed, "{job:?}");
    assert!(fs::read_to_string(output)?.contains("Qwen"));
    Ok(())
}

#[test]
fn aria_does_not_forward_account_headers_across_origins() -> Result<()> {
    use std::sync::mpsc;
    use tiny_http::Header;
    let root = tempdir()?;
    let q = queue(root.path())?;
    let origin = Server::http("127.0.0.1:0").unwrap();
    let store = Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}/repo", origin.server_addr());
    let dest = format!("http://{}/file", store.server_addr());
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        while let Ok(Some(req)) = origin.recv_timeout(Duration::from_secs(5)) {
            let header = Header::from_bytes("Location", dest.as_str()).unwrap();
            let _ = req.respond(Response::empty(302).with_header(header));
        }
    });
    thread::spawn(move || {
        while let Ok(Some(req)) = store.recv_timeout(Duration::from_secs(5)) {
            let _ = tx.send(
                req.headers()
                    .iter()
                    .any(|header| header.value.as_str().contains("account-marker")),
            );
            let _ = req.respond(Response::from_string("abc"));
        }
    });
    let output = root.path().join("result.txt");
    let mut j = Job::download("", "dataset", "user/repo", "file.txt", &output, 3, "");
    j.status = Status::Running;
    q.0.records.lock().unwrap().jobs.insert(j.id, j.clone());
    let headers = vec![
        ("Authorization".into(), "Bearer account-marker".into()),
        ("Cookie".into(), "m_session_id=account-marker".into()),
    ];
    aria::Aria::get(&q)?.download(&q, &j, &url, headers, &output)?;
    assert!(!rx.recv_timeout(Duration::from_secs(2))?);
    drop(q);
    for entry in walkdir::WalkDir::new(root.path().join("aria2_state")) {
        let entry = entry?;
        if entry.file_type().is_file() {
            let bytes = fs::read(entry.path())?;
            assert!(
                !bytes
                    .windows(b"account-marker".len())
                    .any(|w| w == b"account-marker")
            );
        }
    }
    Ok(())
}

#[test]
fn reads_finished_typora_records_without_starting_external_jobs() -> Result<()> {
    let dir = tempdir()?;
    let q = queue(dir.path())?;
    let cli = queue(dir.path())?;
    let mut image = Job::upload("id", "dataset", "test/images", "image.png", "cache.png");
    image.is_image = true;
    image.id = 1;
    image.status = Status::Running;
    save(&cli.0.records.lock().unwrap().db, &image)?;
    assert!(q.jobs().is_empty());
    image.status = Status::Completed;
    save(&cli.0.records.lock().unwrap().db, &image)?;
    assert_eq!(q.jobs()[0].status, Status::Completed);
    Ok(())
}

#[test]
fn retry_keeps_original_record_and_starts_new_attempt() -> Result<()> {
    let root = tempdir()?;
    let path = root.path().join("sample.txt");
    fs::write(&path, b"abc")?;
    let failures = AtomicU64::new(0);
    let q = Queue::open(root.path(), "unused.exe", move |_| {
        if failures.fetch_add(1, Ordering::Relaxed) == 0 {
            bail!("offline");
        }
        Ok(Client::public())
    })?;
    q.set_segments(2, 4, 8)?;
    q.set_limits(1234, 5678);
    let first = q.enqueue(Job::download(
        "",
        "model",
        "test/repo",
        "sample.txt",
        path,
        3,
        &format!("{:x}", Sha256::digest(b"abc")),
    ))?;
    let failed = wait(&q, first);
    assert_eq!(failed.status, Status::Failed);
    assert_eq!(failed.error, "offline");
    let previous = serde_json::to_value(&failed)?;
    let stats = failed.stats.unwrap();
    assert_eq!(
        (stats.segments, stats.download_limit, stats.upload_limit),
        (2, 1234, 5678)
    );
    q.set_segments(1, 3, 6)?;
    q.set_limits(0, 0);
    let retry = q.retry(first)?;
    assert_ne!(first, retry);
    let completed = wait(&q, retry);
    assert_eq!(completed.status, Status::Completed);
    assert_eq!(completed.stats.unwrap().segments, 1);
    assert_eq!(completed.stats.unwrap().transferred, 0);
    assert!(q.retry(retry).is_err());
    drop(q);
    let reopened = queue(root.path())?;
    assert_eq!(reopened.jobs().len(), 2);
    assert_eq!(
        serde_json::to_value(reopened.job(first).unwrap())?,
        previous
    );
    Ok(())
}

#[test]
fn same_name_uploads_are_independent_after_success() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("name.txt");
    fs::write(&path, b"old")?;
    let q = Queue::open(dir.path(), "unused.exe", |_| bail!("offline"))?;
    let mut old = Job::upload("test", "model", "test/repo", "name.txt", &path);
    old.id = 77;
    old.status = Status::Completed;
    old.completed = old.total;
    save(&q.0.records.lock().unwrap().db, &old)?;
    drop(q);
    fs::write(&path, b"new data")?;
    let q = Queue::open(dir.path(), "unused.exe", |_| {
        bail!("new attempt reached provider")
    })?;
    let next = q.enqueue(Job::upload("test", "model", "test/repo", "name.txt", &path))?;
    assert_ne!(next, old.id);
    let new = wait(&q, next);
    assert_eq!(new.error, "new attempt reached provider");
    assert_eq!((new.total, new.completed), (8, 0));
    assert_eq!(q.job(old.id).unwrap().completed, 3);
    assert_eq!(q.job(old.id).unwrap().status, Status::Completed);
    Ok(())
}

#[test]
fn saved_speed_excludes_verification_and_paused_time() -> Result<()> {
    let dir = tempdir()?;
    let q = queue(dir.path())?;
    let mut job = Job::download("", "model", "test/repo", "file", "file", 800, "");
    job.id = 10;
    job.status = Status::Running;
    job.stats = Some(RunStats {
        elapsed_ms: 2000,
        ..Default::default()
    });
    q.0.records.lock().unwrap().jobs.insert(job.id, job);
    q.progress(10, Phase::Download, 500, 800, 800);
    q.progress(10, Phase::Download, 0, 800, 0);
    q.progress(10, Phase::Download, 800, 800, 600);
    q.progress(10, Phase::Verify, 0, 800, 0);
    q.progress(10, Phase::Verify, 800, 800, 0);
    q.pause(10)?;
    let paused = q.job(10).unwrap();
    assert_eq!(paused.elapsed_ms(), Some(2000));
    q.cancel(10)?;
    drop(q);
    let reloaded = queue(dir.path())?.job(10).unwrap();
    assert_eq!(reloaded.stats.unwrap().peak_speed, 800);
    assert_eq!(reloaded.stats.unwrap().transferred, 800);
    assert_eq!(reloaded.average_speed(), Some(400));
    let mut old = serde_json::to_value(&reloaded)?;
    old.as_object_mut().unwrap().remove("stats");
    let old: Job = serde_json::from_value(old)?;
    assert!(old.stats.is_none());
    assert_eq!(old.average_speed(), None);
    Ok(())
}

#[test]
fn comparison_duplex_and_followup() -> Result<()> {
    let dir = tempdir()?;
    let q = queue(dir.path())?;
    q.set_comparison_runner(|dir, _, mut meter| {
        while !dir.join("go").exists() {
            meter.advance(1024)?;
            thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    });
    let mut down = Job::download(
        "",
        "dataset",
        "test/a",
        "a",
        dir.path().join("a"),
        1000000,
        "",
    );
    down.comparison = Some("test".into());
    let mut up = down.clone();
    up.direction = Direction::Upload;
    up.local = dir.path().join("b");
    let ids = q.enqueue_many(vec![up.clone(), down])?;
    let next = q.enqueue(up)?;
    let start = Instant::now();
    while ids.iter().any(|&id| q.job(id).unwrap().speed == 0) {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(q.job(next).unwrap().status, Status::Queued);
    assert!(q.take_comparison_bytes().iter().all(|&n| n > 0));
    q.pause(ids[0])?;
    assert_eq!(q.job(ids[0]).unwrap().speed, 0);
    q.resume(ids[0])?;
    fs::write(dir.path().join("go"), "")?;
    for id in ids.into_iter().chain([next]) {
        assert_eq!(wait(&q, id).status, Status::Completed);
        assert_eq!(q.job(id).unwrap().speed, 0);
    }
    Ok(())
}

#[test]
fn folder_history_survives_restart() -> Result<()> {
    let dir = tempdir()?;
    let q = queue(dir.path())?;
    let mut job = Job::upload(
        "account",
        "dataset",
        "test/r",
        "a/b/c",
        dir.path().join("c"),
    );
    job.folder = Some(("batch".into(), "a/b".into()));
    job.total = 42;
    q.record_uploads(vec![job])?;
    drop(q);
    let q = queue(dir.path())?;
    let j = &q.jobs()[0];
    assert_eq!(j.folder.as_ref().unwrap().1, "a/b");
    assert_eq!(j.status, Status::Completed);
    assert_eq!(j.completed, 42);
    Ok(())
}

#[test]
fn folder_download_remembers_selection_root() -> Result<()> {
    let dir = tempdir()?;
    let q = queue(dir.path())?;
    let repo = modelscope_client::Repo::new("test/r", "dataset");
    let entry = modelscope_client::FileEntry {
        path: "outer/a/b/file".into(),
        size: 1,
        ..Default::default()
    };
    let dest = dir.path().join("a/b");
    fs::create_dir_all(&dest)?;
    fs::write(dest.join("file"), "a")?;
    let get = |selected: &str| -> Result<Job> {
        let id = q.download_tree(
            "",
            &repo,
            std::slice::from_ref(&entry),
            selected,
            dir.path(),
            Conflict::Skip,
        )?[0];
        Ok(wait(&q, id))
    };
    let folder = get("outer/a")?;
    assert_eq!(folder.folder.as_ref().unwrap().1, "a/b");
    fs::write(dir.path().join("file"), "a")?;
    assert!(get(&entry.path)?.folder.is_none());
    Ok(())
}
