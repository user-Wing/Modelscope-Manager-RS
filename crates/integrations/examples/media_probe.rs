//! Live check for private-ready range streaming:
//!   MS_PROBE_DATASET=owner/dataset MS_MEDIA_LOCAL=/path/to/sample.mp4 \
//!   [MS_PLAYER=/path/to/player] \
//!   cargo run -p manager-integrations --example media_probe
//!
//! Uploads the sample only under `test/` in MS_PROBE_DATASET, validates the
//! localhost range proxy (206 + exact slices), optionally opens it in the
//! player, then deletes the uploaded probe.
use anyhow::{Context, Result, ensure};
use manager_integrations::start_media_proxy;
use modelscope_client::{Client, Repo};
use std::{
    env, fs,
    process::{Command, Stdio},
    thread,
    time::{Duration, SystemTime},
};

fn main() -> Result<()> {
    let token = env::var("MS_PROBE_TOKEN").context("MS_PROBE_TOKEN required")?;
    let local = env::var("MS_MEDIA_LOCAL").context("MS_MEDIA_LOCAL required")?;
    let size = fs::metadata(&local)?.len();
    let client = Client::token(&token);
    let repo = Repo::new(&env::var("MS_PROBE_DATASET")?, "dataset");
    ensure!(
        repo.id.starts_with(&format!("{}/", client.whoami()?)),
        "unexpected dataset owner"
    );
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let remote = format!("test/media-probe-{stamp}.mp4");
    client.upload_file(&repo, local.as_ref(), &remote, |_| Ok(()))?;
    let result = (|| -> Result<()> {
        // Give commit visibility a moment; proxy itself reads through the SDK.
        thread::sleep(Duration::from_millis(1500));
        let url = start_media_proxy(&client, &repo, &remote, size)?;
        println!("proxy ready, size={size}");
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()?;
        let expected = fs::read(&local)?;
        for (start, end) in [
            (0u64, 1023u64),
            (1000, 1999),
            (size.saturating_sub(2048), size - 1),
        ] {
            let response = http
                .get(&url)
                .header("Range", format!("bytes={start}-{end}"))
                .send()?;
            let status = response.status().as_u16();
            let content_range = response
                .headers()
                .get("content-range")
                .map(|v| v.to_str().unwrap_or("").to_owned());
            let bytes = response.bytes()?;
            ensure!(
                status == 206
                    && content_range.as_deref()
                        == Some(format!("bytes {start}-{end}/{size}").as_str())
                    && bytes.as_ref() == &expected[start as usize..=end as usize],
                "range {start}-{end} mismatch: status={status} range={content_range:?} len={}",
                bytes.len()
            );
            println!(
                "range {start}-{end}: 206 OK ({} bytes, content-range verified)",
                bytes.len()
            );
        }
        let whole = http.get(&url).send()?;
        ensure!(
            whole.status().as_u16() == 200,
            "full GET status {}",
            whole.status()
        );
        let contents = whole.bytes()?;
        ensure!(
            contents.as_ref() == expected.as_slice(),
            "full GET content mismatch"
        );
        let len = contents.len();
        ensure!(len == expected.len(), "full GET length mismatch {len}");
        println!("full GET: 200 OK ({len} bytes)");
        // A missing range must not panic the proxy.
        let bad = http
            .get(&url)
            .header("Range", format!("bytes={}-", size + 10))
            .send()?;
        ensure!(bad.status().as_u16() == 416, "expected 416");
        println!("unsatisfiable range status: {}", bad.status().as_u16());
        if let Ok(player) = env::var("MS_PLAYER") {
            let out = fs::File::create(env::temp_dir().join("msm_media_player.log"))?;
            let err = out.try_clone()?;
            let child = Command::new(&player)
                .arg(&url)
                .stdout(Stdio::from(out))
                .stderr(Stdio::from(err))
                .spawn()
                .with_context(|| format!("failed to launch {player}"))?;
            let mut child = child;
            println!("player launched: pid={}", child.id());
            thread::sleep(Duration::from_secs(8));
            let alive = child.try_wait()?.is_none();
            println!("player still running after 8s: {alive}");
            let _ = child.kill();
            let _ = child.wait();
        }
        Ok(())
    })();
    let cleanup = client.delete(&repo, std::slice::from_ref(&remote));
    println!(
        "cleanup: {:?}",
        cleanup
            .as_ref()
            .map(|_| "deleted")
            .map_err(|e| format!("{e:#}"))
    );
    if let Err(error) = result {
        eprintln!("MEDIA PROBE FAILED: {error:#}");
        std::process::exit(1);
    }
    cleanup?;
    println!("MEDIA PROBE PASSED");
    Ok(())
}
