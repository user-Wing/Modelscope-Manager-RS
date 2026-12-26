//! 由独立 STA 提供虚拟文件。系统只看到相对文件名、属性和按需读取的 IStream。
mod stream;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use manager_transfers::{Job, Queue, Status};
use modelscope_client::{FileEntry, Repo};
use std::{
    cell::Cell,
    collections::{BTreeMap, HashSet},
    mem::ManuallyDrop,
    path::Path,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};
use windows::{
    Win32::{
        Foundation::*,
        Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL},
        System::{
            Com::*,
            DataExchange::{GetClipboardOwner, RegisterClipboardFormatW},
            Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::{DROPEFFECT_COPY, OleInitialize, OleSetClipboard, OleUninitialize},
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{BOOL, HRESULT, Interface, Ref, Result as WinResult, implement},
};

pub struct Clipboard {
    owner: usize,
    revoked: Arc<AtomicBool>,
}

impl Clipboard {
    pub fn is_current(&self) -> bool {
        !self.revoked.load(Ordering::Acquire)
            && unsafe { GetClipboardOwner() }.is_ok_and(|w| w.0 as usize == self.owner)
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        self.revoked.store(true, Ordering::Release);
    }
}

// windows 的 Result<()> 包装会将 S_FALSE 和 S_OK 都映射成 Ok(())。
#[link(name = "ole32")]
unsafe extern "system" {
    fn OleIsCurrentClipboard(object: *mut std::ffi::c_void) -> HRESULT;
}

fn queued(queue: Queue, account: String, repo: Repo, items: Vec<Item>) -> Rc<Batch> {
    Rc::new(Batch {
        items,
        download: Box::new(move |entry, path| {
            let job = Job::download(
                &account,
                &repo.kind,
                &repo.id,
                &entry.path,
                path,
                entry.size,
                &entry.sha256,
            );
            let id = queue.enqueue(job)?;
            loop {
                match queue.job(id).context("粘贴任务已移除")?.status {
                    Status::Completed => {
                        // 此路径只在读取期间有效，避免留下指向已清理文件的下载记录。
                        let _ = queue.remove(id);
                        return Ok(());
                    }
                    Status::Cancelled | Status::Failed => {
                        anyhow::bail!("粘贴下载已中止")
                    }
                    _ => pump(),
                }
            }
        }),
    })
}

pub fn copy(
    queue: Queue,
    account: &str,
    repo: &Repo,
    entries: &[FileEntry],
    selected: &[String],
) -> Result<Clipboard> {
    let items = selection(entries, selected)?;
    let (account, repo) = (account.to_owned(), repo.clone());
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("Explorer clipboard".into())
        .spawn(move || {
            let start = || -> Result<()> {
                unsafe { OleInitialize(None)? };
                let _ole = Ole;
                let formats = Formats::register()?;
                let batch = queued(queue, account, repo, items);
                let live = Rc::downgrade(&batch);
                let revoked = Arc::new(AtomicBool::new(false));
                let object = VirtualFiles::object(batch, formats, revoked.clone());
                unsafe { OleSetClipboard(&object)? };
                let owner = unsafe { GetClipboardOwner()? }.0 as usize;
                ensure!(
                    unsafe { OleIsCurrentClipboard(object.as_raw()) } == S_OK,
                    "剪贴板已被其他程序替换"
                );
                let _ = tx.send(Ok(Clipboard {
                    owner,
                    revoked: revoked.clone(),
                }));
                while unsafe { OleIsCurrentClipboard(object.as_raw()) } == S_OK {
                    if revoked.load(Ordering::Acquire) && unsafe { OleSetClipboard(None) }.is_ok() {
                        break;
                    }
                    pump();
                }
                revoked.store(true, Ordering::Release);
                // OLE 持有数据对象。替换剪贴板后，已经交给资源管理器的流仍须可读。
                drop(object);
                while live.strong_count() > 0 {
                    pump();
                }
                Ok(())
            };
            if let Err(err) = start() {
                let _ = tx.send(Err(err));
            }
        })?;
    rx.recv()?
}

struct Ole;
impl Drop for Ole {
    fn drop(&mut self) {
        unsafe { OleUninitialize() }
    }
}

fn pump() {
    unsafe {
        MsgWaitForMultipleObjectsEx(None, 100, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

struct Item {
    name: String,
    entry: FileEntry,
}

fn valid_component(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(
        stem.as_str(),
        "AUX" | "CON" | "PRN" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| {
            n.chars().count() == 1
                && n.starts_with([
                    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '¹', '²', '³',
                ])
        });
    !device
        && !name.is_empty()
        && !name.ends_with(['.', ' '])
        && !name.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control)
        && name.encode_utf16().count() <= 255
}

// 取已选最外层的路径，补全缺失的目录条目。按相对名称排序可保证父目录在前。
fn selection(entries: &[FileEntry], selected: &[String]) -> Result<Vec<Item>> {
    let roots: HashSet<&str> = selected.iter().map(String::as_str).collect();
    let mut matched = HashSet::new();
    let mut items = BTreeMap::<String, Item>::new();
    for entry in entries {
        let path = entry.path.as_str();
        let mut root = None;
        for end in path.match_indices('/').map(|(i, _)| i).chain([path.len()]) {
            if roots.contains(&path[..end]) {
                matched.insert(&path[..end]);
                root.get_or_insert(&path[..end]);
            }
        }
        let Some(root) = root else { continue };
        ensure!(
            !path
                .split('/')
                .any(|s| matches!(s, "" | "." | "..") || s.contains('\\')),
            "无效远端路径 {path}"
        );
        let start = root.rfind('/').map_or(0, |n| n + 1);
        let relative = &path[start..];
        ensure!(
            relative.encode_utf16().count() < 260,
            "资源管理器粘贴路径过长 {relative}"
        );
        ensure!(
            relative.split('/').all(valid_component),
            "无效的 Windows 文件名 {relative}"
        );
        for end in relative
            .match_indices('/')
            .map(|(i, _)| i)
            .chain([relative.len()])
        {
            let name = relative[..end].replace('/', "\\");
            let key = name.to_uppercase();
            let remote = &path[..start + end];
            let is_dir = end < relative.len() || entry.is_dir;
            if let Some(prev) = items.get(&key) {
                ensure!(
                    prev.entry.path == remote && prev.entry.is_dir == is_dir,
                    "目标名称冲突 {name}"
                );
            } else {
                let entry = if is_dir {
                    FileEntry {
                        path: remote.to_owned(),
                        is_dir: true,
                        ..Default::default()
                    }
                } else {
                    entry.clone()
                };
                items.insert(key, Item { name, entry });
            }
        }
    }
    ensure!(
        !items.is_empty() && matched.len() == roots.len(),
        "所选文件不存在"
    );
    ensure!(items.len() <= i32::MAX as usize, "所选文件过多");
    Ok(items.into_values().collect())
}

type Download = dyn Fn(&FileEntry, &Path) -> Result<()>;
struct Batch {
    items: Vec<Item>,
    download: Box<Download>,
}

#[derive(Clone, Copy)]
struct Formats {
    descriptor: u16,
    contents: u16,
    effect: u16,
}
impl Formats {
    fn register() -> Result<Self> {
        let register = |name| -> Result<u16> {
            let id = unsafe { RegisterClipboardFormatW(name) };
            ensure!(id != 0, "注册剪贴板格式失败");
            Ok(id.try_into()?)
        };
        Ok(Self {
            descriptor: register(CFSTR_FILEDESCRIPTORW)?,
            contents: register(CFSTR_FILECONTENTS)?,
            effect: register(CFSTR_PREFERREDDROPEFFECT)?,
        })
    }

    fn format(self, id: u16, index: i32) -> FORMATETC {
        FORMATETC {
            cfFormat: id,
            lindex: index,
            dwAspect: DVASPECT_CONTENT.0,
            tymed: if id == self.contents {
                TYMED_ISTREAM
            } else {
                TYMED_HGLOBAL
            }
            .0 as u32,
            ..Default::default()
        }
    }
}

// FILEGROUPDESCRIPTORW 是一个 DWORD 和紧跟其后的连续 FILEDESCRIPTORW。
// 成功时 HGLOBAL 所有权转交给调用者，由 ReleaseStgMedium 释放。
fn global(value: u32, files: &[Item]) -> WinResult<STGMEDIUM> {
    let size = files
        .len()
        .checked_mul(size_of::<FILEDESCRIPTORW>())
        .and_then(|n| n.checked_add(size_of::<u32>()))
        .ok_or(E_OUTOFMEMORY)?;
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size)?;
        let ptr = GlobalLock(mem).cast::<u32>();
        if ptr.is_null() {
            let _ = GlobalFree(Some(mem));
            return Err(E_OUTOFMEMORY.into());
        }
        ptr.write(value);
        let first = ptr.add(1).cast::<FILEDESCRIPTORW>();
        for (i, item) in files.iter().enumerate() {
            let mut name = [0u16; 260];
            for (out, ch) in name.iter_mut().zip(item.name.encode_utf16()) {
                *out = ch;
            }
            let e = &item.entry;
            first.add(i).write_unaligned(FILEDESCRIPTORW {
                dwFlags: (FD_ATTRIBUTES.0 | FD_PROGRESSUI.0 | FD_UNICODE.0 | FD_FILESIZE.0) as u32,
                dwFileAttributes: if e.is_dir {
                    FILE_ATTRIBUTE_DIRECTORY
                } else {
                    FILE_ATTRIBUTE_NORMAL
                }
                .0,
                nFileSizeHigh: (e.size >> 32) as u32,
                nFileSizeLow: e.size as u32,
                cFileName: name,
                ..Default::default()
            });
        }
        let _ = GlobalUnlock(mem);
        Ok(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: mem },
            ..Default::default()
        })
    }
}

