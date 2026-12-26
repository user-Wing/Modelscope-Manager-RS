//! Windows integrations shared by the desktop UI and command line.

mod tools;
pub use tools::{Plugin, install_plugin, play};
mod archive;
pub use archive::archive_entries;
mod gateway;
mod tree;
pub use gateway::{DavConfig, Gateway, encode_path as encode_dav_path};
pub use tree::{DavMapping, DavMount, DavSource, dav_source_path};
mod drive;
pub use drive::{Drive, prepare_webclient};
