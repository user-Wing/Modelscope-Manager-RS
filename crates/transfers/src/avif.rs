use anyhow::{Context, Result, ensure};
use std::{fs, path::Path, process::Command};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AvifOptions {
    pub quality: u8,
    pub speed: u8,
    pub chroma: String,
    /// 0 表示自动选择，沿用旧版的 10 位输出。
    pub depth: u8,
    pub keep_metadata: bool,
}

impl AvifOptions {
    /// Older settings and Typora commands use short names such as "420".
    pub fn sampling(&self) -> &str {
        match self.chroma.as_str() {
            "420" => "yuv420p",
            "422" => "yuv422p",
            "444" => "yuv444p",
            other => other,
        }
    }

    /// Human-facing format name. FFmpeg additionally needs the byte order above 8 bits.
    pub fn pixel_format(&self) -> String {
        let sampling = match self.sampling() {
            "auto" => "yuv420p",
            value => value,
        };
        match self.depth {
            8 => sampling.to_owned(),
            0 => format!("{sampling}10"),
            bits => format!("{sampling}{bits}"),
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=100).contains(&self.quality),
            "AVIF 质量应在 1 到 100 之间"
        );
        ensure!(self.speed <= 10, "AVIF 编码速度应在 0 到 10 之间");
        ensure!(
            matches!(self.sampling(), "auto" | "yuv444p" | "yuv422p" | "yuv420p"),
            "AVIF 色度采样无效"
        );
        ensure!(matches!(self.depth, 0 | 8 | 10 | 12), "AVIF 位深无效");
        Ok(())
    }

    fn command(&self, ffmpeg: &Path, source: &Path, output: &Path) -> Result<Command> {
        self.validate()?;
        let mut pixels = self.pixel_format();
        if self.depth != 8 {
            pixels.push_str("le");
        }
        let crf = (f64::from(100 - self.quality) * 23. / 30.)
            .round_ties_even()
            .min(63.) as u8;
        let mut cmd = Command::new(ffmpeg);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd.args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-threads",
            "1",
            "-filter_threads",
            "1",
            "-filter_complex_threads",
            "1",
            "-i",
        ])
        .arg(source)
        .args([
            "-frames:v",
            "1",
            "-an",
            "-sn",
            "-dn",
            "-map_metadata",
            if self.keep_metadata { "0" } else { "-1" },
            "-vf",
            "scale=in_range=pc:out_range=pc:out_color_matrix=bt709",
            "-pix_fmt",
            &pixels,
            "-c:v",
            "libaom-av1",
            "-usage",
            if self.speed == 10 {
                "realtime"
            } else {
                "allintra"
            },
            "-still-picture",
            "1",
            "-crf",
            &crf.to_string(),
            "-b:v",
            "0",
            "-lag-in-frames",
            "0",
            "-row-mt",
            "1",
            "-color_range",
            "pc",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "iec61966-2-1",
            "-colorspace",
            "bt709",
        ]);
        // FFmpeg caps -cpu-used at 8. libaom accepts 9 for allintra and 10 in
        // realtime mode, while both retain single-frame still-picture output.
        if self.speed > 8 {
            cmd.arg("-aom-params")
                .arg(format!("tune=iq:cpu-used={}", self.speed));
        } else {
            cmd.arg("-cpu-used")
                .arg(self.speed.to_string())
                .args(["-aom-params", "tune=iq"]);
        }
        cmd.args(["-f", "avif"]).arg(output);
        Ok(cmd)
    }

    pub(super) fn convert(&self, ffmpeg: &Path, source: &Path, output: &Path) -> Result<()> {
        let result = self
            .command(ffmpeg, source, output)?
            .output()
            .context("无法启动 FFmpeg")?;
        if !result.status.success() || !fs::metadata(output).is_ok_and(|m| m.len() > 0) {
            let _ = fs::remove_file(output);
            anyhow::bail!("AVIF 转换失败，{}", String::from_utf8_lossy(&result.stderr));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn settings() -> AvifOptions {
        AvifOptions {
            quality: 70,
            speed: 5,
            chroma: "auto".into(),
            depth: 0,
            keep_metadata: false,
        }
    }
    fn arg(options: &AvifOptions, key: &str) -> String {
        let args = options
            .command(
                Path::new("ffmpeg"),
                Path::new("input.png"),
                Path::new("output.avif"),
            )
            .unwrap();
        let mut args = args.get_args();
        args.find(|arg| *arg == key).unwrap();
        args.next().unwrap().to_str().unwrap().into()
    }
    #[test]
    fn avif_matches_legacy_command() {
        let mut o = settings();
        assert_eq!(arg(&o, "-pix_fmt"), "yuv420p10le");
        assert_eq!(arg(&o, "-crf"), "23");
        assert_eq!(arg(&o, "-map_metadata"), "-1");
        assert_eq!(arg(&o, "-cpu-used"), "5");
        o.chroma = "444".into();
        o.depth = 8;
        o.speed = 0;
        o.quality = 55;
        o.keep_metadata = true;
        assert_eq!(arg(&o, "-pix_fmt"), "yuv444p");
        assert_eq!(arg(&o, "-cpu-used"), "0");
        assert_eq!(arg(&o, "-crf"), "34");
        assert_eq!(arg(&o, "-map_metadata"), "0");
        o.depth = 12;
        o.chroma = "422".into();
        o.quality = 1;
        assert_eq!(arg(&o, "-pix_fmt"), "yuv422p12le");
        assert_eq!(arg(&o, "-crf"), "63");
    }
    #[test]
    fn auto_and_full_format_names_match_ffmpeg() {
        let mut o = settings();
        assert_eq!(o.pixel_format(), "yuv420p10");
        for sample in ["yuv420p", "yuv422p", "yuv444p"] {
            o.chroma = sample.into();
            for (depth, suffix) in [(0, "10le"), (8, ""), (10, "10le"), (12, "12le")] {
                o.depth = depth;
                assert_eq!(arg(&o, "-pix_fmt"), format!("{sample}{suffix}"));
            }
        }
        o.speed = 9;
        assert_eq!(arg(&o, "-aom-params"), "tune=iq:cpu-used=9");
        o.speed = 10;
        assert_eq!(arg(&o, "-usage"), "realtime");
        assert_eq!(arg(&o, "-aom-params"), "tune=iq:cpu-used=10");
    }

    #[test]
    #[ignore = "requires ffmpeg with libaom-av1 and ffprobe on PATH"]
    fn probe_encoded_avif_pixel_formats() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("sample.ppm");
        let output = temp.path().join("output.avif");
        let mut bytes = b"P6\n32 32\n255\n".to_vec();
        bytes.extend([22, 134, 169].repeat(32 * 32));
        fs::write(&source, bytes)?;
        for (i, (name, depth)) in [("auto", 0)]
            .into_iter()
            .chain(
                ["yuv420p", "yuv422p", "yuv444p"]
                    .into_iter()
                    .flat_map(|name| [8, 10, 12].into_iter().map(move |depth| (name, depth))),
            )
            .enumerate()
        {
            let o = AvifOptions {
                chroma: name.into(),
                depth,
                speed: i as u8 + 1,
                ..settings()
            };
            o.convert(Path::new("ffmpeg"), &source, &output)?;
            let result = Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "v:0",
                    "-show_entries",
                    "stream=pix_fmt",
                    "-of",
                    "csv=p=0",
                ])
                .arg(&output)
                .output()?;
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            let expected = match depth {
                0 => "yuv420p10le".to_owned(),
                8 => name.to_owned(),
                _ => format!("{name}{depth}le"),
            };
            assert_eq!(String::from_utf8_lossy(&result.stdout).trim(), expected);
        }
        Ok(())
    }

    #[test]
    fn avif_rejects_invalid_options() {
        for o in [
            AvifOptions {
                quality: 0,
                ..settings()
            },
            AvifOptions {
                speed: 11,
                ..settings()
            },
            AvifOptions {
                chroma: "411".into(),
                ..settings()
            },
            AvifOptions {
                depth: 9,
                ..settings()
            },
        ] {
            assert!(o.validate().is_err());
        }
    }
}
