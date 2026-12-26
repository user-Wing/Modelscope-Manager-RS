use super::*;
#[cfg(windows)]
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;

pub(super) struct Selection {
    source: String,
    paths: Vec<String>,
    cut: bool,
    #[cfg(windows)]
    shell: Option<shell_clipboard::Clipboard>,
    #[cfg(windows)]
    sequence: u32,
}

impl Selection {
    pub fn is_current(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            true
        }
        #[cfg(windows)]
        match &self.shell {
            Some(shell) => shell.is_current(),
            None => self.sequence != 0 && unsafe { GetClipboardSequenceNumber() } == self.sequence,
        }
    }

    pub fn is_cut(&self, key: &str, path: &str) -> bool {
        self.cut && self.source == key && self.paths.iter().any(|p| p == path)
    }
}

pub(super) fn destinations(
    source: &str,
    target: &Mount,
    folder: &str,
    paths: &[String],
) -> Result<Vec<(String, String)>> {
    ensure!(source == target.key(), "只能在同一账户的同一仓库内粘贴");
    paths
        .iter()
        .map(|path| {
            let dest = join(folder, basename(path));
            ensure!(dest != *path, "源和目标是同一路径，请选择其他目录");
            ensure!(!inside(&dest, path), "不能粘贴到源目录的子目录");
            Ok((path.clone(), dest))
        })
        .collect()
}

impl Manager {
    pub(super) fn copy_files(&mut self, cut: bool) -> Result<()> {
        let m = self.mount(cut)?;
        ensure!(!self.clipboard_busy, "请等待当前文件操作完成");
        ensure!(!self.selected.is_empty(), "请先选择项目");
        let paths: Vec<_> = self
            .selected
            .iter()
            .map(|i| self.files[*i].path.clone())
            .collect();
        #[cfg(target_os = "linux")]
        {
            ensure!(!m.public(), "公共池只读，请使用下载按钮");
            self.clipboard = Some(Selection {
                source: m.key(),
                paths,
                cut,
            });
            self.note(if cut {
                "已剪切，可在同一仓库内粘贴"
            } else {
                "已复制，可在同一仓库内粘贴"
            });
            Ok(())
        }
        #[cfg(windows)]
        {
            let files = self.files.clone();
            let queue = self.queue.clone();
            let key = m.key();
            let public = m.public();
            // Never fall back to the previous selection on a failed copy.
            self.clipboard = None;
            self.clipboard_busy = true;
            self.work(
                "正在准备剪贴板…",
                move || {
                    let result = shell_clipboard::copy(queue, &m.account, &m.repo, &files, &paths);
                    Ok((paths, result))
                },
                move |s, (paths, result), cx| {
                    s.clipboard_busy = false;
                    if !s.c.mounts.iter().any(|m| m.key() == key) {
                        return Ok(());
                    }
                    let shell = match result {
                        Ok(shell) => {
                            ensure!(shell.is_current(), "剪贴板已更改，请重新复制");
                            s.note(if cut {
                                "已剪切，在同一仓库粘贴可移动。粘贴到资源管理器只会下载副本"
                            } else {
                                "已复制，可粘贴到同一仓库或 Windows 文件资源管理器"
                            });
                            Some(shell)
                        }
                        Err(e) => {
                            // Git permits names and path lengths that Explorer cannot represent.
                            // Replace stale clipboard contents without exposing remote paths.
                            ensure!(!public, "{e}");
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                "ModelScope Manager".into(),
                            ));
                            s.error(
                                e.context("仅支持仓库内粘贴，无法粘贴到 Windows 文件资源管理器"),
                            );
                            None
                        }
                    };
                    s.clipboard = Some(Selection {
                        source: key,
                        paths,
                        cut,
                        shell,
                        sequence: unsafe { GetClipboardSequenceNumber() },
                    });
                    Ok(())
                },
            );
            Ok(())
        }
    }

    pub(super) fn paste_files(&mut self) -> Result<()> {
        let m = self.mount(true)?;
        ensure!(!self.clipboard_busy, "请等待当前文件操作完成");
        let c = self
            .clipboard
            .as_ref()
            .filter(|c| c.is_current())
            .context("请先复制或剪切仓库中的文件")?;
        let changes = destinations(&c.source, &m, &self.folder, &c.paths)?;
        self.change_paths(m, changes, c.cut)
    }

    pub(super) fn change_paths(
        &mut self,
        m: Mount,
        changes: Vec<(String, String)>,
        move_source: bool,
    ) -> Result<()> {
        ensure!(!self.clipboard_busy, "请等待当前文件操作完成");
        let mut targets = HashSet::new();
        for (_, dest) in &changes {
            validate_path(dest)?;
            ensure!(inside(dest, &m.root), "无法跳出当前挂载目录");
            targets.insert(dest.as_str());
        }
        ensure!(
            !self.files.iter().any(|f| targets.contains(f.path.as_str())),
            "目标已存在，请更换名称或目录"
        );
        let client = self.c.client(&m.account)?;
        let key = m.key();
        let clear_cut = move_source
            && self
                .clipboard
                .as_ref()
                .is_some_and(|c| c.is_cut(&key, &changes[0].0));
        let data = self.data.clone();
        self.clipboard_busy = true;
        self.work(
            "正在提交远端变更…",
            move || {
                let commit = || -> Result<()> {
                    let entries = client.list_files(&m.repo)?;
                    client.copy_or_move_many(&m.repo, &entries, &changes, move_source)
                };
                let result = commit().map(|_| {
                    let mut entries = client.list_files_with_dates(&m.repo)?;
                    cache(&data, &m, Some(&entries))?;
                    tree(&mut entries, &m.root);
                    Ok::<_, anyhow::Error>(entries)
                });
                Ok(result)
            },
            move |s, result, cx| {
                s.clipboard_busy = false;
                let refresh = result?;
                if clear_cut {
                    s.clipboard = None;
                }
                let entries = refresh.context("远端操作已完成，索引更新失败，请按 F5 刷新")?;
                if s.c.active == key && s.archive.is_none() {
                    s.seq += 1;
                    s.files = Arc::new(entries);
                    s.relist(cx);
                    if s.grid {
                        s.load_thumbs()?;
                    }
                }
                s.note("远端操作已完成");
                Ok(())
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Mount, destinations};

    #[test]
    fn paste_keeps_names_and_case_and_rejects_self_descendants_and_other_mounts() {
        let m = Mount::default();
        let paths = [
            "old/File.bin".into(),
            "old/file.bin".into(),
            "old/目录".into(),
        ];
        let plan = destinations(&m.key(), &m, "new", &paths).unwrap();
        assert_eq!(plan[0].1, "new/File.bin");
        assert_eq!(plan[1].1, "new/file.bin");
        assert_eq!(plan[2].1, "new/目录");
        assert!(destinations(&m.key(), &m, "old", &paths).is_err());
        assert!(destinations(&m.key(), &m, "old/目录/sub", &paths).is_err());
        assert!(destinations("different", &m, "new", &paths).is_err());
    }
}
