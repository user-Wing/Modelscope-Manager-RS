//! Live archive listing + extraction probe. Uploads only to
//! `test/archive-probe-*` in MS_PROBE_DATASET, extracts to a temp folder,
//! verifies contents and removes the probes afterwards.
//!
//!   MS_PROBE_DATASET=owner/dataset MS_ARCHIVE_TAR=... MS_ARCHIVE_ZIP=... \
//!   MS_APP_DIR=/path/to/ModelScope-Manager \
//!   cargo run -p manager-integrations --example archive_probe
use anyhow::{Context, Result, ensure};
use manager_integrations::{archive_entries, extract_archive_members};
use modelscope_client::{Client, Repo};
use std::{env, fs, time::SystemTime};

fn main() -> Result<()> {
    let token = env::var("MS_PROBE_TOKEN").context("MS_PROBE_TOKEN")?;
    let app = std::path::PathBuf::from(env::var("MS_APP_DIR").context("MS_APP_DIR")?);
    let tar = env::var("MS_ARCHIVE_TAR").context("MS_ARCHIVE_TAR")?;
    let zip = env::var("MS_ARCHIVE_ZIP").context("MS_ARCHIVE_ZIP")?;
    let client = Client::token(&token);
    let repo = Repo::new(&env::var("MS_PROBE_DATASET")?, "dataset");
    ensure!(
        repo.id.starts_with(&format!("{}/", client.whoami()?)),
        "unexpected dataset owner"
    );
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let dest = tempfile::tempdir()?;
    let mut uploaded = Vec::new();
    let result = (|| -> Result<()> {
        for (local, ext, members) in [
            (&tar, "tar", vec!["alpha.txt", "sub/beta.txt"]),
            (&zip, "zip", vec!["alpha.txt", "sub/beta.txt"]),
        ] {
            let remote = format!("test/archive-probe-{stamp}.{ext}");
            let size = fs::metadata(local)?.len();
            client.upload_file(&repo, local.as_ref(), &remote, |_| Ok(()))?;
            uploaded.push(remote.clone());
            std::thread::sleep(std::time::Duration::from_millis(1200));
            // Commit visibility can lag; list until our file is visible.
            for _ in 0..12 {
                if client.list_files(&repo)?.iter().any(|e| e.path == remote) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(600));
            }
            std::thread::sleep(std::time::Duration::from_millis(1200));
            let entries = archive_entries(&app, &client, &repo, &remote, size)?;
            for wanted in &members {
                ensure!(
                    entries.iter().any(|e| e.path == *wanted),
                    "{ext}: listing missing {wanted}: {:?}",
                    entries.iter().map(|e| e.path.clone()).collect::<Vec<_>>()
                );
            }
            println!(
                "{ext} listing OK: {:?}",
                entries.iter().map(|e| e.path.clone()).collect::<Vec<_>>()
            );
            let targets: Vec<(String, std::path::PathBuf)> = members
                .iter()
                .map(|m| ((*m).to_owned(), dest.path().join(ext).join(m)))
                .collect();
            let count = extract_archive_members(&app, &client, &repo, &remote, size, &targets)?;
            ensure!(
                count == members.len(),
                "{ext}: extracted {count} != {}",
                members.len()
            );
            let alpha = fs::read_to_string(dest.path().join(ext).join("alpha.txt"))?;
            let beta = fs::read_to_string(dest.path().join(ext).join("sub/beta.txt"))?;
            ensure!(
                alpha == "alpha-archive-test",
                "{ext}: alpha content mismatch: {alpha:?}"
            );
            ensure!(
                beta == "beta-archive-test",
                "{ext}: beta content mismatch: {beta:?}"
            );
            println!("{ext} extraction OK: {count} members verified");
        }
        Ok(())
    })();
    for remote in &uploaded {
        let cleanup = client.delete(&repo, std::slice::from_ref(remote));
        println!(
            "cleanup {remote}: {:?}",
            cleanup
                .as_ref()
                .map(|_| "deleted")
                .map_err(|e| format!("{e:#}"))
        );
        cleanup?;
    }
    result?;
    println!("ARCHIVE PROBE PASSED");
    Ok(())
}