// 两个对象都持有 Rc/Cell，必须由 COM 封送回所属 STA。
#[implement(IDataObject, IDataObjectAsyncCapability, Agile = false)]
struct VirtualFiles {
    batch: Rc<Batch>,
    formats: Formats,
    revoked: Arc<AtomicBool>,
    asynchronous: Cell<bool>,
    running: Cell<bool>,
}
impl VirtualFiles {
    fn object(batch: Rc<Batch>, formats: Formats, revoked: Arc<AtomicBool>) -> IDataObject {
        Self {
            batch,
            formats,
            revoked,
            asynchronous: Cell::new(true),
            running: Cell::new(false),
        }
        .into()
    }
}

impl IDataObject_Impl for VirtualFiles_Impl {
    fn QueryGetData(&self, format: *const FORMATETC) -> HRESULT {
        if self.revoked.load(Ordering::Acquire) {
            return E_ABORT;
        }
        let Some(f) = (unsafe { format.as_ref() }) else {
            return E_POINTER;
        };
        let ids = self.formats;
        if ![ids.descriptor, ids.contents, ids.effect].contains(&f.cfFormat) {
            return DV_E_FORMATETC;
        }
        if f.dwAspect != DVASPECT_CONTENT.0 {
            return DV_E_DVASPECT;
        }
        if f.tymed & ids.format(f.cfFormat, f.lindex).tymed == 0 {
            return DV_E_TYMED;
        }
        if f.lindex != -1
            && (f.cfFormat != ids.contents
                || self
                    .batch
                    .items
                    .get(f.lindex as usize)
                    .is_none_or(|i| i.entry.is_dir))
        {
            return DV_E_LINDEX;
        }
        S_OK
    }

