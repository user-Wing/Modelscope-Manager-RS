# ModelScope Manager 项目开发手册

本文沿用 1.x 项目手册的维护范围，按 2.1.1 的 Rust 工作区更新。安装、快捷键和迁移步骤见 [README](README.md)，版本沿革见 [Changelog](Changelog.md)。

## 目标与运行环境

管理器面向 Windows x64 和 Linux x86_64 上的 ModelScope 模型和数据集。常用工作包括管理多个账户、大文件传输、仓库内整理文件、按名称搜索、备份、图床、WebDAV 与 AList 映射。Windows 程序、内置工具和运行数据可以放在同一个可写目录。账户凭据由当前 Windows 用户保护，复制整个目录到别的设备后需要重新登录。

Windows 入口是 `modelscope-manager.exe`。开发环境使用 Rust 2024 edition、MSVC、Windows SDK 和 Cargo。主程序没有 Python、Qt、WebView2 运行时依赖。迁移旧版时只读取用户选定的 1.x 数据目录。

Linux 入口为 `modelscope-manager`。使用 Rust 1.101、Cargo、C/C++ 工具链、pkg-config、CMake、libfontconfig、libwayland、libxkbcommon-x11、libxcb、libssl、libasound 及对应开发包。运行 `bash scripts/package-linux.sh`，在 `dist/` 输出 x86_64 压缩包和校验文件。测试下载器时请将脚本校验后的 aria2-next 和 7zz 放在 `embedded-tools/aria2-next/aria2-next` 和 `embedded-tools/7zip/7zz`，并在临时桌面会话中解锁测试密钥环。离线 FFmpeg 解包测试使用环境变量 `FFMPEG_LINUX_ARCHIVE` 指向本地 tar.xz 文件。

`src/system_linux.rs` 负责自启和进程资源统计，`src/tray/linux.rs` 提供 StatusNotifier 菜单。Linux 数据目录遵循 XDG 约定。凭据通过 `crates/transfers/src/secret.rs` 使用 Secret Service 的随机密钥，以 AES-256-GCM 分别保护登录信息和敏感传输链接。密钥环不可用时拒绝保存敏感数据。

## 从 1.x 查找对应代码

