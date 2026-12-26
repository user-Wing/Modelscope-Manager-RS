//! 仅向内存中的 COM 对象请求内容，不读取或写入系统剪贴板。
use super::*;
use std::{cell::RefCell, fs};
use windows::Win32::System::Ole::ReleaseStgMedium;

const IDS: Formats = Formats {
    descriptor: 0xc030,
    contents: 0xc031,
    effect: 0xc032,
};

fn entry(path: &str, size: u64) -> FileEntry {
    FileEntry {
        path: path.into(),
        size,
        ..Default::default()
    }
}

fn stream(object: &IDataObject, index: i32) -> WinResult<IStream> {
    unsafe {
        let mut medium = object.GetData(&IDS.format(IDS.contents, index))?;
        assert_eq!(medium.tymed, TYMED_ISTREAM.0 as u32);
        let stream = medium.u.pstm.as_ref().unwrap().clone();
        ReleaseStgMedium(&mut medium);
        Ok(stream)
    }
}

#[test]
fn safe_windows_paths() -> Result<()> {
    for path in [
        "a/../secret",
        "a/NUL.txt",
        "a/LPT¹",
        "a/CON .ext",
        "a/b:c",
        "a//c",
        "a/b\\c",
        "a/\0x",
        "a/end.",
        "a/tail ",
        "/root",
    ] {
        assert!(
            selection(&[entry(path, 0)], &[path.to_owned()]).is_err(),
            "{path:?}"
        );
    }
    let long = format!("a/{}", "😀".repeat(128));
    assert!(selection(&[entry(&long, 0)], &["a".into()]).is_err());
    let long = format!("a/abc/{}", "z".repeat(254));
    assert!(selection(&[entry(&long, 0)], &["a".into()]).is_err());
    let files = [entry("a/name", 1), entry("b/NAME", 1)];
    assert!(selection(&files, &["a/name".into(), "b/NAME".into()]).is_err());
    assert!(selection(&files, &["a".into(), "missing".into()]).is_err());
    assert!(selection(&[entry("a", 0), entry("a/b", 1)], &["a".into()]).is_err());
    let items = selection(&files, &["a".into(), "b".into()])?;
    assert_eq!(items.len(), 4);
    Ok(())
}

#[test]
fn descriptors_are_relative_and_64_bit() -> Result<()> {
    let bytes = (3u64 << 32) + 5;
    let entries = [
        entry("private/sub/中文/file.bin", bytes),
        entry("private/note.txt", 5),
    ];
    let items = selection(
        &entries,
        &[
            "private/sub".into(),
            "private/sub/中文/file.bin".into(),
            "private/note.txt".into(),
        ],
    )?;
    let data = VirtualFiles::object(
        Rc::new(Batch {
            items,
            download: Box::new(|_, _| anyhow::bail!("只读取属性")),
        }),
        IDS,
        Arc::default(),
    );
    unsafe {
        let formats = data.EnumFormatEtc(DATADIR_GET.0 as u32)?;
        let mut values = [FORMATETC::default(); 4];
        let mut count = 0;
        assert_eq!(formats.Next(&mut values, Some(&mut count)), S_FALSE);
        assert_eq!(count, 3);
        for f in &values[..3] {
            assert_eq!(data.QueryGetData(f), S_OK);
        }

        let mut effect = data.GetData(&IDS.format(IDS.effect, -1))?;
        let handle = effect.u.hGlobal;
        assert_eq!(GlobalLock(handle).cast::<u32>().read(), DROPEFFECT_COPY.0);
        let _ = GlobalUnlock(handle);
        ReleaseStgMedium(&mut effect);

        let mut desc = data.GetData(&IDS.format(IDS.descriptor, -1))?;
        let handle = desc.u.hGlobal;
        let head = GlobalLock(handle).cast::<u32>();
        assert_eq!(head.read(), 4);
        let files = head.add(1).cast::<FILEDESCRIPTORW>();
        for (i, expected) in ["note.txt", "sub", "sub\\中文", "sub\\中文\\file.bin"]
            .iter()
            .enumerate()
        {
            let file = files.add(i).read_unaligned();
            let name = file.cFileName;
            let len = name.iter().position(|ch| *ch == 0).unwrap();
            assert_eq!(String::from_utf16(&name[..len])?, *expected);
            let attr = file.dwFileAttributes;
            assert_eq!(attr == FILE_ATTRIBUTE_DIRECTORY.0, i == 1 || i == 2);
            if i == 3 {
                let size = ((file.nFileSizeHigh as u64) << 32) | file.nFileSizeLow as u64;
                assert_eq!(size, bytes);
            }
        }
        let _ = GlobalUnlock(handle);
        ReleaseStgMedium(&mut desc);

        for i in [-2, 1, 2, 4] {
            assert_eq!(data.QueryGetData(&IDS.format(IDS.contents, i)), DV_E_LINDEX);
        }
        let mut bad = IDS.format(IDS.contents, 0);
        bad.tymed = TYMED_HGLOBAL.0 as u32;
        assert_eq!(data.QueryGetData(&bad), DV_E_TYMED);
        let s = stream(&data, 3)?;
        let mut position = 0;
        s.Seek(-1, STREAM_SEEK_END, Some(&mut position))?;
        assert_eq!(position, bytes - 1);
    }
    Ok(())
}

