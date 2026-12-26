# 第三方组件及许可

ModelScope Manager 本身采用 [GPL-3.0-only](LICENSE)。以下组件由各自的作者维护，受各自的许可条款约束。重新分发时请保留相关许可、版权和来源信息。

## Rust 和界面资源

[Windows x86_64 依赖清单与许可全文](licenses/RUST-DEPENDENCIES.txt) 由本项目的 `Cargo.lock` 和实际 Windows 构建的常规依赖树整理，包含过程宏。清单列出版本、许可证表达式、许可文本编号与每个包的来源。相同文本只存一份。部分包未单独附带许可证文件，依照包的许可证声明补入标准条款或上游项目文本。SHA-256 校验使用 RustCrypto 的 `sha2`。

| 组件 | 版本 | 许可与来源 |
|---|---|---|
| GPUI | 0.3.0 | [Zed Industries](https://github.com/zed-industries/zed/tree/main/crates/gpui)，Apache-2.0 |
| GPUI Kit、GPUI Base、GPUI Component | 1.1.0 | [Longbridge](https://github.com/longbridge/gpui-kit/tree/v1.1.0)，Apache-2.0 |
| Lucide 图标 | 随 gpui-kit-assets 1.1.0 | [Lucide](https://lucide.dev/license)，ISC 及 Feather 图标的 MIT，见清单中 LICENSE-LUCIDE |
| reqwest | 0.12.28 | [reqwest](https://github.com/seanmonstar/reqwest)，MIT 或 Apache-2.0 |
| rustls | 0.23.49 | [rustls](https://github.com/rustls/rustls)，Apache-2.0、ISC 或 MIT |
| rusqlite | 0.37.0 | [rusqlite](https://github.com/rusqlite/rusqlite)，MIT。内嵌 [SQLite](https://sqlite.org/copyright.html) 采用公共领域授权 |
| image | 0.25.10 | [image-rs](https://github.com/image-rs/image)，MIT 或 Apache-2.0 |
| option-ext | 0.2.0 | MPL-2.0，可获取[原始源代码](https://crates.io/api/v1/crates/option-ext/0.2.0/download) |

`modelscope-client` 是独立 Rust 实现，参照官方 [ModelScope Hub SDK](https://github.com/modelscope/modelscope_hub/tree/v0.7.3) 的接口行为。程序无需 Python SDK。

## 独立运行的随附程序

### aria2-next 3.1.5

Copyright © 2006, 2019 Tatsuhiro Tsujikawa  
Copyright © 2026 aria2-next contributors

Windows x86_64 版本按 GPL-2.0-or-later 发布。随附 [COPYING](embedded-tools/aria2-next/COPYING)、[来源和校验信息](embedded-tools/aria2-next/README.md)。[对应版本源码和构建说明](https://github.com/AnInsomniacy/aria2-next/tree/v3.1.5) 及 [源码归档](https://github.com/AnInsomniacy/aria2-next/archive/refs/tags/v3.1.5.tar.gz) 可从上游取得。

### 7-Zip Zstandard 26.02 ZS v1.5.7 R1

Copyright © 1999–2026 Igor Pavlov, 2016– Tino Reichardt, 2022– Sergey G. Brester

随附 7z.exe 与 7z.dll。主体采用 [LGPL-2.1-or-later](licenses/LGPL-2.1.txt)，部分代码另含 unRAR 使用限制和 BSD 条款。请参阅[发行版许可及版权声明](embedded-tools/7zip-zstd/License.txt)、[对应版本源码](https://github.com/mcmilk/7-Zip-zstd/tree/v26.02-v1.5.7-R1) 和 [源码归档](https://github.com/mcmilk/7-Zip-zstd/archive/refs/tags/v26.02-v1.5.7-R1.tar.gz)。

分发二进制文件时，分发者应按相应许可证向接收者提供对应源代码和构建材料。上述上游链接便于定位版本。

## 外部工具

Git for Windows、FFmpeg、VS-Player、rclone、WinFsp 及其他外部播放器由用户另行安装或按需获取，不随基础包再分发。单文件版 VS-Player 和 FFmpeg 来自 [ARXChem/Software-List](https://modelscope.cn/datasets/ARXChem/Software-List) 中的 `VS-GUI/` 和 `ffmpeg/` 目录。其可执行文件与插件分别受所在项目及具体构建的许可条款约束。