| 1.x 职责或模块 | 2.1.1 位置 | 维护要点 |
|---|---|---|
| `main.py`、`app.py`、`page_shell.py` | `src/main.rs`、`src/view.rs` | GPUI Kit 初始化、窗口、导航、状态更新和后台任务 |
| 仓库浏览、账户与远端操作 | `src/actions.rs`、`src/address.rs`、`src/drag.rs`、`src/file_clipboard.rs` | 路径相对仓库根目录。点击路径直接跳转，点击留白原位编辑 |
| `main_repository_search.py` | `src/search.rs`、`src/data.rs` | 进入搜索页时取本地索引，输入变化时在后台过滤，放弃过期结果 |
| 全量索引 | `src/index.rs`、`src/data.rs`、`crates/modelscope-client/src/dates.rs` | 提交版本检查、并发读取分页、按仓库原子写入、保留失败仓库的旧记录 |
| 关闭提示与后台运行 | `src/tray.rs`、`src/tray/native.rs` | 主窗口关闭确认、托盘消息、还原窗口、停止服务 |
| SDK、登录和文件操作 | `crates/modelscope-client/src/` | Token 鉴权、HTTP 分页、普通上传、LFS、Git 元数据提交及提交时间 |
| 传输、历史、限速和备份 | `src/transfer_view.rs`、`crates/transfers/src/` | 任务入队、暂停恢复、速度统计、按状态过滤、旧任务导入及同名文件处理 |
| 图床、Typora、AVIF | `src/images.rs`、`src/images/page/`、`crates/transfers/src/avif.rs` | 目标和编码分别使用独立窗口，保存前编辑草稿。CLI 与窗口共用编码参数 |
| WebDAV、AList、驱动器和工具 | `src/dav.rs`、`src/dav/overview/`、`crates/integrations/src/` | 由本地配置与已挂载盘符生成总路径树。权限和路径规则与网关共享，密码按钮仅切换新输入的可见性 |
| 外部播放器 | `src/settings/players.rs`、`src/data.rs`、`src/actions.rs` | `external_players` 保存名称与路径，`player` 保存默认程序。兼容 1.x INI 及单路径配置，右键临时选择保留默认值 |
| 皮肤、设置、资源监控和更新 | `src/settings.rs`、`src/skin.rs`、`src/system.rs`、`src/update.rs` | 原位编辑、主题映射、Windows 资源、开机启动与白名单升级 |
| 文件预览和资源管理器下载 | `src/preview.rs`、`src/shell_clipboard.rs`、`src/shell_clipboard/stream.rs` | 图片校验与解码，Windows OLE 虚拟文件及按需流读取 |
| 存储分析、重复项与健康提示 | `src/insight.rs`（analyze）、`src/insight_view.rs` | 仅从本地索引读取，不重复下载远端；重复清理只处理可写账户仓库 |
| 版本、快照与历史恢复 | `src/insight.rs`（ops/snapshots）、`src/insight_view.rs`、`crates/modelscope-client/src/copy.rs` | 本地书签及远端信息分别加载，按挂载与提交 ID 命中缓存。双栏独立搜索，恢复为覆盖当前文件的新提交 |
| 批量重命名、回收站 | `src/insight.rs`（计划）、`src/insight_view.rs`（动作/页面）、`src/file_clipboard.rs` | 所有计划先校验冲突，移入回收站与重命名只移动引用，不传正文 |
| 目录比较 | `src/compare.rs`、`src/compare/` | 两侧独立选择本地或云端目录，按相对路径对齐。预览和执行共用同一份计划 |
| 批量上传与大文件续传 | `crates/modelscope-client/src/resumable.rs`、`crates/transfers/src/task.rs` | ≤4 MiB 小文件共享批次（100 动作/提交）；≥64 MiB 先尝试 `resumable_multipart`，状态在 `data/mp/`，服务端不支持时回退单次 PUT |
| 在线播放媒体代理 | `crates/integrations/src/tools.rs`（`start_media_proxy`）、`src/actions.rs`（`play_with`） | 仅 127.0.0.1、随机路径令牌；上游 200 部分响应与 206 都规范成 206；每请求一线程 |
| 压缩包成员提取 | `crates/integrations/src/archive.rs`（`extract_archive_members`）、`src/actions.rs`（`archive-extract`） | TAR 用 Range 直接读取成员；ZIP/7z/ISO/gz/xz 流式下载一次后用内置 7-Zip `e -so` 输出 |
| 内置 Web 管理端 | `src/webui.rs`、`assets/webui.html` | 默认 `127.0.0.1:9871`，页面内嵌随机 `X-MSM-Token`；下载经媒体代理，浏览器 Web Worker 并发 Range 分片后合并 |

窗口由 GPUI 主线程维护。HTTP、Git、编码和磁盘操作交给后台任务。系统选择器使用 `AsyncFileDialog` 和 `Manager::choose`，待返回结果后再更新视图。在 GPUI 点击回调中同步打开原生对话框，会让系统消息循环重入正在借用的应用状态。页面切换和仓库刷新时应校验请求所属的仓库与视图，避免旧结果替换当前文件列表。导航页的皮肤编号：-1 关于、0 设置、1 资源、2 搜索、3 传输、4 备份、5 图床、6 WebDAV、7 存储分析、8 版本与快照、9 目录比较、10 操作与回收站。

配色由 `src/view.rs` 的 `Palette` 计算并同步到 GPUI Kit。暗色与浅色分别核对正文、次要文字、强调色及按钮前景对比度。仓库选中行与图床编码选项的测试在鼠标移开后检查实际绘制结果。页面、弹窗在非测试构建中使用 `gpui_kit::base::animation::EffectTransition` 的淡入/上移动画；`ui_tests` 的精确像素断言因此不包裹动画层。

默认主题从 `assets/default-skin.ini` 编译进程序，不包含背景图片。用户保存的 `data/skin/default/skin.ini` 优先，旧版 `current` 目录仍可用。打开主题下拉列表时读取各个目录的名称，按文件夹区分同名主题，选中后才加载对应背景和颜色。页面映射 `页码#亮度` 可追加第三段 `#背景可见度`（0–100）；`Skin::background` 返回 `Backdrop { path, brightness, visibility }`，渲染时用 visible 降低遮罩不透明度（下限 0.30）。设置校验允许页码 -1..=10。