#[test]
fn delayed_streams_share_download_and_survive_revoke() -> Result<()> {
    let fetched = Rc::new(RefCell::new(vec![]));
    let calls = fetched.clone();
    let entries = [entry("inner/first", 6), entry("inner/second", 140000)];
    let items = selection(&entries, &["inner/first".into(), "inner/second".into()])?;
    let revoked = Arc::new(AtomicBool::new(false));
    let data = VirtualFiles::object(
        Rc::new(Batch {
            items,
            download: Box::new(move |entry, path| {
                calls
                    .borrow_mut()
                    .push((entry.path.clone(), path.to_owned()));
                if entry.path == "inner/first" {
                    fs::write(path, b"abcdef")?;
                } else {
                    fs::write(path, vec![33u8; 140000])?;
                }
                Ok(())
            }),
        }),
        IDS,
        revoked.clone(),
    );
    unsafe {
        let async_ops = data.cast::<IDataObjectAsyncCapability>()?;
        assert!(async_ops.GetAsyncMode()?.as_bool());
        async_ops.StartOperation(None)?;
        assert!(async_ops.InOperation()?.as_bool());
        let first = stream(&data, 0)?;
        let second = stream(&data, 1)?;
        let mut stat = STATSTG::default();
        second.Stat(&mut stat, STATFLAG_NONAME)?;
        assert_eq!(stat.cbSize, 140000);
        first.Seek(2, STREAM_SEEK_SET, None)?;
        assert!(first.Seek(-3, STREAM_SEEK_CUR, None).is_err());
        let cloned = first.Clone()?;
        assert!(fetched.borrow().is_empty());
        revoked.store(true, Ordering::Release);
        assert_eq!(data.QueryGetData(&IDS.format(IDS.contents, 0)), E_ABORT);
        let mut buf = [0u8; 6];
        let mut n = 0;
        assert_eq!(
            first.Read(buf.as_mut_ptr().cast(), 6, Some(&mut n)),
            S_FALSE
        );
        assert_eq!(n, 4);
        assert_eq!(&buf[..4], b"cdef");
        assert_eq!(cloned.Read(buf.as_mut_ptr().cast(), 2, None), S_OK);
        assert_eq!(&buf[..2], b"cd");
        assert_eq!(fetched.borrow().len(), 1);
        assert_eq!(fetched.borrow()[0].0, "inner/first");
        drop(first);
        assert!(fetched.borrow()[0].1.is_file());
        drop(cloned);
        assert!(!fetched.borrow()[0].1.exists());

        let destination = SHCreateMemStream(None).unwrap();
        let (mut r, mut w) = (0, 0);
        second.CopyTo(&destination, u64::MAX, Some(&mut r), Some(&mut w))?;
        assert_eq!((r, w), (140000, 140000));
        destination.Seek(-6, STREAM_SEEK_END, None)?;
        assert_eq!(destination.Read(buf.as_mut_ptr().cast(), 6, None), S_OK);
        assert_eq!(buf, [33; 6]);
        assert_eq!(fetched.borrow().len(), 2);
        assert_eq!(fetched.borrow()[1].0, "inner/second");
        async_ops.EndOperation(S_OK, None, DROPEFFECT_COPY.0)?;
        assert!(!async_ops.InOperation()?.as_bool());
    }
    Ok(())
}

