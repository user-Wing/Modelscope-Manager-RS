use crate::tools::{RemoteFile, SEVEN, hidden};
use anyhow::{Context, Result, bail, ensure};
use modelscope_client::{Client, FileEntry, Repo};
#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
use std::{
    collections::BTreeMap,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    process::Stdio,
};
#[cfg(windows)]
use windows::Win32::{
    Foundation::HANDLE,
    System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_SPARSE},
};

fn read_range(file: &RemoteFile, offset: u64, count: u64) -> Result<Vec<u8>> {
    read_range_tolerant(file, offset, count, 0)
}

fn member(name: &str, is_dir: bool, size: u64) -> Option<FileEntry> {
    let path = name.replace('\\', "/");
    let path = path.trim_start_matches("./").trim_end_matches('/');
    if path.chars().any(char::is_control)
        || path.contains(':')
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return None;
    }
    Some(FileEntry {
        path: path.into(),
        is_dir: is_dir || name.ends_with('/'),
        size,
        ..Default::default()
    })
}

fn parse_list(data: &str) -> Vec<FileEntry> {
    let mut entries = BTreeMap::new();
    for block in data.replace("\r\n", "\n").split("\n\n") {
        let mut name = "";
        let mut size = 0;
        let mut folder = false;
        for line in block.lines() {
            if let Some(value) = line.strip_prefix("Path = ") {
                name = value;
            }
            if let Some(value) = line.strip_prefix("Size = ") {
                size = value.parse().unwrap_or(0);
            }
            folder |= line == "Folder = +" || line.starts_with("Attributes = D");
        }
        if let Some(entry) = member(name, folder, size) {
            entries.insert(entry.path.clone(), entry);
        }
    }
    entries.into_values().collect()
}

fn text(field: &[u8]) -> String {
    String::from_utf8_lossy(field.split(|c| *c == 0).next().unwrap_or_default())
        .trim()
        .to_string()
}

fn tar_index(
    size: u64,
    mut header: impl FnMut(u64) -> Result<Vec<u8>>,
) -> Result<Vec<(FileEntry, u64)>> {
    let mut entries = Vec::new();
    let mut offset = 0;
    for _ in 0..10_000 {
        if offset + 512 > size {
            return Ok(entries);
        }
        let block = header(offset)?;
        ensure!(block.len() == 512, "Invalid TAR header size");
        if block.iter().all(|b| *b == 0) {
            return Ok(entries);
        }
        let checksum = u64::from_str_radix(&text(&block[148..156]), 8)?;
        let sum = block
            .iter()
            .enumerate()
            .map(|(i, b)| {
                if (148..156).contains(&i) {
                    32
                } else {
                    *b as u64
                }
            })
            .sum::<u64>();
        ensure!(checksum == sum, "TAR checksum mismatch");
        let prefix = text(&block[345..500]);
        let mut name = text(&block[..100]);
        if !prefix.is_empty() {
            name = format!("{prefix}/{name}");
        }
        let len = u64::from_str_radix(&text(&block[124..136]), 8)?;
        if matches!(block[156], 0 | b'0' | b'5')
            && let Some(entry) = member(&name, block[156] == b'5', len)
        {
            entries.push((entry, offset + 512));
        }
        offset += 512 + len.div_ceil(512) * 512;
        ensure!(offset <= size, "Truncated TAR");
    }
    bail!("TAR listing exceeds 10000 members")
}