## 仓库一致性

- 只读公共池和已登录的账户分别维护挂载。只读入口禁用写入。写操作由平台根据 Token 与仓库授权判定，管理器不保存网页登录会话。
- 文件路径区分大小写。多选复制、剪切粘贴和拖放均使用同仓库批量提交。目标已存在、目标处于所选目录内或源路径缺失时拒绝提交。Git 不保存空目录。
- 2.1 的 `change_files` 接受任意文件级源/目标对（重命名、回收站、恢复共用）：LFS 文件直接提交 create/delete；混合或普通 Git 文件走 `blob:none` 树重写。目标路径必须不存在。`copy_entries_to` 用于跨仓库与旧版本覆盖：目标已有 LFS 对象直接复用，缺失对象流式上传，提交后轮询树接口直到目标大小与 SHA-256 校验通过；移动操作只在校验通过后删除源文件。
- 纯 LFS 操作复用 SHA-256 对应的已有对象。普通文件及混合目录用 Git 的 `blob:none` 获取提交和树，生成新的树与提交。删除通过 OpenAPI 按路径提交，每批最多 100 个文件。跨批次删除可能部分成功。
- `list_files` 供路径校验等快速操作使用。`list_files_with_dates` 供管理器、索引和网关使用。时间统一存成 UTC RFC 3339，界面按本地时区显示。大仓库缺时间时尝试从有限的 Git 历史和目录列表补齐，目录聚合子文件日期。缺失日期在界面显示为横线，网关不编造时间。
- WebDAV 和 AList 共享虚拟目录树。网关按挂载身份核对 master 提交，匹配后只读复用 SQLite 快照，15 秒后复查版本，网关内写操作会使相关缓存失效。自定义映射默认只读。私有文件的凭据不得进入播放器参数、日志、剪贴板或公开链接。
- 全量更新按账户、仓库类型和仓库 ID 分组。同组挂载共用远端请求，其他账户单独校验。服务端可确认版本时，按同一次提交并行请求数据集分页。先在内存中合并检查，再将列表和版本号写入同一 SQLite 事务。更新失败时保留旧数据并继续处理其他仓库。当前版本未变化时使用缓存，按 F5 可重试该仓库缺失的提交时间。

## 传输和本地状态

传输列表按任务状态筛选。暂停保留原任务，失败或取消后重试另建任务，保留原始记录。正在进行的任务会自动离开该页并进入历史。任务的启动参数、传输用时、速度和错误保存在本地。旧版历史缺失的字段标为未记录。向已有远端路径上传会更新内容，请注意它与复制、移动时的同名保护不同。

| 相对路径 | 内容 |
|---|---|
| `data/manager-rs.json` | 账户、加密凭据、挂载、标签、设置、图床和备份目标 |
| `data/index.sqlite3` | 以账户、仓库类型、仓库 ID 与挂载根路径隔离的文件索引 |
| `data/transfers.sqlite3`、`data/aria2_state/` | 任务、历史及下载断点 |
| `data/operations.sqlite3` | 操作日志（可撤销的批量改名/移动）、回收站批次与本地快照书签；不含令牌 |
| `data/mp/` | 大文件可恢复上传会话（上传令牌、分片大小、总分片数；不含 ModelScope 账户令牌） |
| `data/skin/`、`data/image_cache/`、`data/previews/` | 皮肤、图床文件和图片预览 |
| `embedded-tools/` | 随包的 aria2-next 3.1.5、7-Zip Zstandard 和用户按需安装的工具 |

分时限速表格在 `src/settings/schedule.rs`，保留原 INI 格式。每行由开始、结束时间和上下行限速组成，按本地时间每天执行。后面的时段优先，支持跨午夜。关闭设置 `close_behavior` 兼容 `ask`、`tray` 和 `close` 三种值，退出前再次检查活动任务。

默认开启 `trash_enabled`，资源管理页删除的文件移入仓库内 `trash_root`（默认 `.manager-trash`）下的 `日期/任务UUID/原路径`，操作日志和回收站共用同一 SQLite。高级搜索在 `src/search.rs` 的 `parse_query` 中解析，未知 `xxx:` 前缀仍按普通名称处理。