    fn GetData(&self, format: *const FORMATETC) -> WinResult<STGMEDIUM> {
        self.QueryGetData(format).ok()?;
        let f = unsafe { &*format };
        if f.cfFormat == self.formats.descriptor {
            return global(self.batch.items.len() as u32, &self.batch.items);
        }
        if f.cfFormat == self.formats.effect {
            return global(DROPEFFECT_COPY.0, &[]);
        }
        let index = usize::try_from(f.lindex).map_err(|_| DV_E_LINDEX)?;
        let stream = stream::open(self.batch.clone(), index);
        Ok(STGMEDIUM {
            tymed: TYMED_ISTREAM.0 as u32,
            u: STGMEDIUM_0 {
                pstm: ManuallyDrop::new(Some(stream)),
            },
            ..Default::default()
        })
    }

    fn EnumFormatEtc(&self, direction: u32) -> WinResult<IEnumFORMATETC> {
        if direction != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        let ids = self.formats;
        unsafe {
            SHCreateStdEnumFmtEtc(&[
                ids.format(ids.descriptor, -1),
                ids.format(ids.contents, -1),
                ids.format(ids.effect, -1),
            ])
        }
    }
    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, out: *mut FORMATETC) -> HRESULT {
        if out.is_null() {
            return E_POINTER;
        }
        unsafe { (*out).ptd = std::ptr::null_mut() };
        DATA_S_SAMEFORMATETC
    }
    fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }
    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<IAdviseSink>) -> WinResult<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
    fn DUnadvise(&self, _: u32) -> WinResult<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
    fn EnumDAdvise(&self) -> WinResult<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

impl IDataObjectAsyncCapability_Impl for VirtualFiles_Impl {
    fn SetAsyncMode(&self, enabled: BOOL) -> WinResult<()> {
        self.asynchronous.set(enabled.as_bool());
        Ok(())
    }
    fn GetAsyncMode(&self) -> WinResult<BOOL> {
        Ok(self.asynchronous.get().into())
    }
    fn StartOperation(&self, _: Ref<IBindCtx>) -> WinResult<()> {
        self.running.set(true);
        Ok(())
    }
    fn InOperation(&self) -> WinResult<BOOL> {
        Ok(self.running.get().into())
    }
    fn EndOperation(&self, _: HRESULT, _: Ref<IBindCtx>, _: u32) -> WinResult<()> {
        self.running.set(false);
        Ok(())
    }
}
