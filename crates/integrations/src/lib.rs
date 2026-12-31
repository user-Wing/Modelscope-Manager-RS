//! Platform integrations shared by the desktop UI and command line.

mod tools;
pub use tools::{
    Plugin, find_ffmpeg, install_plugin, is_executable, play, start_download_proxy,
    start_media_proxy,
};
mod archive;
pub use archive::{archive_entries, extract_archive_members};
mod gateway;
mod tree;
pub use gateway::{DavConfig, Gateway, encode_path as encode_dav_path};
pub use tree::{DavMapping, DavMount, DavSource, dav_source_path};
#[cfg(windows)]
mod drive;
#[cfg(windows)]
pub use drive::{Drive, prepare_webclient};

// The shared gateway overview accepts a list of drives. Only Windows can create one.
#[cfg(not(windows))]
pub enum Drive {}
#[cfg(not(windows))]
impl Drive {
    pub fn virtual_path(&self) -> String {
        match *self {}
    }
}