pub fn archive_entries(
    app_dir: &Path,
    client: &Client,
    repo: &Repo,
    path: &str,
    size: u64,
) -> Result<Vec<FileEntry>> {
    ensure!(
        (1..=i64::MAX as u64).contains(&size),
        "Invalid archive size"
    );
    let filename = Path::new(path);
    let ext = filename
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let file = RemoteFile::new(client, repo, path)?;
    let head_len = match ext.as_str() {
        "tar" => {
            return Ok(tar_index(size, |offset| read_range(&file, offset, 512))?
                .into_iter()
                .map(|(e, _)| e)
                .collect());
        }
        "7z" => 64 * 1024,
        "zip" => 1024 * 1024,
        "iso" => 4 * 1024 * 1024,
        "gz" | "xz" => 6,
        _ => bail!("Unsupported archive type"),
    };
    let head_len = size.min(head_len);
    let head = read_range(&file, 0, head_len)?;
    let valid = match ext.as_str() {
        "7z" => head.starts_with(b"7z\xbc\xaf\x27\x1c"),
        "zip" => {
            head.starts_with(b"PK\x03\x04")
                || head.starts_with(b"PK\x05\x06")
                || head.starts_with(b"PK\x07\x08")
        }
        "iso" => head.get(0x8001..0x8006) == Some(b"CD001".as_slice()),
        "gz" => head.starts_with(b"\x1f\x8b"),
        "xz" => head.starts_with(b"\xfd7zXZ\0"),
        _ => false,
    };
    ensure!(valid, "Archive signature mismatch");
    if matches!(ext.as_str(), "gz" | "xz") {
        let name = filename
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("compressed-stream");
        return Ok(vec![member(name, false, 0).context("Invalid stream name")?]);
    }
    let tail_start = size.saturating_sub(16 * 1024 * 1024).max(head_len);
    let mut temp = tempfile::Builder::new()
        .suffix(&format!(".{ext}"))
        .tempfile()?;
    #[cfg(windows)]
    if tail_start > head_len {
        // NTFS otherwise reserves the entire file even when only the index is written.
        let mut bytes = 0;
        unsafe {
            DeviceIoControl(
                HANDLE(temp.as_file().as_raw_handle()),
                FSCTL_SET_SPARSE,
                None,
                0,
                None,
                0,
                Some(&mut bytes),
                None,
            )
            .context("Sparse files are required")?;
        }
    }
    temp.write_all(&head)?;
    if tail_start < size {
        temp.seek(SeekFrom::Start(tail_start))?;
        temp.write_all(&read_range(&file, tail_start, size - tail_start)?)?;
    }
    let temp = temp.into_temp_path();
    let result = hidden(&app_dir.join("embedded-tools").join(SEVEN))
        .args(["l", "-slt", "-ba", "-sccUTF-8"])
        .arg(&temp)
        .stdout(Stdio::piped())
        .output()?;
    let list = parse_list(&String::from_utf8_lossy(&result.stdout));
    ensure!(
        !list.is_empty() && (result.status.success() || ext == "iso"),
        "The index is unavailable inside the requested archive windows"
    );
    Ok(list)
}

/// ModelScope's download endpoint normally answers range requests with HTTP
/// 200 and only the requested slice (without Content-Range), and some CDN
/// nodes ignore the Range header entirely. Accept both shapes and normalise
/// the bytes to exactly `count` bytes starting at `offset`.
fn read_range_tolerant(file: &RemoteFile, offset: u64, count: u64, _total: u64) -> Result<Vec<u8>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let end = offset.checked_add(count - 1).context("Range overflow")?;
    let mut response = file.get(Some(&format!("bytes={offset}-{end}")))?;
    let status = response.status().as_u16();
    if status == 416 {
        bail!("The requested byte range is not satisfiable");
    }
    if status == 206 {
        let mut data = Vec::with_capacity(count as usize);
        response.take(count + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 == count, "Range size mismatch");
        return Ok(data);
    }
    // HTTP 200: either the server already sliced the body, or it sent the
    // whole file from offset 0.
    if response.content_length() == Some(count) {
        let mut data = Vec::with_capacity(count as usize);
        response.take(count + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 == count, "Range size mismatch");
        return Ok(data);
    }
    let mut skip = offset;
    let mut scratch = vec![0u8; 64 * 1024];
    while skip > 0 {
        let want = skip.min(scratch.len() as u64) as usize;
        let n = response.read(&mut scratch[..want])?;
        if n == 0 {
            bail!("Unexpected end of remote file while seeking");
        }
        skip -= n as u64;
    }
    let mut data = vec![0u8; count as usize];
    response.read_exact(&mut data)?;
    Ok(data)
}

fn staged_member(target: &Path) -> Result<tempfile::NamedTempFile> {
    let parent = target.parent().context("输出路径无效")?;
    std::fs::create_dir_all(parent)?;
    Ok(tempfile::NamedTempFile::new_in(parent)?)
}