#[test]
fn incomplete_download_is_never_returned() -> Result<()> {
    let items = selection(&[entry("file", 12)], &["file".into()])?;
    let data = VirtualFiles::object(
        Rc::new(Batch {
            items,
            download: Box::new(|_, path| Ok(fs::write(path, b"short")?)),
        }),
        IDS,
        Arc::default(),
    );
    let input = stream(&data, 0)?;
    let mut read = 99;
    let mut buf = [0u8; 4];
    unsafe {
        assert_eq!(
            input.Read(buf.as_mut_ptr().cast(), 4, Some(&mut read)),
            STG_E_READFAULT
        );
    }
    assert_eq!(read, 0);
    assert_eq!(&buf, &[0; 4]);
    Ok(())
}

#[test]
fn shell_streams_across_apartments() -> Result<()> {
    unsafe { OleInitialize(None)? };
    let _ole = Ole;
    let owner = thread::current().id();
    let source = [entry("parent/folder/a.txt", 4), entry("parent/b.txt", 3)];
    let items = selection(&source, &["parent/folder".into(), "parent/b.txt".into()])?;
    let data = VirtualFiles::object(
        Rc::new(Batch {
            items,
            download: Box::new(move |entry, path| {
                ensure!(thread::current().id() == owner, "下载请求未封送回 STA");
                Ok(fs::write(path, vec![45; entry.size as usize])?)
            }),
        }),
        IDS,
        Arc::default(),
    );
    let proxy = windows::core::AgileReference::new(&data)?;
    let consumer = thread::spawn(move || -> Result<()> {
        unsafe { OleInitialize(None)? };
        let _ole = Ole;
        let dir = tempfile::tempdir()?;
        let obj = proxy.resolve()?;
        fs::create_dir(dir.path().join("folder"))?;
        for (i, path) in [(0, "b.txt"), (2, "folder/a.txt")] {
            let input = stream(&obj, i)?;
            unsafe {
                let dest = SHCreateStreamOnFileW(
                    &windows::core::HSTRING::from(dir.path().join(path).as_os_str()),
                    (STGM_WRITE | STGM_CREATE | STGM_SHARE_EXCLUSIVE).0,
                )?;
                input.CopyTo(&dest, u64::MAX, None, None)?;
            }
        }
        assert_eq!(fs::read(dir.path().join("folder/a.txt"))?, b"----");
        assert_eq!(fs::read(dir.path().join("b.txt"))?, b"---");
        Ok(())
    });
    while !consumer.is_finished() {
        pump();
    }
    consumer.join().unwrap()
}

#[test]
#[ignore = "读取公开的 Qwen README，需要网络和内置 aria2-next"]
fn public_file_via_queue() -> Result<()> {
    use modelscope_client::Client;
    let dir = tempfile::tempdir()?;
    let exe =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("embedded-tools/aria2-next/aria2-next.exe");
    let queue = Queue::open(dir.path(), exe, |_| Ok(Client::public()))?;
    let repo = Repo::new("Qwen/Qwen3-0.6B", "model");
    let entries = Client::public().list_files(&repo)?;
    let items = selection(&entries, &["README.md".into()])?;
    assert!(items[0].entry.size > 0 && items[0].entry.size < 1024 * 1024);
    let mut bytes = vec![0u8; items[0].entry.size as usize];
    let batch = queued(queue.clone(), String::new(), repo, items);
    let data = VirtualFiles::object(batch, IDS, Arc::default());
    let s = stream(&data, 0)?;
    assert!(queue.jobs().is_empty());
    let mut n = 0;
    unsafe {
        s.Read(bytes.as_mut_ptr().cast(), bytes.len() as u32, Some(&mut n))
            .ok()?;
    }
    assert_eq!(n as usize, bytes.len());
    assert!(String::from_utf8(bytes)?.contains("Qwen"));
    assert!(queue.jobs().is_empty());
    queue.shutdown();
    Ok(())
}
