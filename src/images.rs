mod page;

use crate::data::Settings;
use crate::data::{Config, validate_path};
use anyhow::{Context, Result, bail, ensure};
use manager_transfers::{AvifOptions, Queue, Status, is_image_path};
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

pub fn avif_options(s: &Settings) -> AvifOptions {
    AvifOptions {
        quality: s.quality,
        speed: s.avif_speed.unwrap_or(5),
        chroma: if s.avif_chroma.is_empty() {
            "auto".into()
        } else {
            s.avif_chroma.to_ascii_lowercase()
        },
        depth: s.avif_depth,
        keep_metadata: s.avif_metadata,
    }
}
pub fn bit_depth(s: &str) -> Result<u8> {
    if s.eq_ignore_ascii_case("auto") {
        Ok(0)
    } else {
        Ok(s.parse()?)
    }
}
pub fn depth_label(depth: u8) -> String {
    if depth == 0 {
        "auto".into()
    } else {
        depth.to_string()
    }
}
pub fn flags(opts: &AvifOptions) -> String {
    format!(
        "--avif --quality {} --speed {} --chroma {} --bit-depth {} {}",
        opts.quality,
        opts.speed,
        opts.sampling(),
        depth_label(opts.depth),
        if opts.keep_metadata {
            "--keep-metadata"
        } else {
            "--strip-metadata"
        }
    )
}

fn arguments(
    args: Vec<String>,
    mut avif: bool,
    mut options: AvifOptions,
) -> Result<(Option<AvifOptions>, Vec<PathBuf>)> {
    let mut args = args.into_iter();
    let mut paths = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--avif" => avif = true,
            "--original" => avif = false,
            "--quality" => options.quality = args.next().context("缺少 AVIF 质量参数")?.parse()?,
            "--speed" => options.speed = args.next().context("缺少 AVIF 编码速度")?.parse()?,
            "--chroma" => {
                options.chroma = args
                    .next()
                    .context("缺少 AVIF 色度采样")?
                    .to_ascii_lowercase()
            }
            "--bit-depth" | "--depth" => {
                options.depth = bit_depth(&args.next().context("缺少 AVIF 位深")?)?
            }
            "--keep-metadata" => options.keep_metadata = true,
            "--strip-metadata" | "--no-keep-metadata" => options.keep_metadata = false,
            "--" => {
                paths.extend(args.map(PathBuf::from));
                break;
            }
            _ if arg.starts_with("--") => bail!("未知选项 {arg}"),
            _ => paths.push(PathBuf::from(arg)),
        }
    }
    ensure!(!paths.is_empty(), "请传入待上传图片路径");
    options.validate()?;
    Ok((avif.then_some(options), paths))
}

pub fn cli(app_dir: &Path, args: Vec<String>) -> Result<()> {
    let data = app_dir.join("data");
    let config = Config::load(&data)?;
    let (avif, paths) = arguments(args, config.settings.avif, avif_options(&config.settings))?;
    for path in &paths {
        ensure!(
            is_image_path(path) && path.is_file(),
            "图片不可读或格式不受支持 {}",
            path.display()
        );
    }
    let target = config
        .image_target
        .clone()
        .context("请先在图床页保存目标仓库")?;
    ensure!(
        config.accounts.iter().any(|a| a.id == target.account),
        "图床需要已保存的 Token 账户"
    );
    config.client(&target.account)?;
    let remote = config.settings.image_dir.trim_matches('/').to_string();
    if !remote.is_empty() {
        validate_path(&remote)?;
    }
    let rate = config.settings.up.saturating_mul(1024);
    let queue = Queue::open(
        &data,
        app_dir.join("embedded-tools/aria2-next/aria2-next.exe"),
        move |id| config.client(id),
    )?;
    queue.set_limits(0, rate);
    let mut urls = Vec::new();
    for path in paths {
        let id = queue.image(
            &target.account,
            &target.repo.kind,
            &target.repo.id,
            &remote,
            &path,
            avif.as_ref(),
        )?;
        loop {
            let job = queue.job(id).context("图床上传任务丢失")?;
            match job.status {
                Status::Completed => {
                    urls.push(job.direct_url());
                    break;
                }
                Status::Failed | Status::Cancelled => {
                    bail!("上传失败 {}，{}", path.display(), job.error)
                }
                _ => thread::sleep(Duration::from_millis(100)),
            }
        }
    }
    for url in urls {
        println!("{url}");
    }
    Ok(())
}

pub fn paste(data: &Path) -> Result<Vec<PathBuf>> {
    let mut clipboard = arboard::Clipboard::new()?;
    if let Ok(paths) = clipboard.get().file_list() {
        let files: Vec<_> = paths
            .into_iter()
            .filter(|p| is_image_path(p) && p.is_file())
            .collect();
        ensure!(!files.is_empty(), "剪贴板文件中没有支持的图片");
        return Ok(files);
    }
    if let Ok(bitmap) = clipboard.get_image() {
        let cache = data.join("image_cache");
        fs::create_dir_all(&cache)?;
        let path = cache.join(format!("clipboard-{}.png", uuid::Uuid::new_v4().simple()));
        image::save_buffer(
            &path,
            &bitmap.bytes,
            bitmap.width.try_into()?,
            bitmap.height.try_into()?,
            image::ColorType::Rgba8,
        )?;
        return Ok(vec![path]);
    }
    let text = clipboard.get_text().context("剪贴板中没有图片或文件路径")?;
    let paths: Vec<_> = text
        .lines()
        .map(|s| PathBuf::from(s.trim().trim_matches('"')))
        .filter(|p| p.is_absolute() && is_image_path(p) && p.is_file())
        .collect();
    ensure!(!paths.is_empty(), "剪贴板中没有可读取的图片");
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn defaults() -> AvifOptions {
        avif_options(&Settings {
            quality: 70,
            ..Default::default()
        })
    }
    #[test]
    fn typora_avif_settings_round_trip() {
        let custom = AvifOptions {
            quality: 87,
            speed: 0,
            chroma: "yuv444p".into(),
            depth: 12,
            keep_metadata: true,
        };
        for options in [custom, defaults()] {
            let args = format!("{} image.jpg", flags(&options))
                .split_whitespace()
                .map(str::to_string)
                .collect();
            let (value, _) = arguments(args, false, defaults()).unwrap();
            assert_eq!(value, Some(options));
        }
    }
    #[test]
    fn typora_args() {
        let legacy = ["--avif", "--chroma", "422", "old.png"].map(String::from);
        let options = arguments(legacy.into(), false, defaults())
            .unwrap()
            .0
            .unwrap();
        assert_eq!(options.pixel_format(), "yuv422p10");
        assert!(flags(&options).contains("--chroma yuv422p"));
        let args = ["--avif", "--quality", "74", "C:\\图 床\\a.jpg", "b.png"].map(String::from);
        let (quality, paths) = arguments(args.into(), false, defaults()).unwrap();
        assert_eq!(quality.unwrap().quality, 74);
        assert_eq!(paths.len(), 2);
        assert!(
            arguments(
                vec!["--quality".into(), "101".into(), "x.png".into()],
                false,
                defaults()
            )
            .is_err()
        );
        assert!(arguments(Vec::new(), false, defaults()).is_err());
        assert_eq!(
            arguments(vec!["--original".into(), "x.png".into()], true, defaults())
                .unwrap()
                .0,
            None
        );
    }
}
