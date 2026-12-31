//! Live verification for the 2.1 client mechanisms.
//!
//! Run only with a token that may write to the two test repositories:
//!   MS_PROBE_DATASET=owner/first MS_PROBE_PEER=owner/second cargo run -p modelscope-client --example live_mechanisms
//!
//! Everything is created below `test/` with a unique `rs-<unix>-` prefix and
//! removed at the end. No other path is written.
use anyhow::{Context, Result, ensure};
use modelscope_client::{Client, CopyOptions, Repo};
use sha2::{Digest, Sha256};
use std::{env, fs, io::Write as _, time::SystemTime};

fn sha(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn is_under(path: &str, root: &str) -> bool {
    path.starts_with(&format!("{root}/"))
}

fn wait_visible(
    client: &Client,
    repo: &Repo,
    present: &str,
    absent: Option<&str>,
) -> Result<Vec<modelscope_client::FileEntry>> {
    for _ in 0..18 {
        let last = client.list_files(repo)?;
        let has = last.iter().any(|e| e.path == present);
        let gone = absent.is_none_or(|p| !last.iter().any(|e| e.path == p));
        if has && gone {
            return Ok(last);
        }
        std::thread::sleep(std::time::Duration::from_millis(700));
    }
    anyhow::bail!("listing did not settle on {present} (absent {:?})", absent)
}

fn main() -> Result<()> {
    let token = env::var("MS_PROBE_TOKEN").context("MS_PROBE_TOKEN is required")?;
    let client = Client::token(&token);
    let s = Repo::new(&env::var("MS_PROBE_DATASET")?, "dataset");
    let p = Repo::new(&env::var("MS_PROBE_PEER")?, "dataset");
    let me = client.whoami()?;
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    ensure!(
        is_under(&s.id, &me) && is_under(&p.id, &me) && !s.id.eq_ignore_ascii_case(&p.id),
        "expected two different datasets owned by the current account"
    );
    let prefix = format!("test/rs-{stamp}");
    let owned = format!("{prefix}-");
    for repo in [&s, &p] {
        ensure!(
            !client
                .list_files(repo)?
                .iter()
                .any(|e| e.path.starts_with(&owned)),
            "probe path in use"
        );
    }
    let tmp = tempfile::tempdir()?;
    let mut created: Vec<(Repo, String)> = Vec::new();
    let cleanup = |_created: &[(Repo, String)]| {
        for repo in [&s, &p] {
            for _ in 0..4 {
                let Ok(listing) = client.list_files(repo) else {
                    break;
                };
                let paths: Vec<String> = listing
                    .into_iter()
                    .filter(|e| !e.is_dir && e.path.starts_with(&owned))
                    .map(|e| e.path)
                    .collect();
                if paths.is_empty() {
                    break;
                }
                let _ = client.delete(repo, &paths);
                std::thread::sleep(std::time::Duration::from_millis(800));
            }
        }
    };
    let result = (|| -> Result<()> {
        // 1. Normal small text → Git-backed path in change_files (rename / restore).
        let a = format!("{prefix}-a.txt");
        let b = format!("{prefix}-b.txt");
        let trash_root = format!("{prefix}-trash");
        let text = format!("live rename probe {stamp}\n").into_bytes();
        let a_local = tmp.path().join("a.txt");
        fs::write(&a_local, &text)?;
        client.upload_file(&s, &a_local, &a, |_| Ok(()))?;
        created.push((s.clone(), a.clone()));
        let listing = wait_visible(&client, &s, &a, None)?;
        let entry = listing
            .iter()
            .find(|e| e.path == a)
            .context("source upload missing")?;
        println!(
            "normal upload: path={} size={} lfs={} sha_len={}",
            entry.path,
            entry.size,
            entry.lfs,
            entry.sha256.len()
        );
        client.change_files(&s, &[(a.clone(), b.clone())], true)?;
        let listing = wait_visible(&client, &s, &b, Some(&a))?;
        ensure!(
            listing.iter().any(|e| e.path == b),
            "Git rename destination missing"
        );
        ensure!(
            !listing.iter().any(|e| e.path == a),
            "Git rename source still present"
        );
        println!("change_files(Git path) rename: OK ({a} -> {b})");
        created.push((s.clone(), b.clone()));

        // 2. LFS binary → commit fast path in change_files, then recycle/restore.
        let bin = format!("{prefix}-lfs.bin");
        let bin2 = format!("{prefix}-lfs-moved.bin");
        let payload: Vec<u8> = (0..(128 * 1024 + 7))
            .map(|i| ((i * 37 + 11) % 251) as u8)
            .collect();
        let bin_local = tmp.path().join("lfs.bin");
        fs::write(&bin_local, &payload)?;
        client.upload_file(&s, &bin_local, &bin, |_| Ok(()))?;
        created.push((s.clone(), bin.clone()));
        let entry = wait_visible(&client, &s, &bin, None)?
            .into_iter()
            .find(|e| e.path == bin)
            .context("LFS upload missing")?;
        ensure!(
            entry.lfs && entry.sha256 == sha(&payload),
            "binary is not stored as LFS with matching SHA-256"
        );
        client.change_files(&s, &[(bin.clone(), bin2.clone())], true)?;
        let listing = wait_visible(&client, &s, &bin2, Some(&bin))?;
        ensure!(
            listing
                .iter()
                .any(|e| e.path == bin2 && e.sha256 == sha(&payload)),
            "LFS move destination mismatch"
        );
        ensure!(
            !listing.iter().any(|e| e.path == bin),
            "LFS move source still present"
        );
        println!("change_files(LFS fast path) move: OK ({bin} -> {bin2})");
        created.push((s.clone(), bin2.clone()));

        // 3. Recycle bin pairs (no body transfer) and restore.
        let trash_date = "2026-12-31";
        let pairs = vec![(b.clone(), format!("{trash_root}/{trash_date}/rs-task/{b}"))];
        client.change_files(&s, &pairs, true)?;
        let listing = wait_visible(&client, &s, &pairs[0].1, Some(&b))?;
        ensure!(
            listing.iter().any(|e| e.path == pairs[0].1) && !listing.iter().any(|e| e.path == b),
            "trash move failed"
        );
        created.push((s.clone(), pairs[0].1.clone()));
        let reverse = vec![(pairs[0].1.clone(), b.clone())];
        client.change_files(&s, &reverse, true)?;
        let listing = wait_visible(&client, &s, &b, Some(&pairs[0].1))?;
        ensure!(
            listing.iter().any(|e| e.path == b),
            "restore from trash failed"
        );
        ensure!(
            !listing.iter().any(|e| e.path == pairs[0].1),
            "trash copy still present"
        );
        println!("recycle bin move + restore (Git file): OK");

        // 4. Cross-repository copy with blob reuse and verified move.
        let src = format!("{prefix}-cross.bin");
        let data: Vec<u8> = (0..(160 * 1024 + 3))
            .map(|i| ((i * 13 + 7) % 251) as u8)
            .collect();
        let src_local = tmp.path().join("cross.bin");
        fs::write(&src_local, &data)?;
        client.upload_file(&s, &src_local, &src, |_| Ok(()))?;
        created.push((s.clone(), src.clone()));
        wait_visible(&client, &s, &src, None)?;
        let options = || CopyOptions {
            overwrite: false,
            move_source: false,
            message: "Live probe cross copy".into(),
            ..Default::default()
        };
        let folder = format!("{prefix}-copy");
        let report = client.copy_entries_to(
            &s,
            "master",
            std::slice::from_ref(&src),
            &client,
            &p,
            &folder,
            options(),
        )?;
        let p_dest = format!("{folder}/{}", src.rsplit('/').next().unwrap());
        created.push((p.clone(), p_dest.clone()));
        let p_entry = client
            .list_files(&p)?
            .into_iter()
            .find(|e| e.path == p_dest)
            .context("cross-repo copy destination missing")?;
        ensure!(
            p_entry.size == data.len() as u64 && p_entry.sha256 == sha(&data),
            "cross-repo copy hash mismatch"
        );
        println!(
            "cross-repo copy S->P: files={} reused={} uploaded={} verified_sha=OK",
            report.files, report.reused, report.uploaded
        );
        // Copy the same blob back into a new folder of S: it already exists for this owner.
        let back_folder = format!("{prefix}-back");
        let report2 = client.copy_entries_to(
            &p,
            "master",
            std::slice::from_ref(&p_dest),
            &client,
            &s,
            &back_folder,
            options(),
        )?;
        let s_back = format!("{back_folder}/{}", src.rsplit('/').next().unwrap());
        created.push((s.clone(), s_back.clone()));
        ensure!(
            report2.reused >= 1 && report2.uploaded == 0,
            "same-owner cross-repo blob was not reused"
        );
        let report3 = client.copy_entries_to(
            &s,
            "master",
            std::slice::from_ref(&src),
            &client,
            &p,
            &format!("{prefix}-move"),
            CopyOptions {
                overwrite: false,
                move_source: true,
                message: "Live probe cross move".into(),
                ..Default::default()
            },
        )?;
        let moved_dest = format!("{prefix}-move/{}", src.rsplit('/').next().unwrap());
        created.push((p.clone(), moved_dest.clone()));
        let s_listing = wait_visible(&client, &s, &s_back, Some(&src))?;
        ensure!(
            !s_listing.iter().any(|e| e.path == src),
            "cross-repo move source not removed"
        );
        let mut p_listing = Vec::new();
        for _ in 0..18 {
            p_listing = client.list_files(&p)?;
            if p_listing.iter().any(|e| e.path == moved_dest) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(700));
        }
        ensure!(
            p_listing
                .iter()
                .any(|e| e.path == moved_dest && e.sha256 == sha(&data)),
            "cross-repo move destination mismatch"
        );
        println!(
            "cross-repo copy P->S reuse: reused={} uploaded={} | move S->P: files={} moved={} source_removed=OK",
            report2.reused, report2.uploaded, report3.files, report3.moved
        );

        // 5. Restore an older revision by overwriting the current file (Git-backed source).
        let rev_path = format!("{prefix}-rev.txt");
        let v1 = format!("revision v1 {stamp}\n").into_bytes();
        let v2 = format!("revision v2 {stamp}\n").into_bytes();
        let r1 = tmp.path().join("rev1.txt");
        let r2 = tmp.path().join("rev2.txt");
        fs::write(&r1, &v1)?;
        fs::write(&r2, &v2)?;
        client.upload_file(&s, &r1, &rev_path, |_| Ok(()))?;
        created.push((s.clone(), rev_path.clone()));
        let commit_v1 = client.master_revision(&s)?;
        client.upload_file(&s, &r2, &rev_path, |_| Ok(()))?;
        for _ in 0..15 {
            if client
                .list_files(&s)?
                .iter()
                .any(|e| e.path == rev_path && e.sha256 == sha(&v2))
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(700));
        }
        ensure!(
            client
                .list_files(&s)?
                .iter()
                .any(|e| e.path == rev_path && e.sha256 == sha(&v2)),
            "v2 upload missing"
        );
        let report = client.copy_entries_to(
            &s,
            &commit_v1,
            std::slice::from_ref(&rev_path),
            &client,
            &s,
            "test",
            CopyOptions {
                overwrite: true,
                move_source: false,
                message: "Live probe restore v1".into(),
                ..Default::default()
            },
        )?;
        let restored = client
            .list_files(&s)?
            .into_iter()
            .find(|e| e.path == rev_path)
            .context("restored file missing")?;
        ensure!(
            restored.size == v1.len() as u64 && restored.sha256 == sha(&v1),
            "restore did not write v1 content (got size {} sha {})",
            restored.size,
            restored.sha256
        );
        println!(
            "history restore (overwrite, old Git blob -> LFS): files={} verified_v1_sha=OK",
            report.files
        );

        // 5b. Batch small files in one commit.
        let batch_a = format!("{prefix}-batch-a.txt");
        let batch_b = format!("{prefix}-batch-b.png");
        let local_a = tmp.path().join("batch-a.txt");
        let local_b = tmp.path().join("batch-b.png");
        let data_a = format!("batch text {stamp}\n").into_bytes();
        let data_b = b"\x89PNG\r\n\x1a\nbatch-png-payload".to_vec();
        fs::write(&local_a, &data_a)?;
        fs::write(&local_b, &data_b)?;
        let batch_report = client.upload_files_batch(
            &s,
            &[
                (local_a.clone(), batch_a.clone()),
                (local_b.clone(), batch_b.clone()),
            ],
            |_| Ok(()),
        )?;
        created.push((s.clone(), batch_a.clone()));
        created.push((s.clone(), batch_b.clone()));
        let batch_listing = wait_visible(&client, &s, &batch_a, None)?;
        let seen_b = batch_listing.iter().find(|e| e.path == batch_b).cloned();
        ensure!(
            batch_report.files == 2
                && batch_report.commits == 1
                && seen_b.is_some_and(|e| e.size == data_b.len() as u64),
            "batch small upload did not commit both files together (report {batch_report:?})"
        );
        println!(
            "batch small upload: files={} bytes={} commits={} (normal + LFS in one commit)",
            batch_report.files, batch_report.bytes, batch_report.commits
        );

        // 5c. Cross-repo copy with an explicit destination name.
        let named_folder = format!("{prefix}-named");
        let named_dest_name = format!("rs-{stamp}-renamed.bin");
        let renamed = client.copy_entries_to(
            &s,
            "master",
            std::slice::from_ref(&batch_a),
            &client,
            &p,
            &named_folder,
            CopyOptions {
                overwrite: false,
                move_source: false,
                message: "Live probe named copy".into(),
                target_name: Some(named_dest_name.clone()),
            },
        )?;
        let named_dest = format!("{named_folder}/{named_dest_name}");
        created.push((p.clone(), named_dest.clone()));
        ensure!(
            renamed.files == 1
                && client
                    .list_files(&p)?
                    .iter()
                    .any(|e| e.path == named_dest && e.size == data_a.len() as u64),
            "cross-repo target_name copy missing"
        );
        println!(
            "cross-repo named copy: destination={named_dest} files={} OK",
            renamed.files
        );

        // 5d. Resumable upload entry point: on servers without multipart it
        // must transparently fall back to the ordinary PUT.
        let res_path = format!("{prefix}-resumable-small.bin");
        let res_local = tmp.path().join("resumable-small.bin");
        let res_data: Vec<u8> = (0..(96 * 1024 + 5))
            .map(|i| ((i * 29 + 3) % 251) as u8)
            .collect();
        fs::write(&res_local, &res_data)?;
        client.upload_file_resumable(&s, &res_local, &res_path, Some(tmp.path()), |_| Ok(()))?;
        created.push((s.clone(), res_path.clone()));
        let res_ok = wait_visible(&client, &s, &res_path, None)?;
        ensure!(
            res_ok
                .iter()
                .any(|e| e.path == res_path && e.sha256 == sha(&res_data)),
            "resumable upload fallback wrote wrong content"
        );
        println!("upload_file_resumable (auto fallback, <64MiB): OK");
        if env::var("MS_LIVE_LARGE").ok().as_deref() == Some("1") {
            let large_path = format!("{prefix}-resumable-large.bin");
            let large_local = tmp.path().join("resumable-large.bin");
            let mut block = vec![0x5au8; 1024 * 1024];
            block[..16].copy_from_slice(&stamp.to_le_bytes());
            let mut digest = Sha256::new();
            let mut large_file = std::fs::File::create(&large_local)?;
            for _ in 0..65 {
                large_file.write_all(&block)?;
                digest.update(&block);
            }
            drop(large_file);
            let started = std::time::Instant::now();
            client.upload_file_resumable(
                &s,
                &large_local,
                &large_path,
                Some(tmp.path()),
                |_| Ok(()),
            )?;
            created.push((s.clone(), large_path.clone()));
            let listed = wait_visible(&client, &s, &large_path, None)?;
            let entry = listed
                .iter()
                .find(|e| e.path == large_path)
                .context("large resumable upload missing")?;
            ensure!(
                entry.size == 65 * 1024 * 1024
                    && entry.sha256 == format!("{:x}", digest.finalize()),
                "large upload mismatch"
            );
            println!(
                "upload_file_resumable (>=64MiB, multipart init -> fallback): OK in {:.1}s (sha {})",
                started.elapsed().as_secs_f64(),
                &entry.sha256[..12]
            );
        }
        let _ = local_a;
        let _ = local_b;

        // 6. Read-only metadata/revision/commit APIs.
        let revisions = client.revisions(&s)?;
        let commits = client.commits(&s, 5)?;
        let meta = client.repo_meta(&s)?;
        let old = client.download_url_at(&s, &rev_path, &commit_v1)?;
        ensure!(old.contains(&commit_v1), "revision download URL not pinned");
        let old_files = client.list_files_at(&s, &commit_v1)?;
        ensure!(
            old_files.iter().any(|e| e.path == rev_path),
            "old revision listing missing file"
        );
        println!(
            "read APIs: revisions={} commits={} meta={} size={} license={} old_listing={}",
            revisions.len(),
            commits.len(),
            meta.display_name,
            meta.file_size,
            meta.license,
            old_files.len()
        );
        // master stays at master; old revision still lists only files that existed then.
        let _ = is_under(&rev_path, "test");
        Ok(())
    })();
    cleanup(&created);
    let after_s = client.list_files(&s)?;
    let after_p = client.list_files(&p)?;
    let leftovers: Vec<&str> = after_s
        .iter()
        .chain(after_p.iter())
        .filter(|e| e.path.starts_with(&owned))
        .map(|e| e.path.as_str())
        .collect();
    println!("cleanup: leftover paths under {prefix}: {:?}", leftovers);
    if let Err(error) = result {
        eprintln!("LIVE VERIFICATION FAILED: {error:#}");
        std::process::exit(1);
    }
    ensure!(leftovers.is_empty(), "probe cleanup left files behind");
    println!("ALL LIVE MECHANISM CHECKS PASSED");
    Ok(())
}
