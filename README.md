# ModelScope Manager 2.0.1

![源码版本 2.0.1](https://img.shields.io/badge/source-2.0.1-blue) ![Platform](https://img.shields.io/badge/platform-cross-platform) ![GPL-3.0](https://img.shields.io/badge/license-GPLv3-green)

面向 Windows x64 和 Linux x86_64 的 ModelScope 模型与数据集管理器。使用 Rust、GPUI Kit 1.1.0 和独立的 ModelScope HTTP 客户端。GPL-3.0-only。

[项目开发手册](Project.md) · [更新日志与 1.x 发布记录](Changelog.md)

## 开始使用

**Windows**　解压完整便携包，双击 `modelscope-manager.exe`。请保留同级 `embedded-tools` 目录。程序使用系统图形驱动，不需要安装 Python、Qt、WebView2 或 Rust。请将便携包解压到当前用户有写入权限的目录。如果系统缺少 VCRUNTIME140.dll，请安装微软 [Visual C++ x64 运行库](https://aka.ms/vs/17/release/vc_redist.x64.exe)。

**Linux**　在可写目录保留完整包结构，运行以下命令。依赖 X11 或 Wayland、工作正常的 OpenGL 或 Vulkan 驱动及中文字体。Ubuntu 22.04 桌面可用下列命令补齐运行库，其他桌面可使用等效的 Secret Service 服务与文件选择器。

```bash
sudo apt install libxcb1 libxkbcommon-x11-0 libgl1-mesa-dri libegl1 mesa-vulkan-drivers fonts-noto-cjk libsecret-tools gnome-keyring xdg-desktop-portal-gtk xdg-utils git
tar -xJf ModelScope-Manager-2.0.1-linux-x86_64.tar.xz
cd ModelScope-Manager
./modelscope-manager
```

- 配置、皮肤、索引和任务放在 `$XDG_DATA_HOME/modelscope-manager`，默认为 `~/.local/share/modelscope-manager`。Linux 使用系统密钥环保护加密密钥。保存令牌、WebDAV 密码和导入链接前请先解锁密钥环。Windows DPAPI 凭据需要在 Linux 重新录入。
- 在「设置 → 常规」添加已安装播放器的可执行文件，例如 `/usr/bin/mpv`。Linux 不提供 VS-Player。图床和预览先查找本机 FFmpeg，缺失时可在「设置 → 插件」安装 Linux 主线包。Ubuntu 自带的旧版本可能缺少 AVIF 编码功能。
- 同仓库复制、剪切和粘贴可用，下载到系统目录请点击「下载」。WebDAV 通过支持 `dav://` 的文件管理器打开。Linux 手动解压新版本更新，保留配置目录。

### 首次使用

1. 在「资源管理」点击「打开链接」即可浏览公开模型、数据集或子目录。也可以点击首页上的公开示例。
2. 使用「添加账户」保存 ModelScope Token。普通令牌和 Admin 令牌共用一个入口。读写与删除由令牌权限和仓库授权决定。请按用途选择最小权限。
3. 在左侧选择仓库，双击文件夹进入。点击地址栏中的任一级目录会在当前窗口直接切换。点击路径后的空白区域，或按 Ctrl+L、Alt+D，原位输入仓库内的路径。回车跳转，Esc 取消。公共子目录挂载无法越过其根路径。
4. 点击左上角的双箭头可将导航栏收成图标栏，点击「资源管理」旁的侧栏按钮可隐藏或显示仓库树。两项设置分别保存。支持从资源管理器拖入文件或文件夹上传、链接导入、Ctrl 与 Shift 多选。右键表头可选择额外列。
5. 「资源搜索」使用本地仓库索引。首次使用建议点「更新索引」。输入时实时显示结果，默认只匹配文件或文件夹本身的名称。搜索 `photo` 不会列出 `photo/a.jpg`，搜索 `path:photo/` 则会列出该文件。支持 `name:`、`ext:`、`type:`、`repo:`、`path:`、`tag:`、双引号及通配符。点击结果可以定位，右侧下载按钮加入队列。

按「更新索引」可并行刷新仓库。在服务端确认提交版本未变时，程序直接复用已保存的索引。首次建立索引可能临时占用更多内存。可在底部状态栏查看进度，点击可读完整结果。若有仓库无法访问，程序保留它的上次索引并继续更新其余仓库。按 F5 可为当前仓库补查缺失的提交时间。

### 文件列表快捷键与拖放

将选中的文件或文件夹拖到同仓库的文件夹、地址栏的任一级目录或上一级按钮即可移动。按住 Ctrl 拖放可复制。

| 快捷键 | 操作 |
|---|---|
| Ctrl+C / Ctrl+X | 复制或剪切选中的文件和目录。剪切后源文件仍保留，成功移动后才移除 |
| Ctrl+V | 粘贴到同一账户、同一仓库的当前目录。多选合并为一次提交，目标已存在时整批停止 |
| Ctrl+Shift+C | 复制链接 |
| F2 | 重命名，默认选中文件名主体，保留扩展名。仓库路径区分大小写，可以将 `File.txt` 改为 `file.txt` |
| Delete / F5 / Backspace | 确认删除、刷新仓库、返回上级目录 |

**粘贴到 Windows 文件资源管理器**　选中文件或目录按 Ctrl+C，切换到资源管理器的目标文件夹按 Ctrl+V。请保持管理器运行至复制完成。即使在管理器中使用 Ctrl+X，粘贴到 Windows 也只下载副本，远端文件会保留。

复制时仅提供虚拟文件信息。资源管理器请求内容时，管理器使用 aria2-next 下载到临时目录，校验后交给 Windows 写入目标位置。请在临时盘预留文件所需空间。Windows 不支持的名称、仅大小写不同的同名项或过长的相对路径会提示，仍可在可写仓库内粘贴。公共池只允许复制到 Windows。更换系统剪贴板内容会取消本次仓库内复制或剪切。

### 关闭窗口与后台运行

点击关闭按钮后可选「关闭程序」「最小化到通知区域」或「取消」。留在后台时传输和 WebDAV 继续运行。Windows 双击通知区域图标恢复主窗口，右键打开传输与资源面板，可查看上下行、进程 CPU 和内存曲线，切换 WebDAV 或进入设置。Linux 在支持 StatusNotifier 的桌面提供托盘菜单，可从任务栏恢复窗口。退出时如有任务正在进行，程序会再次确认。

勾选「记住我的选择」后，可在「设置 → 常规 → 关闭窗口时」切换回「询问」。

## 从 1.x 迁移

建议先退出旧程序，保留原文件夹。打开「设置 → 导入旧版数据」，填写旧版的 `data` 目录。开发和打包均不会自动读取旧版账户。导入器以只读方式打开旧数据库，写入新程序的 `data`。

- 在原 Windows 用户下导入与设备匹配的 Token 账户。网页会话不迁移。凭据采用 Windows DPAPI 保护。复制到其他 Windows 用户或设备后，应重新添加账户。
- 支持仓库、公共池、文件索引、标签、常用设置、皮肤、图床记录、传输历史及可识别的待办队列。旧版未提供存储类型的文件，刷新后才能显示准确的 Git/LFS 分类。
- 导入的备份默认手动运行。旧版待办任务保持暂停，缺少目标信息的上传恢复前会要求确认仓库。旧版 aria2 的部分下载文件与新队列使用不同的命名方式，不能保证直接续传旧版字节进度。
- 导入的 WebDAV 映射初始为只读，网关不会因导入而自动启动。原版的明文凭据实验开关不会生效。
- 新版文件包括 `manager-rs.json`、`index.sqlite3`、`transfers.sqlite3`、`skin/` 和图片缓存。请勿分享整个数据目录，其中包含私有文件名、账户信息、历史和预览内容。

## 远端操作

官方 Hub SDK 的接口变化和实现依据见源码包内的 `crates/modelscope-client/README.md`。客户端只实现管理器所需的模型、数据集和文件管理功能，使用 `master` 分支。

| 操作 | 执行方式 | 依赖及限制 |
|---|---|---|
| 删除 | 官方 OpenAPI 按文件路径提交 | 每批最多 100 个文件。多批次操作可能部分成功 |
| 同仓库复制、移动或重命名纯 LFS 文件 | 核对最新 SHA-256 和大小，直接提交已有对象引用 | 无需下载正文。移动将创建与删除放入同一次提交 |
| 同仓库普通文件或混合目录 | 过滤 Git blob，只获取树和提交，更新索引并提交新树 | 需要标准位置安装的 [Git for Windows](https://git-scm.com/download/win) 与支持过滤的服务端。无需 Git LFS |
| 跨仓库复制或移动 | 本版未提供直连操作 | 不会静默回退到下载后重传 |

写入前请核对仓库与目标路径。复制、移动和重命名遇到同名目标时停止。避免在多台客户端同时修改同一路径。官方网页或服务端接口变更后，部分兼容接口可能需要更新。

## 传输与备份

传输页默认打开「正在进行」，显示等待、运行和暂停的任务。任务完成、失败或取消后自动转入「历史记录」。右键失败的任务可重新下载或上传，重试会新建任务并保留原记录。右键选择「传输参数与详情」可查看启动参数、起止时间、传输用时、平均速度和采样峰值。旧记录缺少的字段会标为未记录。

下载使用内置 aria2-next 3.1.5，有 SHA-256 时核对内容。支持恢复、保留同名或覆盖。限速单位为 KiB/s，0 表示不限。在「设置 → 传输」展开「分时限速」，点击「添加时段」后直接填写开始时间、结束时间、下载和上传限速。时段使用本地时间，可跨午夜，重叠时靠下的规则优先。删除所有行即可关闭分时限速。

上传使用普通内容提交或 LFS 查重和流式 PUT。**再次上传到相同远端路径会更新文件内容**，已有的历史记录不会阻止新任务。中断后重试可以复用服务端已经保存的完整对象，未完成的单个 LFS 对象可能需要重新发送。没有实现上游可选的分片续传扩展。

新建备份前在资源页指定有写权限的目标仓库。选择时间戳增量或同路径覆盖。自动备份仅在程序运行时调度。同步回本地时保留已有同名文件。

## 图床和媒体

点击图床顶部的「仓库和文件夹」打开独立窗口，从列表中选择账户、仓库和目录，或点击「使用文件页当前位置」。也可以输入新目录。图片会在所选目录下按年、月归档。选择图片、拖入或按 Ctrl+V 上传，成功后自动复制直链。私有仓库仍需访问权限。Typora 中使用图床页复制的自定义命令，程序在标准输出中逐行返回成功上传的链接。

```powershell
.\modelscope-manager.exe upload --original "D:\Pictures\sample.png"
.\modelscope-manager.exe upload --avif --quality 70 --speed 5 --chroma auto --bit-depth auto --strip-metadata "D:\Pictures\sample.png"
```

点击「编码方式」打开独立窗口，选择原图或 AVIF。AVIF 转换需要 FFmpeg，可设置质量、速度、色度、位深和元数据选项。色度支持 `yuv420p`、`yuv422p`、`yuv444p`，位深支持 8、10、12 位。两项都为 `auto` 时使用 `yuv420p10`。

当前编码、色度、位深和元数据选项会显示勾选标记。选择「原图」后，所有转换参数置灰且不可编辑。切回 AVIF 可继续编辑。保存原图模式会保留上次已保存的 AVIF 参数。

在「设置 → 常规 → 外部播放器」中添加多个程序，使用下拉菜单切换默认播放器。选中一个程序后可改名、修改路径或移除。导入 1.x 设置时会保留播放器列表。右键音视频或图片，点击「使用播放器打开」可以临时指定程序。私有内容先下载到临时位置。

缩略图读取限制为 12 MiB，图片大图为 48 MiB。远程压缩包按 Range 能力浏览只读目录，实际支持程度与格式和服务端响应有关。

## WebDAV 与 AList

在「WebDAV 映射」配置用户名和密码，再启动网关。默认仅监听本机。普通客户端使用 `http://127.0.0.1:9867/dav/`，AList 选择 AList V3 并使用不带 `/dav/` 的地址。实际端口以界面为准。

打开「总路径」可查看内置目录、各个仓库、自定义映射、虚拟目录和已连接的盘符。选中节点后可核对来源、权限和访问地址，也可以跳回对应映射编辑。网关停止时仍可查看本地配置。树中展示的是挂载关系，远端文件以实际访问结果为准。

密码框右侧的眼睛可显示或隐藏本次输入的内容。重新打开设置时，已保存的密码保持隐藏，新密码留空即可保留原密码。

可以将模型、数据集、公共池路径组合到自定义映射。默认只读。仅在明确开启可写的自定义映射上支持删除及同仓库 COPY / MOVE，公共池始终只读。局域网模式使用 HTTP，限可信网络。

文件的「最后修改」采用最近一次更改该文件的提交时间，界面按本地时区显示，WebDAV 和 AList 返回相同的时间。文件夹采用已知子项中的最新时间。旧索引可按 F5 刷新或重新索引。无法确认时，界面显示 `—`，网关省略时间字段。

AList V3 和 WebDAV 共享目录缓存。首次访问和缓存超过 15 秒后会核对远端提交，版本一致时复用本地索引或内存目录树。提交变化时重新读取目录。

Windows 网络驱动器使用系统 WebClient。配置 WebClient 会申请管理员权限、修改系统设置并重启服务。固定磁盘模式需要 rclone 和 WinFsp。

Windows 在「设置 → 插件」按需下载单文件版 VS-Player 和 FFmpeg。两者来自 [ARXChem/Software-List](https://modelscope.cn/datasets/ARXChem/Software-List)，安装前核对大小及 SHA-256。VS-Player 使用 `VS-GUI/VS-Player.exe`，安装后设为外部播放器。播放需要 FFmpeg 共享库，可先安装 FFmpeg 插件。安装器在 `ffmpeg/` 目录按文件名中的有效日期选择最新包，同一天优先选 shared 构建。启动播放器时仅为该进程追加插件目录，保留系统环境设置。基础包不含这些可选插件。

## 主题与设置

设置按常规、账户、传输、主题与背景、插件、维护分组。字号、索引间隔和限速等数字可直接编辑，按回车或点到输入框外保存。在「传输」中展开「aria2 分段」可修改分段参数，编辑后可收起。

在「设置 → 主题与背景」点击「当前皮肤」下拉框，按名称和文件夹选择主题。勾选项是当前使用的主题，按 Esc 可取消选择。切换后立即生效并记住选择。首次使用的默认皮肤不含背景图，顶部显示标题，底部显示实时速度、版本、资源占用和累计流量。已有的皮肤和自定义文字会保留。

支持浅色、深色和跟随系统。管理器按当前背景调整强调色的亮度，保留皮肤中指定的原始颜色。选中行有侧边标记，活动标签页有下划线。皮肤放置在 `data/skin/皮肤名/`，可导入文件夹、ZIP 或 7z，导出为 ZIP。背景图单张不超过 10 MiB。示例 `skin.ini` 如下。

```ini
skin_name=深空
color_mode=dark
color=auto
auto_color_image=home.png
random_bg=0
top_note=ModelScope Manager [VER]
bottom_note=上传 [US] | 下载 [DS] | 内存 [RAM]
home.png=-1#80,0#50,1#75,2#70
transfer.png=3#85,4#60,5#60,6#80
```

编号 -1 为关于，0 为设置，1 至 6 对应资源、搜索、传输、备份、图床、WebDAV。亮度范围 20 至 180。随机模式忽略指定页面和亮度。切换颜色模式会重置亮度。文字支持 `[US]`、`[DS]`、`[AU]`、`[AD]`、`[CU]`、`[CD]`、`[VER]`、`[CPU]`、`[RAM]`、`[RT]`、`[AUTH]`。

## 构建、测试与发行

Linux 在 x86_64 运行 `bash scripts/package-linux.sh` 构建并打包，内置工具下载后将核对固定 SHA-256。原生依赖见 [Project.md](Project.md)。

Windows 源码使用 Rust 2024 edition、MSVC x64 和 Windows SDK。已使用 Rust 1.101.0 和 Visual Studio Build Tools 2026 构建。在项目根目录运行以下命令。

```powershell
cargo fmt --all --check
cargo test --locked --workspace
cargo test --locked --workspace --release -- --include-ignored
.\scripts\package.ps1
.\scripts\test-package.ps1
.\scripts\test-dialogs.ps1
```

`test-dialogs.ps1` 需要可交互的 Windows 桌面，会在临时目录中启动独立副本，验证系统文件选择器、关闭确认和托盘恢复。带 `--include-ignored` 的测试会访问 ModelScope 公开资源，并需要在 PATH 中提供 FFmpeg 和 ffprobe。Git 相关测试使用临时本机裸仓库。打包脚本仅收集白名单文件并验证解压后的文件哈希、x64 架构及归档 SHA-256。发布包和校验文件位于 `dist/`。更新器从 `ARXChem/Software-List` 数据集的 `ModelScope-Manager/` 查找更高版本，校验通过后须确认安装。

界面交互参考 [Atlas File Manager](https://github.com/neondeex/atlas-filemanager) 的文件导航和 [BoltTorrent](https://github.com/Piwqust/BoltTorrent) 的任务表格。项目独立实现界面，使用 GPUI Kit 和 Lucide 图标。许可证见 [LICENSE](LICENSE) 和 [第三方组件清单](THIRD_PARTY_NOTICES.md)。
