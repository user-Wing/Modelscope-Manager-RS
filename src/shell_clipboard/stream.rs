use super::*;
use std::{cell::OnceCell, ffi::c_void, fs::File, os::windows::fs::FileExt};
use tempfile::TempDir;
use windows::core::HSTRING;

pub(super) fn open(batch: Rc<Batch>, index: usize) -> IStream {
    let content = Rc::new(Content {
        batch,
        index,
        loading: Cell::new(false),
        local: OnceCell::new(),
    });
    RemoteStream {
        content,
        position: Cell::new(0),
    }
    .into()
}

// 先完整校验，再从磁盘按块提供数据。复刻流共享文件，最后一个流释放时清理。
struct Local {
    file: File,
    _dir: TempDir,
}
struct Content {
    batch: Rc<Batch>,
    index: usize,
    loading: Cell<bool>,
    local: OnceCell<Result<Local>>,
}
impl Content {
    fn item(&self) -> &Item {
        &self.batch.items[self.index]
    }
    fn fetch(&self) -> Result<Local> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("data");
        let entry = &self.item().entry;
        (self.batch.download)(entry, &path)?;
        let file = File::open(path)?;
        ensure!(
            file.metadata()?.len() == entry.size,
            "远端大小已变化，请刷新后重试"
        );
        Ok(Local { file, _dir: dir })
    }
    fn file(&self) -> WinResult<&File> {
        // 等待下载时 STA 会分派消息；避免重入同一个初始化操作。
        if self.loading.replace(true) {
            return Err(STG_E_READFAULT.into());
        }
        let result = self.local.get_or_init(|| self.fetch());
        self.loading.set(false);
        result
            .as_ref()
            .map(|l| &l.file)
            .map_err(|_| STG_E_READFAULT.into())
    }
}

#[implement(IStream, Agile = false)]
struct RemoteStream {
    content: Rc<Content>,
    position: Cell<u64>,
}
impl RemoteStream_Impl {
    fn read(&self, bytes: &mut [u8]) -> WinResult<usize> {
        let remaining = self
            .content
            .item()
            .entry
            .size
            .saturating_sub(self.position.get());
        let count = remaining.min(bytes.len() as u64) as usize;
        if count == 0 {
            return Ok(0);
        }
        let file = self.content.file()?;
        let n = file
            .seek_read(&mut bytes[..count], self.position.get())
            .map_err(|_| STG_E_READFAULT)?;
        if n == 0 {
            return Err(STG_E_READFAULT.into());
        }
        self.position.set(self.position.get() + n as u64);
        Ok(n)
    }
}

impl ISequentialStream_Impl for RemoteStream_Impl {
    fn Read(&self, data: *mut c_void, count: u32, read: *mut u32) -> HRESULT {
        if !read.is_null() {
            unsafe { read.write(0) };
        }
        if count == 0 {
            return S_OK;
        }
        if data.is_null() {
            return E_POINTER;
        }
        let mut buf = [0u8; 64 * 1024];
        let mut done = 0;
        while done < count {
            let size = ((count - done) as usize).min(buf.len());
            let n = match self.read(&mut buf[..size]) {
                Ok(0) => return S_FALSE,
                Ok(n) => n,
                Err(err) => return err.code(),
            };
            // 调用者提供 count 字节可写的 COM 缓冲区，初始内容可以未初始化。
            unsafe {
                data.cast::<u8>()
                    .add(done as usize)
                    .copy_from_nonoverlapping(buf.as_ptr(), n)
            };
            done += n as u32;
            if !read.is_null() {
                unsafe { read.write(done) };
            }
        }
        S_OK
    }
    fn Write(&self, _: *const c_void, _: u32, written: *mut u32) -> HRESULT {
        if !written.is_null() {
            unsafe { written.write(0) };
        }
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for RemoteStream_Impl {
    fn Seek(&self, delta: i64, origin: STREAM_SEEK, out: *mut u64) -> WinResult<()> {
        let base = match origin {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => self.position.get(),
            STREAM_SEEK_END => self.content.item().entry.size,
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        let position = base.checked_add_signed(delta).ok_or(STG_E_SEEKERROR)?;
        self.position.set(position);
        if !out.is_null() {
            unsafe { out.write(position) };
        }
        Ok(())
    }
    fn CopyTo(
        &self,
        target: Ref<IStream>,
        count: u64,
        read: *mut u64,
        written: *mut u64,
    ) -> WinResult<()> {
        let target = target.as_ref().ok_or(E_POINTER)?;
        let mut buf = [0u8; 64 * 1024];
        let mut done = 0;
        if !read.is_null() {
            unsafe { read.write(0) };
        }
        if !written.is_null() {
            unsafe { written.write(0) };
        }
        while done < count {
            let size = (count - done).min(buf.len() as u64) as usize;
            let n = self.read(&mut buf[..size])?;
            if n == 0 {
                break;
            }
            if !read.is_null() {
                unsafe { read.write(done + n as u64) };
            }
            let mut out = 0;
            unsafe { target.Write(buf.as_ptr().cast(), n as u32, Some(&mut out)) }.ok()?;
            done += out as u64;
            if !written.is_null() {
                unsafe { written.write(done) };
            }
            if n != out as usize {
                return Err(STG_E_WRITEFAULT.into());
            }
        }
        Ok(())
    }
    fn Stat(&self, stat: *mut STATSTG, flags: &STATFLAG) -> WinResult<()> {
        if stat.is_null() {
            return Err(E_POINTER.into());
        }
        let item = self.content.item();
        let name = if flags.0 & STATFLAG_NONAME.0 == 0 {
            unsafe { SHStrDupW(&HSTRING::from(&item.name))? }
        } else {
            Default::default()
        };
        unsafe {
            stat.write(STATSTG {
                pwcsName: name,
                r#type: STGTY_STREAM.0 as u32,
                cbSize: item.entry.size,
                grfMode: STGM_READ,
                ..Default::default()
            });
        }
        Ok(())
    }
    fn Clone(&self) -> WinResult<IStream> {
        Ok(RemoteStream {
            content: self.content.clone(),
            position: self.position.clone(),
        }
        .into())
    }
    fn SetSize(&self, _: u64) -> WinResult<()> {
        Err(STG_E_ACCESSDENIED.into())
    }
    fn Commit(&self, _: &STGC) -> WinResult<()> {
        Ok(())
    }
    fn Revert(&self) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }
    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> WinResult<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }
    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> WinResult<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }
}