/// Extract selected members from a remote archive.
///
/// - `.tar`: headers and the needed member ranges are fetched directly over
///   HTTP Range; no full archive download.
/// - `.zip`, `.7z`, `.iso`, `.gz`, `.xz` and other 7-Zip-supported formats:
///   the archive is streamed once to a local temporary file and the members
///   are written with the bundled 7-Zip (`e -so`). 7z solid archives and
///   stream formats cannot be fetched member-wise, so the label is honest:
///   those need the full archive.
pub fn extract_archive_members(
    app_dir: &Path,
    client: &Client,
    repo: &Repo,
    archive_path: &str,
    archive_size: u64,
    members: &[(String, std::path::PathBuf)],
) -> Result<usize> {
    ensure!(!members.is_empty(), "没有选择要提取的文件");
    let ext = Path::new(archive_path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    for (name, target) in members {
        ensure!(
            member(name, false, 0).is_some_and(|e| e.path == *name && !e.is_dir),
            "压缩包成员路径无效"
        );
        ensure!(
            !target.try_exists()?,
            "目标文件已存在：{}",
            target.display()
        );
    }
    let file = RemoteFile::new(client, repo, archive_path)?;
    let mut extracted = 0usize;
    if ext == "tar" {
        let offsets: BTreeMap<_, _> =
            tar_index(archive_size, |offset| read_range(&file, offset, 512))?
                .into_iter()
                .filter(|(e, _)| !e.is_dir)
                .map(|(e, offset)| (e.path, (offset, e.size)))
                .collect();
        for (name, target) in members {
            let &(offset, len) = offsets
                .get(name)
                .with_context(|| format!("TAR member not found: {name}"))?;
            let mut out = staged_member(target)?;
            let mut done = 0u64;
            while done < len {
                let chunk = (len - done).min(8 * 1024 * 1024);
                let data = read_range_tolerant(&file, offset + done, chunk, archive_size)?;
                out.write_all(&data)?;
                done += chunk;
            }
            out.flush()?;
            out.persist_noclobber(target)?;
            extracted += 1;
        }
        return Ok(extracted);
    }
    // Other formats: stream once into a temporary file with the original
    // extension so 7-Zip recognises it.
    let mut temp = tempfile::Builder::new()
        .suffix(&format!(".{}", if ext.is_empty() { "bin" } else { &ext }))
        .tempfile()?;
    {
        let mut response = file.get(None)?;
        let written = std::io::copy(&mut response, temp.as_file_mut())?;
        ensure!(
            archive_size == 0 || written == archive_size,
            "Archive download size mismatch ({written} != {archive_size})"
        );
        temp.as_file_mut().flush()?;
    }
    // Close the write handle before handing the path to 7-Zip.
    let temp = temp.into_temp_path();
    let seven = app_dir.join("embedded-tools").join(SEVEN);
    for (member, target) in members {
        let out = staged_member(target)?;
        let mut cmd = hidden(&seven);
        cmd.args(["e", "-so", "-y", "-p-", "-spd", "--"]).arg(&temp);
        if ext != "gz" && ext != "xz" {
            cmd.arg(member);
        }
        let output = cmd
            .stdout(Stdio::from(out.as_file().try_clone()?))
            .stderr(Stdio::piped())
            .output()
            .context("无法启动 7-Zip")?;
        ensure!(
            output.status.success(),
            "7-Zip 提取失败：{}",
            String::from_utf8_lossy(&output.stderr)
                .chars()
                .take(240)
                .collect::<String>()
        );
        out.persist_noclobber(target)?;
        extracted += 1;
    }
    Ok(extracted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_rejects_absolute_and_traversal() {
        let entries = parse_list(
            "Path = 子目录\\a.txt\r\nSize = 8\r\n\r\nPath = ../escape\n\nPath = C:\\file\n\nPath = folder/\nFolder = +\n",
        );
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].path, "子目录/a.txt");
        assert_eq!(entries[1].size, 8);
        assert!(entries[0].is_dir);
    }

    #[test]
    fn extraction_never_overwrites_existing_local_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let dest = dir.path().join("keep");
        std::fs::write(&dest, b"original")?;
        let repo = Repo::new("u/test", "dataset");
        let result = extract_archive_members(
            dir.path(),
            &Client::public(),
            &repo,
            "test/a.tar",
            512,
            &[("x".into(), dest.clone())],
        );
        assert!(result.unwrap_err().to_string().contains("已存在"));
        assert_eq!(std::fs::read(dest)?, b"original");
        Ok(())
    }

    #[test]
    fn tar_skips_payload() -> Result<()> {
        let mut offsets = vec![];
        let values = tar_index(2048, |offset| {
            offsets.push(offset);
            let mut block = vec![0; 512];
            if offset == 0 {
                block[0..4].copy_from_slice(b"test");
                block[124..128].copy_from_slice(b"1001");
                block[148..156].fill(32);
                let sum: usize = block.iter().map(|n| *n as usize).sum();
                block[148..154].copy_from_slice(format!("{sum:06o}").as_bytes());
            }
            Ok(block)
        })?;
        assert_eq!(offsets, [0, 1536]);
        assert_eq!(values[0].0.size, 513);
        assert_eq!(values[0].1, 512);
        Ok(())
    }
}