目录比较固定两侧的提交版本，复用同一挂载、同一提交的索引。大小不同直接标为差异，同大小文件用 Git 对象 ID 或 SHA-256 比较，依据不足时标为待校验。内容校验按需流式读取。写入前复查提交和本地文件状态，移动前核对目标内容。比较页独立使用所选根目录下的 `.manager-trash`（云端）和 `.msm-recycle`（本地），避免越过比较范围。镜像和更新不会处理忽略、排除或筛选范围外的文件。

Windows 使用系统 DPAPI 保护 Token。旧版 `manager.sqlite3`、`settings.ini`、公共池、皮肤和历史由导入流程处理。不要分发账户目录、预览、临时文件或传输数据库。恢复或导入前保留原目录。

## 外部工具和故障排查

| 症状 | 检查方向 |
|---|---|
| 普通文件移动失败 | 检查仓库权限、Git 安装及服务端过滤能力。移动不自动下载正文重传 |
| 文件时间或索引缺失 | 先按 F5 刷新当前仓库，或点击更新索引。服务端未提供日期时可用 Git 补查 |
| 资源管理器粘贴中断 | 确认管理器仍在运行、剪贴板未被替换、临时磁盘空间充足，检查 Windows 名称与路径限制 |
| AVIF 转换或播放器启动失败 | FFmpeg 需要 libaom-av1 与 AVIF 封装器，单文件 VS-Player 还需要共享 DLL。插件页可安装 FFmpeg |
| 网络驱动器连接失败 | 检查 WebClient、监听地址和端口。固定磁盘方式需要 rclone 与 WinFsp |
| AList 无法读取目录 | 检查监听地址是否可从 AList 所在机器或容器访问。AList V3 使用服务根地址，WebDAV 使用 `/dav/` |

## 验证与交付

```powershell
cargo fmt --all --check
cargo check --locked --workspace --all-targets
cargo test --locked --workspace -- --include-ignored
cargo test --release --locked --workspace -- --include-ignored
.\scripts\package.ps1
.\scripts\test-package.ps1
.\scripts\test-dialogs.ps1
```

2.1 的客户端实测示例独立于常规测试。通过进程环境提供 `MS_PROBE_TOKEN`，用 `MS_PROBE_DATASET` 和 `MS_PROBE_PEER` 指定本人拥有的两个不同测试数据集（`owner/name`）。`crates/modelscope-client/examples/live_mechanisms.rs` 仅在它们的 `test/` 下验证 Git/LFS 移动、回收站往返、跨仓库复用、旧版本恢复并清理本次创建的文件。`archive_probe` 和 `media_probe` 使用第一个数据集。分片上传在服务端拒绝初始化时回退到单次 PUT。标签创建和仓库级删除没有接入界面。

追加 live 示例：`manager-integrations --example media_probe`（上传 test/ 测试 MP4、验证 Range 206 并调用 VS-Player）、`--example archive_probe`（上传 test/ 的 TAR/ZIP，列目录并提取校验后清理）。WebUI 有 `webui_serves_authenticated_api` 测试覆盖启动、401 拒绝、状态与任务接口。

调试测试包含 GPUI 模拟窗口、键鼠、拖放与剪贴板数据对象测试。`test-dialogs.ps1` 需在可交互的 Windows 桌面运行，使用临时空配置和独立进程验证原生对话框选择与取消、关闭提示、托盘隐藏、双击消息恢复及退出。带 `--include-ignored` 的验证需要访问公开仓库并在 PATH 中提供 FFmpeg 和 ffprobe。日常自动化不写入真实远端仓库。

版本号由根 `Cargo.toml` 提供，Windows 文件版本资源在 `manager.rc`。打包文件清单位于 `scripts/test-package.ps1`，同步维护 `src/update.rs` 的升级白名单。便携包包含 README、项目手册、更新日志和许可文件。发布前检查 x64 架构、各文件摘要及归档 SHA-256。更新源为公开数据集 `ARXChem/Software-List` 下的 `ModelScope-Manager/`，安装需要用户确认。
