use std::cell::Cell;

thread_local! {
    static ENGLISH: Cell<bool> = const { Cell::new(false) };
}

pub fn set_english(enabled: bool) {
    ENGLISH.set(enabled);
}

/// 仅匹配界面的完整静态文案。文件名、目录名及表单输入由调用方原样显示。
pub fn tr(s: String) -> String {
    if !ENGLISH.get() {
        return s;
    }
    let text = match s.as_str() {
        "目录不存在，请检查路径" => "Folder not found. Check the path.",
        "路径" => "Path",
        "搜索快照、备注、分支、标签或提交" => {
            "Search snapshots, notes, branches, tags or commits"
        }
        "搜索版本内的文件名、路径或 SHA-256" => {
            "Search this version by name, path or SHA-256"
        }
        "没有匹配的文件。" => "No matching files.",
        "没有匹配的快照" => "No matching snapshots",
        "没有匹配的提交" => "No matching commits",
        "没有匹配的分支或标签" => "No matching branches or tags",
        "随 Windows 登录运行" => "Start when you sign in to Windows",
        "开机启动" => "Launch at login",
        "文件" => "File",
        "类型" => "Type",
        "安装并重启" => "Install and restart",
        "安装更新" => "Install update",
        "按本地时间设置起止时段、下载和上传 KiB/s。示例 08:30-18:00,2048,512;18-23,4096,0" => {
            "Enter local times, then download and upload rates in KiB/s. For example, 08:30-18:00,2048,512;18-23,4096,0"
        }
        "不能重复删除同一路径" => "Each path can only be deleted once",
        "不支持的图片格式" => "Unsupported image format",
        "不支持移动子模块" => "Moving submodules is unsupported",
        "仓库列表响应格式不正确" => "Invalid repository list response",
        "仓库未声明 Git blob 过滤能力，已中止以避免下载正文" => {
            "The repository lacks Git blob filtering. Stopped to avoid downloading file contents."
        }
        "传输队列已关闭" => "Transfer queue closed",
        "传输已中断" => "Transfer interrupted",
        "大文件阈值必须高于小文件阈值，且均大于零" => {
            "Both file thresholds must be positive. The large file threshold must be higher."
        }
        "多个远端文件对应同一本地路径" => "Multiple remote files share a local path",
        "服务端未确认删除成功，请刷新仓库" => {
            "Deletion was not confirmed. Refresh the repository."
        }
        "服务端未确认提交成功，请刷新仓库" => {
            "Commit was not confirmed. Refresh the repository."
        }
        "公共仓库只读，请使用具有写权限的账户登录" => {
            "Public repositories are read-only. Sign in with write access."
        }
        "计算哈希时源文件已改变" => "Source file changed during hashing",
        "进度锁不可用" => "Progress tracker is unavailable",
        "旧版上传路径无效" => "Invalid legacy upload path",
        "连接数应在 1 到 128 之间" => "Use 1 to 128 connections",
        "链接导入需要 Windows DPAPI" => "URL imports require Windows DPAPI",
        "临时文件路径已被占用" => "Temporary file path is in use",
        "目标不能是原路径或其子目录" => {
            "Choose a destination outside the source folder"
        }
        "目标路径包含链接或联接点" => "Destination contains a link or junction",
        "目标已存在或上级路径是文件" => {
            "Destination exists or a parent path is a file"
        }
        "目录无效" => "Invalid folder",
        "普通文件的远端复制、移动需要具有写权限的 Token 和 Git" => {
            "Copying or moving regular files remotely requires Git and a token with write access"
        }
        "普通文件远端复制或移动需要安装 Git for Windows" => {
            "Install Git for Windows to copy or move regular files remotely"
        }
        "请确认上传目标账户和仓库" => "Confirm the upload account and repository",
        "请先取消任务并等待结束" => "Cancel the task and wait for it to stop",
        "请先为旧版任务确认账户和目标仓库" => {
            "Confirm the account and repository for imported tasks"
        }
        "请选择普通文件夹" => "Choose a regular folder",
        "请选择要删除的文件" => "Select files to delete",
        "请选择有写权限的账户和仓库" => {
            "Select an account and repository with write access"
        }
        "请指定旧版数据目录" => "Choose the previous installation's data folder",
        "权限不足，请检查仓库授权，写入需 Write 或 Admin Token (HTTP 403)" => {
            "Access denied. Check repository permissions. Writing requires a Write or Admin token (HTTP 403)."
        }
        "缺少 LFS 上传地址" => "No LFS upload URL returned",
        "缺少工具目录" => "Tools directory missing",
        "缺少文件名" => "Missing file name",
        "任务无需恢复" => "No need to resume this task",
        "任务已结束" => "Task has ended",
        "任务正在结束" => "Task is stopping",
        "上传的文件不存在" => "Upload file not found",
        "上传时源文件变短" => "Upload source was truncated",
        "上传时源文件已改变" => "Source changed during upload",
        "上传源不是普通文件" => "Upload source is not a regular file",
        "身份凭据格式不正确" => "Invalid credential format",
        "数据集分页返回重复或空页面，列表不完整" => {
            "The dataset returned a duplicate or empty page. The list is incomplete."
        }
        "提交锁不可用" => "Commit lock unavailable",
        "未取得仓库名称" => "Repository name missing",
        "文件大小或 SHA-256 校验失败" => "File size or SHA-256 verification failed",
        "文件列表响应格式不正确" => "Invalid file list response",
        "文件名无效" => "Invalid file name",
        "无法保存下载文件" => "Cannot save downloaded file",
        "无法编码文件名" => "Cannot encode file name",
        "无法读取上传文件" => "Cannot read upload file",
        "无法读取用户名，请重新登录" => "Cannot read username. Sign in again.",
        "无法启动 FFmpeg" => "Cannot start FFmpeg",
        "无法启动 Git" => "Cannot start Git",
        "无效 Git 树" => "Invalid Git tree",
        "无效仓库类型" => "Invalid repository type",
        "无效仓库名" => "Invalid repository name",
        "无效的仓库相对路径" => "Invalid repository path",
        "无效令牌" => "Invalid token",
        "下载目录无效" => "Invalid download folder",
        "需要 Token" => "Token required",
        "需要不含用户信息的 HTTP(S) 链接" => "Enter an HTTP(S) URL without credentials",
        "源目录已变化，请刷新后重试" => "Source folder changed. Refresh and retry.",
        "源文件已变化，请刷新后重试" => "Source file changed. Refresh and retry.",
        "远端路径无效" => "Invalid remote path",
        "远端目标路径已存在" => "Remote destination already exists",
        "找不到源文件或目录为空" => "Source missing or folder empty",
        "只能为未绑定的上传任务选择仓库" => {
            "Only unassigned uploads can be linked to a repository"
        }
        "aria2-next 返回格式无效" => "Invalid aria2-next response",
        "aria2-next 控制接口未就绪" => "aria2-next is not ready",
        "aria2-next 提前退出" => "aria2-next exited unexpectedly",
        "aria2-next 未返回任务编号" => "No aria2-next task ID returned",
        "Git 对象 ID 无效" => "Invalid Git object ID",
        "Git 提交未获确认，分支可能已变化，请刷新仓库" => {
            "Git commit was not confirmed. The branch may have changed. Refresh the repository."
        }
        "LFS 地址不安全" => "Unsafe LFS URL",
        "LFS 对象信息不符" => "LFS object mismatch",
        "LFS 服务未返回对象列表" => "LFS server returned no object list",
        "LFS 数据传输失败" => "LFS transfer failed",
        "ModelScope 仅支持列出前 3000 个仓库" => {
            "ModelScope only lists the first 3000 repositories"
        }
        "ModelScope 响应格式不正确" => "Invalid ModelScope response",
        "Token 无效或已过期 (HTTP 401)" => "Token invalid or expired (HTTP 401)",
        "按年月归档，上传成功后自动复制链接" => {
            "Group by month and copy links after upload"
        }
        "按校验恢复" => "Verify and resume",
        "按需下载，安装前校验文件大小及 SHA-256。WinFsp 由系统安装程序管理。" => {
            "Downloads are checked for size and SHA-256 before installation. Windows manages WinFsp."
        }
        "按页面切换，随机模式忽略亮度映射" => {
            "Choose a background per page. Shuffle ignores brightness settings."
        }
        "把不同仓库的文件和目录组合成一个入口。默认只读，公共池始终只读。" => {
            "Combine files and folders across repositories. Mappings start read-only. Public repositories stay read-only."
        }
        "版本已变化，请重新检查更新" => "Version changed. Check for updates again.",
        "保留已有文件" => "Keep existing files",
        "保留原图" => "Original",
        "备份文件夹" => "Backups",
        "本地磁盘" => "Local disk",
        "本地和远端已存在的文件都会保留。" => {
            "Existing local and remote files will be kept."
        }
        "本地目录" => "Local folder",
        "本地目录不存在" => "Local folder does not exist",
        "本地数据" => "Local data",
        "本地文件或目录不存在" => "Local file or folder does not exist",
        "编辑" => "Edit",
        "编辑标签" => "Edit tags",
        "编辑映射来源" => "Edit source",
        "编辑主题" => "Edit theme",
        "标签" => "Tags",
        "标准" => "Standard",
        "不支持链接" => "Links are not supported",
        "仓库" => "Repository",
        "仓库内目录" => "Repository folder",
        "仓库源路径" => "Source path in repository",
        "插件" => "Plugins",
        "常规" => "General",
        "程序版本" => "App version",
        "初始主题" => "Default theme",
        "默认皮肤" => "Default theme",
        "传输" => "Transfers",
        "传输列表" => "Transfers",
        "传输限速" => "Speed limits",
        "此目录暂无内容" => "This folder is empty",
        "此盘符未挂载" => "This drive is not mounted",
        "此盘符已挂载" => "This drive is already mounted",
        "从 Python 版迁移" => "Import from the Python version",
        "从公开数据集检查便携包" => "Check the public dataset for portable builds",
        "从链接导入" => "Import URL",
        "存储" => "Storage",
        "打开" => "Open",
        "打开公共仓库" => "Open public repository",
        "打开链接" => "Open URL",
        "打开令牌管理页" => "Manage tokens",
        "打开目录" => "Open folder",
        "打开你的第一个仓库" => "Open your first repository",
        "大文件" => "Large files",
        "大文件起点 MiB" => "Large file threshold (MiB)",
        "大小" => "Size",
        "当前皮肤" => "Current theme",
        "导出 ZIP" => "Export ZIP",
        "导出设置" => "Export settings",
        "导出失败" => "Export failed",
        "界面语言" => "Language",
        "导入" => "Import",
        "导入 ZIP / 7z" => "Import ZIP / 7z",
        "导入旧版数据" => "Import old data",
        "导入设置" => "Import settings",
        "导入文件夹" => "Import folder",
        "导入中" => "Importing",
        "登录后管理模型和数据集，也可以直接浏览公开仓库。" => {
            "Sign in to manage models and datasets, or browse public repositories."
        }
        "等待中" => "Queued",
        "底部文字" => "Footer text",
        "第三方许可" => "Third-party licenses",
        "调整" => "Adjust",
        "调整监听地址前请先卸载盘符" => {
            "Unmount all drives before changing the listening address"
        }
        "调整连接设置前请先卸载盘符" => {
            "Unmount all drives before changing connection settings"
        }
        "顶部文字" => "Header text",
        "定位" => "Reveal",
        "定位缓存" => "Show cache",
        "读取、写入和 Admin 令牌使用同一入口。令牌由 Windows DPAPI 加密，仅当前用户可用。" => {
            "Enter a Read, Write or Admin token. Windows DPAPI encrypts it for the current user."
        }
        "端口" => "Port",
        "端口不能为 0" => "Port cannot be 0",
        "端口范围为 1 到 65535" => "Port must be between 1 and 65535",
        "多个标签用空格分隔。可在搜索页使用 tag:标签 查找。" => {
            "Separate tags with spaces. Search with tag:name."
        }
        "发布包缺少 SHA-256" => "Release has no SHA-256 checksum",
        "发行说明" => "Release notes",
        "分时限速" => "Scheduled limits",
        "开始时间" => "Start time",
        "结束时间" => "End time",
        "添加时段" => "Add interval",
        "本地时间，每日重复。可跨午夜，重叠时下方优先。0 表示不限。" => {
            "Local time, every day. Intervals can run overnight. Later rows take priority. Use 0 for unlimited."
        }
        "起止时间须有效且不能相同" => "Use valid, different start and end times.",
        "请填写有效的非负整数限速" => {
            "Enter a valid non-negative whole number for the speed limit."
        }
        "关闭窗口时" => "When closing the window",
        "询问" => "Ask every time",
        "最小化到通知区域" => "Minimize to the notification area",
        "直接关闭程序" => "Quit the app",
        "分钟" => "Minutes",
        "复制" => "Copy",
        "复制 AList" => "Copy AList",
        "复制 WebDAV" => "Copy WebDAV",
        "复制到" => "Copy to",
        "复制到…" => "Copy to…",
        "复制链接" => "Copy link",
        "覆盖" => "Overwrite",
        "覆盖已有文件" => "Overwrite existing files",
        "改名" => "Rename",
        "格式为 页码#亮度，多页用英文逗号分隔，亮度 20–180。" => {
            "Use page#brightness, separated by commas. Brightness ranges from 20 to 180."
        }
        "格式应为原图或 AVIF" => "Choose Original or AVIF",
        "各档连接数范围 1–128，只影响新任务。" => {
            "Set 1–128 connections per tier. Changes apply to new tasks."
        }
        "跟随系统" => "System",
        "更新包" => "Update",
        "更新包 SHA-256 不符" => "Update SHA-256 mismatch",
        "更新包大小不符" => "Update size mismatch",
        "更新包缺少唯一的 Rust 主程序" => {
            "Update must contain exactly one Rust executable"
        }
        "更新目标路径不安全" => "Unsafe update path",
        "更新索引" => "Reindex",
        "正在索引…" => "Indexing…",
        "仓库已切换，请重新选择文件" => "Repository changed. Select the files again.",
        "仓库已切换，请重新选择目录" => "Repository changed. Select the folder again.",
        "更新索引后，可跨仓库查找文件和目录。" => {
            "Update the index to search across repositories."
        }
        "更新已校验，点击安装并重启" => "Update verified. Click Install and restart.",
        "工具" => "Tools",
        "工作集回收" => "Memory trimming",
        "工作区" => "Workspace",
        "公共池" => "Public",
        "公共池为只读，请先添加有写权限的 Token 并打开其仓库" => {
            "Public repositories are read-only. Add a token with write access and open its repository."
        }
        "挂载路径（/dav/ 表示全部）" => "Mount path (/dav/ for all)",
        "挂载为本地磁盘" => "Mount as local disk",
        "关于" => "About",
        "规则，留空清除" => "Rules (leave blank to clear)",
        "后台索引" => "Background indexing",
        "会清除本地令牌并停止该账户的自动备份，远端文件会保留。" => {
            "Remove the saved token and stop automatic backups for this account. Remote files will remain."
        }
        "间隔不得为负" => "Interval cannot be negative",
        "间隔分钟（0 表示手动）" => "Interval in minutes (0 for manual)",
        "剪贴板文件中没有支持的图片" => "No supported images in clipboard files",
        "剪贴板中没有可读取的图片" => "No readable image on the clipboard",
        "剪贴板中没有图片或文件路径" => "Clipboard contains no image or path",
        "检查更新" => "Check for updates",
        "简体中文" => "Simplified Chinese",
        "将 WebDAV 挂载为本地磁盘" => "Mount WebDAV as a local disk",
        "将仓库目录中的文件下载到备份源目录，保留同名文件。" => {
            "Download the repository folder into the backup source. Existing files will be kept."
        }
        "将关闭程序并替换便携版文件，保留 data 目录。" => {
            "The app will close and replace its files. The data folder will be kept."
        }
        "将监听所有网卡。HTTP 会以明文发送登录信息，仅限可信网络。请使用独立密码。" => {
            "Listen on all network interfaces. HTTP sends credentials in plain text. Use a separate password on a trusted network."
        }
        "将同时卸载当前盘符。请确认没有文件正在写入。" => {
            "The current drive will also be unmounted. Make sure no files are being written."
        }
        "将允许系统 WebClient 通过 HTTP 使用 Basic 身份验证，增大文件与目录限制并重启服务。此更改影响所有 WebDAV 连接，需要管理员授权。" => {
            "Enable Basic authentication over HTTP, raise file and folder limits, and restart WebClient. This affects all WebDAV connections and requires administrator approval."
        }
        "解压失败" => "Extraction failed",
        "界面字体" => "Interface font",
        "仅本机" => "Local only",
        "仅手动更新" => "Manual updates",
        "仅限本机连接" => "Allow local connections only",
        "紧凑" => "Compact",
        "进度" => "Progress",
        "进行中" => "Active",
        "旧版 data 目录" => "Old data folder",
        "请输入旧版 data 目录" => "Enter the old data folder",
        "就绪" => "Ready",
        "局域网 HTTP" => "LAN HTTP",
        "局域网监听需要至少 12 位的独立密码" => {
            "LAN access requires a separate password of at least 12 characters"
        }
        "局域网密码至少需要 12 位" => "LAN password must be at least 12 characters",
        "开始" => "Start",
        "可在 /dav/ 下访问映射，也可通过同名根路径直接挂载。" => {
            "Access mappings under /dav/ or mount them directly by name."
        }
        "控制文件列表行高" => "Set file list row height",
        "历史" => "History",
        "例如 1#80,2#65,3#100" => "For example, 1#80,2#65,3#100",
        "连接设置" => "Connection",
        "连接数或阈值无效" => "Invalid connection count or threshold",
        "链接" => "Link",
        "链接应包含 /models/作者/名称 或 /datasets/作者/名称" => {
            "Use a URL with /models/owner/name or /datasets/owner/name"
        }
        "列表密度" => "List density",
        "令牌由当前 Windows 用户加密保存。读写与删除权限以服务端为准。" => {
            "Your Windows account protects saved tokens. The server controls read, write and delete access."
        }
        "浏览公开仓库" => "Browse public repositories",
        "没有挂载的盘符" => "No mounted drives",
        "没有可用的新版本" => "No updates available",
        "没有匹配的记录" => "No matching records",
        "密码" => "Password",
        "密码由 Windows 加密保存。端口被占用时会自动尝试相邻端口。" => {
            "Windows encrypts the password. Nearby ports are tried if this one is busy."
        }
        "名称" => "Name",
        "模式（增量 / 覆盖）" => "Mode (incremental / overwrite)",
        "用时" => "Elapsed",
        "本地" => "Local",
        "远端" => "Remote",
        "模型" => "Model",
        "目标完整路径（含文件名）" => "Full destination path including file name",
        "目标文件名" => "Target file name",
        "目录" => "Folder",
        "目录名称" => "Folder name",
        "盘符" => "Drive letter",
        "盘符应为单个英文字母" => "Enter one letter for the drive",
        "配置 WebClient" => "Set up WebClient",
        "配置系统 WebClient" => "Set up Windows WebClient",
        "皮肤包" => "Theme pack",
        "皮肤包过大" => "Theme pack is too large",
        "皮肤名称" => "Theme name",
        "皮肤名称无效" => "Invalid theme name",
        "启动时检查更新" => "Check for updates at startup",
        "启动网关" => "Start gateway",
        "启动网关时会自动加载当前仓库" => {
            "Starting the gateway loads the current repositories"
        }
        "前往目录" => "Go to folder",
        "浅色" => "Light",
        "切换" => "Switch",
        "切换侧栏与页标题" => "Change sidebar and page titles",
        "切回本机" => "Local only",
        "请传入待上传图片路径" => "Provide an image path to upload",
        "请从正式便携版运行升级" => "Run updates from an official portable build",
        "请更换图片名" => "Choose another image name",
        "请检查备份间隔和模式" => "Check the backup interval and mode",
        "请将文件拖入仓库目录或图床" => {
            "Drop files into a repository folder or Images"
        }
        "请确认没有文件正在写入。" => "Make sure no files are being written.",
        "请设置网关密码" => "Set a gateway password",
        "请输入 1 到 100 之间的整数" => "Enter a whole number from 1 to 100",
        "请输入 ModelScope 仓库链接" => "Enter a ModelScope repository URL",
        "请输入 Token" => "Enter a token",
        "请输入单级目录名" => "Enter a single folder name",
        "请输入名称" => "Enter a name",
        "请输入皮肤名称与有效主题色" => "Enter a theme name and a valid accent color",
        "请输入已安装的字体名称，字号范围 11–22。" => {
            "Enter the name of an installed font and a size between 11 and 22."
        }
        "请先打开有写权限的账户仓库" => "Open a repository with write access first",
        "请先导入皮肤" => "Import a theme first",
        "请先启动网关" => "Start the gateway first",
        "请先取消运行中的任务" => "Cancel running tasks first",
        "请先设置图床目标" => "Set an image destination first",
        "请先设置图床目标仓库" => "Select an image repository first",
        "请先设置网关密码" => "Set a gateway password first",
        "请先退出压缩包浏览" => "Leave the archive first",
        "请先选择上传目标仓库" => "Select an upload repository first",
        "请先选择项目" => "Select an item first",
        "请先选择映射" => "Select a mapping first",
        "请先选中任务，可按 Ctrl 或 Shift 多选" => {
            "Select tasks first. Hold Ctrl or Shift to select several."
        }
        "请先在设置中选择播放器" => "Choose a player in Settings first",
        "请先在图床页保存目标仓库" => "Save a destination in Images first",
        "请先在资源管理中打开目标仓库" => "Open a destination repository in Files",
        "请先在资源管理中打开要上传到的仓库" => {
            "Open the upload repository in Files first"
        }
        "请选择不超过 10 MiB 的背景图片" => "Choose a background image up to 10 MiB",
        "请选择旧版本的 data 目录" => "Choose the old data folder",
        "请选择来源" => "Choose a source",
        "请选择皮肤文件夹" => "Choose a theme folder",
        "请选择任务" => "Select a task",
        "请选择虚拟目录" => "Choose a virtual folder",
        "请选择虚拟文件夹" => "Choose a virtual folder",
        "请选择需要移除的映射项" => "Choose a mapping to remove",
        "请选择要下载的文件或文件夹" => "Select files or folders to download",
        "请选择一个任务" => "Select one task",
        "请选择一个项目" => "Select one item",
        "请选择已上传的图片或文件" => "Select an uploaded image or file",
        "请选择映射来源" => "Choose a mapping source",
        "请选择账户" => "Select an account",
        "请选择支持的本地图片" => "Choose supported local images",
        "请在资源管理中选择仓库" => "Select a repository in Files",
        "请重新登录此账户" => "Sign in again",
        "请重新选择图床账户" => "Select the image account again",
        "取消" => "Cancel",
        "取消任务" => "Cancel tasks",
        "取消映射" => "Disconnect",
        "全部" => "All",
        "全部仓库" => "All repositories",
        "全选" => "Select all",
        "缺少 AVIF 质量参数" => "Missing AVIF quality",
        "缺少账户" => "Missing account",
        "确定" => "OK",
        "确认操作" => "Confirm",
        "确认从远端删除" => "Delete remote items?",
        "确认旧版上传目标" => "Confirm imported upload destination",
        "任务不存在" => "Task not found",
        "筛选当前目录" => "Filter this folder",
        "筛选任务、路径或仓库" => "Filter tasks, paths or repos",
        "删除" => "Delete",
        "上传" => "Upload",
        "上传 KiB/s" => "Upload (KiB/s)",
        "上传的图片会显示在这里" => "Uploaded images appear here",
        "上传格式（原图 / AVIF）" => "Format (Original / AVIF)",
        "上传中" => "Sending",
        "尚未设置" => "Not set",
        "设为只读" => "Read-only",
        "设置" => "Settings",
        "深色" => "Dark",
        "剩余" => "ETA",
        "失败" => "Failed",
        "时段格式无效" => "Invalid time range",
        "时间戳增量" => "Incremental",
        "实时资源" => "Live usage",
        "使用 GPUI Kit、独立 ModelScope 客户端和 aria2-next 管理模型、数据集与传输。" => {
            "Manage models, datasets and transfers with GPUI Kit, a native ModelScope client and aria2-next."
        }
        "使用 Token 登录" => "Sign in with token",
        "使用 Windows WebClient。单个文件受系统约 4 GiB 限制。" => {
            "Uses Windows WebClient. Windows limits individual files to about 4 GiB."
        }
        "使用当前仓库" => "Use current repo",
        "使用说明" => "User guide",
        "释放工作集" => "Trim memory",
        "收起" => "Collapse",
        "手动" => "Manual",
        "输入此映射名称确认" => "Type the mapping name to confirm",
        "输入的名称不匹配" => "Name does not match",
        "输入更新间隔，0 表示关闭。" => "Enter the refresh interval. Use 0 to disable.",
        "数据集" => "Dataset",
        "数据目录无效" => "Invalid data directory",
        "刷新仓库" => "Refresh",
        "双击复制图片链接" => "Double-click to copy link",
        "搜索" => "Search",
        "搜索文件、目录或标签，支持 ext:、type:、path:" => {
            "Search files, folders or tags with ext:, type: or path:"
        }
        "速度" => "Speed",
        "随机背景" => "Shuffle backgrounds",
        "随软件启动" => "Start with app",
        "所选任务当前无法执行该操作" => {
            "This action is unavailable for the selected tasks"
        }
        "所有任务共用限速，0 表示不限。" => {
            "All tasks share the limits. Use 0 for unlimited."
        }
        "添加 Token" => "Add token",
        "添加来源" => "Add source",
        "添加图片" => "Add image",
        "添加一个仓库目录、单个文件或虚拟文件夹。" => {
            "Add a repository folder, a file or a virtual folder."
        }
        "添加映射来源" => "Add mapping source",
        "添加账户" => "Add account",
        "填写仓库内的相对路径。" => "Enter a path relative to the repository root.",
        "停止网关" => "Stop gateway",
        "同步到本地" => "Sync to disk",
        "同路径覆盖" => "Overwrite",
        "同名文件" => "Existing files",
        "同一仓库内操作。LFS 文件复用已有对象，普通文件使用 Git 元数据。目标已存在时停止。" => {
            "Within this repository, LFS files reuse existing objects and regular files use Git metadata. The operation stops if the target exists."
        }
        "图床" => "Images",
        "图床上传前转换为 AVIF" => "Convert images to AVIF before upload",
        "图床上传任务丢失" => "Image upload task missing",
        "图床设置" => "Image settings",
        "图床需要已保存的 Token 账户" => "Image uploads require a saved token",
        "图片" => "Images",
        "图片记录" => "Image history",
        "图片解码尺寸过大" => "Image dimensions exceed the limit",
        "图片名称无效" => "Invalid image name",
        "图片文件过大" => "Image file is too large",
        "图片校验失败，请刷新仓库" => {
            "Image verification failed. Refresh the repository."
        }
        "图片已上传，直链已复制" => "Image uploaded and link copied",
        "图片重定向次数过多" => "Too many image redirects",
        "图片重定向缺少地址" => "Image redirect has no destination",
        "退出压缩包" => "Close archive",
        "拖入图片或按 Ctrl + V 粘贴" => "Drop images or press Ctrl + V",
        "外部播放器" => "External player",
        "添加程序" => "Add player",
        "编辑播放器" => "Edit player",
        "播放器名称" => "Player name",
        "程序路径" => "Application path",
        "移除播放器" => "Remove player",
        "仅从列表移除，不会删除播放器程序。" => {
            "Only removes this entry. The application stays on disk."
        }
        "使用播放器打开" => "Open with player",
        "首选播放器" => "Default player",
        "播放器路径已存在" => "This player path is already listed.",
        "请选择有效的播放器程序" => "Choose a valid player application.",
        "请选择播放器" => "Choose a player",
        "请输入播放器名称" => "Enter a player name.",
        "仅支持播放音视频或图片" => "Choose a media file or an image.",
        "外部媒体播放器" => "External media player",
        "外部设备将无法连接本机网关。" => "Other devices will lose gateway access.",
        "网关密码（至少 12 位）" => "Gateway password (at least 12 characters)",
        "网关配置已更改，请重新挂载" => "Gateway settings changed. Mount again.",
        "网关设置已保存" => "Gateway settings saved",
        "网关已停止" => "Gateway stopped",
        "网关已同步当前仓库和映射" => "Gateway repositories and mappings synced",
        "网络驱动器" => "Network drive",
        "网络驱动器使用 WebClient，大文件建议使用 rclone 和 WinFsp。" => {
            "Network drives use WebClient. For large files, use rclone and WinFsp."
        }
        "维护" => "Maintenance",
        "未安装" => "Not installed",
        "未设置" => "Not set",
        "未下载更新" => "No update downloaded",
        "未选择远端文件" => "No remote file selected",
        "未找到 skin.ini" => "Missing skin.ini",
        "未找到本地路径" => "Local path not found",
        "未知 WebDAV 操作" => "Unknown WebDAV action",
        "未知传输操作" => "Unknown transfer action",
        "未知设置操作" => "Unknown settings action",
        "未知映射操作" => "Unknown mapping action",
        "文件夹" => "Folder",
        "文件信息" => "File info",
        "无法查看皮肤包" => "Cannot inspect theme pack",
        "无法读取 7z 更新包" => "Cannot read 7z update",
        "无法读取当前设备凭据" => "Cannot read credentials on this device",
        "无法跳出当前挂载目录" => "Cannot leave the mounted folder",
        "无法载入，请检查状态栏并刷新" => {
            "Unable to load. Check the status bar and refresh."
        }
        "无法执行该操作" => "Action unavailable",
        "无效名称" => "Invalid name",
        "下载" => "Download",
        "下载 KiB/s" => "Download (KiB/s)",
        "下载安装" => "Install",
        "下载到…" => "Save to…",
        "下载更新" => "Download update",
        "下载目录" => "Download folder",
        "下载器" => "Downloader",
        "下载完成后可安装" => "Install after download",
        "下载约 19 MiB。用于本地磁盘挂载。" => {
            "About 19 MiB. Required for local disk mounts."
        }
        "下载约 2 MiB。将启动系统 MSI 安装向导，可能需要管理员授权。" => {
            "About 2 MiB. Opens the Windows installer and may require administrator approval."
        }
        "下载约 52 MiB。用于图床 AVIF 转换。" => {
            "About 52 MiB. Enables AVIF conversion."
        }
        "下载约 66 MiB。安装后设为外部播放器。" => {
            "About 66 MiB. Set as external player after installation."
        }
        "下载中" => "Receiving",
        "先下载至临时目录，校验完成后再上传至当前仓库。" => {
            "Downloads to a temporary folder, then verifies and uploads to the current repository."
        }
        "详细信息" => "Details",
        "小文件" => "Small files",
        "小文件上限 MiB" => "Small file limit (MiB)",
        "校验中" => "Verifying",
        "卸载盘符" => "Unmount",
        "新建" => "New",
        "新建备份" => "New backup",
        "新建目录" => "New folder",
        "新建虚拟映射" => "New virtual mapping",
        "新建映射" => "New mapping",
        "新密码（留空保留）" => "New password (blank to keep)",
        "新名称" => "New name",
        "修改" => "Edit",
        "修改映射名称" => "Rename mapping",
        "虚拟文件夹" => "Virtual folder",
        "虚拟映射" => "Virtual mappings",
        "虚拟映射已更新" => "Virtual mapping updated",
        "需要 rclone 和 WinFsp。请以普通用户身份运行软件。" => {
            "Requires rclone and WinFsp. Run the app as a standard user."
        }
        "选择程序" => "Select app",
        "选择目录" => "Browse",
        "选择图片" => "Choose images",
        "压缩包只读浏览" => "Archive is read-only",
        "颜色模式" => "Appearance",
        "页码或亮度超出范围" => "Page or brightness is out of range",
        "页面背景" => "Backgrounds",
        "页面编号    -1 关于    0 设置    1 资源    2 搜索    3 传输    4 备份    5 图床    6 WebDAV" => {
            "Pages    -1 About    0 Settings    1 Files    2 Search    3 Transfers    4 Backups    5 Images    6 WebDAV"
        }
        "页面映射与亮度" => "Page backgrounds and brightness",
        "移出" => "Remove",
        "移出公共池" => "Remove from Public",
        "移除" => "Remove",
        "移除备份计划" => "Remove backup plan",
        "移除本地账户" => "Remove local account",
        "移除后无法从此列表恢复" => "Removed tasks cannot be resumed",
        "移除计划" => "Remove plan",
        "移除任务记录" => "Remove tasks",
        "移除选中项" => "Remove selected",
        "移除整个虚拟映射" => "Remove mapping",
        "移动" => "Move",
        "移动到" => "Move to",
        "移动到…" => "Move to…",
        "已安装" => "Installed",
        "已保存设置" => "Settings saved",
        "已导出常规设置" => "General settings exported",
        "已导出皮肤" => "Theme exported",
        "已导入常规设置" => "General settings imported",
        "已复制 Typora 自定义命令，运行时使用当前图床仓库" => {
            "Typora command copied. It uses the saved image repository when run."
        }
        "已复制本机地址，其他设备连接时请替换为局域网 IP" => {
            "Local address copied. Replace it with your LAN IP on other devices."
        }
        "已复制连接地址" => "Connection URL copied",
        "已复制链接" => "Link copied",
        "已更新图床设置" => "Image settings updated",
        "已关闭" => "Off",
        "已交给播放器" => "Sent to player",
        "已开启" => "On",
        "已取消" => "Canceled",
        "已是最新版本" => "Up to date",
        "已提交删除" => "Deletion submitted",
        "已停止" => "Stopped",
        "已同步" => "Synced",
        "已完成" => "Done",
        "已有同名图片" => "An image with this name already exists",
        "已有同名文件" => "A file with this name already exists",
        "已载入本地索引" => "Local index loaded",
        "已暂停" => "Paused",
        "应用程序" => "Application",
        "映射名称" => "Mapping name",
        "映射名称已存在" => "Mapping name already exists",
        "映射内路径" => "Path in mapping",
        "映射内路径已存在" => "Path already exists in mapping",
        "映射网络驱动器" => "Map drive",
        "映射与亮度" => "Pages and brightness",
        "用 / 分隔多级目录。虚拟文件夹仅用于组织入口。" => {
            "Separate folders with /. Virtual folders organize entries."
        }
        "用户名" => "Username",
        "用户名不能为空或包含冒号" => "Enter a username without colons",
        "预览 AVIF 请先安装 FFmpeg 插件" => "Install FFmpeg to preview AVIF",
        "预览图片" => "Preview image",
        "原图" => "Original",
        "源路径" => "Source path",
        "源路径可用 models、datasets 或 public 下的目录或文件。默认填入资源管理中选中的项目。" => {
            "Use a file or folder under models, datasets or public. Defaults to the selection in Files."
        }
        "远端操作已完成" => "Remote operation completed",
        "远端目录" => "Remote folder",
        "允许局域网" => "Allow LAN",
        "允许局域网连接" => "Allow LAN connections",
        "允许写入" => "Allow writes",
        "允许写入映射" => "Allow writes to mapping",
        "运行备份" => "Back up",
        "运行中" => "Running",
        "在资源管理中选定目标仓库和目录，再新建备份。" => {
            "Select a destination repository and folder in Files, then create a backup."
        }
        "暂存目录越界" => "Staging directory is outside the allowed folder",
        "暂停" => "Pause",
        "暂无仓库" => "No repositories",
        "暂无符合条件的传输任务" => "No matching transfers",
        "暂无公共仓库" => "No public repositories",
        "暂无项目，可将文件拖到这里上传" => "Drop files here to upload",
        "增量" => "Incremental",
        "粘贴" => "Paste",
        "账户" => "Accounts",
        "账户备注（可选）" => "Account label (optional)",
        "找不到 Windows 目录" => "Windows directory not found",
        "找不到仓库账户" => "Repository account not found",
        "找不到该账户" => "Account not found",
        "正在按需读取压缩包目录…" => "Reading archive listing…",
        "正在处理图片…" => "Processing images…",
        "正在打开播放器…" => "Opening player…",
        "正在等待系统授权…" => "Waiting for system approval…",
        "正在读取仓库…" => "Loading repository…",
        "正在更新全部仓库索引…" => "Indexing all repositories…",
        "正在挂载…" => "Mounting…",
        "正在获取目录…" => "Loading folder…",
        "正在获取图片…" => "Loading image…",
        "正在检查更新…" => "Checking for updates…",
        "正在扫描备份目录…" => "Scanning backup folder…",
        "正在删除已确认的远端文件…" => "Deleting selected remote files…",
        "正在搜索本地索引…" => "Searching local index…",
        "输入文件或文件夹名称即可搜索" => "Start typing a file or folder name",
        "未找到匹配项，可尝试更新索引" => "No matches. Try refreshing the index.",
        "0 表示仅手动更新" => "0 for manual refresh only",
        "空闲时回收，最低 128 MiB" => "Trim when idle, minimum 128 MiB",
        "工作集回收阈值最低为 128 MiB" => "The minimum trim threshold is 128 MiB",
        "0 表示不限" => "0 for unlimited",
        "连接数" => "Connections",
        "正在提交远端变更…" => "Committing changes…",
        "正在添加下载…" => "Adding downloads…",
        "正在同步到本地…" => "Syncing to disk…",
        "正在下载并校验插件…" => "Downloading and verifying plugin…",
        "正在下载更新…" => "Downloading update…",
        "正在卸载…" => "Unmounting…",
        "正在验证账户与读取仓库…" => "Verifying account and loading repositories…",
        "正在整理上传文件…" => "Preparing uploads…",
        "正在只读导入旧版数据…" => "Importing old data in read-only mode…",
        "支持模型、数据集和子目录链接。公共仓库仅提供只读访问。" => {
            "Paste a model, dataset or subfolder URL. Public entries are read-only."
        }
        "只读导入本机旧版的 Token 账户、仓库、索引、标签、备份、历史与皮肤。网页会话不导入。导入的队列保持暂停。" => {
            "Read accounts, repositories, indexes, tags, backups, history and themes from the previous installation. Web sessions are skipped. Imported tasks stay paused."
        }
        "只能移出公共池" => "Only public entries can be removed here",
        "只移除本地映射关系，远端文件会保留。" => {
            "Remove this local mapping and keep remote files."
        }
        "只移除此处的仓库入口。远端文件会保留。" => {
            "Remove this entry and keep remote files."
        }
        "中等文件" => "Medium files",
        "中断尚未完成的传输" => "Stop unfinished transfers",
        "重命名" => "Rename",
        "重命名（区分大小写）" => "Rename (case-sensitive)",
        "仓库区分大小写。File.txt 和 file.txt 是不同路径，可以只修改大小写。目标已存在时不会覆盖。" => {
            "Names are case-sensitive. You can rename File.txt to file.txt. Existing files are never overwritten."
        }
        "名称未更改，请输入新名称" => "Enter a different name",
        "剪切" => "Cut",
        "展开导航栏" => "Expand navigation",
        "收起导航栏" => "Collapse navigation",
        "展开仓库树" => "Show repository tree",
        "收起仓库树" => "Hide repository tree",
        "只能在同一账户的同一仓库内粘贴" => {
            "Paste within the same account and repository"
        }
        "源和目标是同一路径，请选择其他目录" => {
            "Source and destination match. Choose another folder."
        }
        "不能粘贴到源目录的子目录" => "Cannot paste a folder into itself",
        "请等待当前文件操作完成" => "Wait for the current file operation to finish",
        "正在准备剪贴板…" => "Preparing clipboard…",
        "剪贴板已更改，请重新复制" => "Clipboard changed. Copy the files again.",
        "已剪切，在同一仓库粘贴可移动。粘贴到资源管理器只会下载副本" => {
            "Cut. Paste within the repository to move. Pasting in File Explorer downloads a copy."
        }
        "已复制，可粘贴到同一仓库或 Windows 文件资源管理器" => {
            "Copied. Paste in this repository or Windows File Explorer."
        }
        "请先复制或剪切仓库中的文件" => "Copy or cut files in the repository first",
        "目标已存在，请更换名称或目录" => {
            "Destination exists. Choose another name or folder."
        }
        "请选择源文件或目录" => "Select source files or folders",
        "批量操作要求源和目标各自位于同一目录" => {
            "Select items from one folder and paste into a single destination folder"
        }
        "批量操作存在重复源或目标" => {
            "Duplicate source or destination in the selection"
        }
        "源和目标路径不能重叠" => "Source and destination paths cannot overlap",
        "目标的上级路径是文件" => "Destination parent is a file",
        "目标已存在" => "Destination already exists",
        "部分源文件不存在或目录为空" => {
            "Some source files are missing or folders are empty"
        }
        "重新安装" => "Reinstall",
        "重新同步" => "Resync",
        "主题色" => "Accent color",
        "主题色可填 auto 或 #RRGGBB。文字可使用 [VER] [DS] [US] [RAM] [CPU] [RT] 等。" => {
            "Set the accent to auto or #RRGGBB. Text accepts [VER], [DS], [US], [RAM], [CPU] and [RT]."
        }
        "主题设置" => "Theme settings",
        "主题与背景" => "Themes and backgrounds",
        "状态" => "Status",
        "状态信息" => "Status details",
        "资料" => "Info",
        "资源管理" => "Files",
        "资源搜索" => "Search",
        "字号" => "Size",
        "字体" => "Font",
        "字体或字号无效" => "Invalid font or size",
        "自动取色图片" => "Accent source image",
        "最后修改" => "Modified",
        "aria2 分段" => "aria2 segments",
        "aria2 连接数" => "aria2 connections",
        "AVIF 解码失败" => "AVIF decoding failed",
        "AVIF 质量（1–100）" => "AVIF quality (1–100)",
        "AVIF 质量应在 1 到 100 之间" => "AVIF quality must be between 1 and 100",
        "Ctrl / Shift 多选" => "Ctrl / Shift to select multiple",
        "Git 在首次上传文件后才会保存这个目录。" => {
            "Git saves this folder after the first file is uploaded."
        }
        "HTTP / HTTPS 链接" => "HTTP / HTTPS URL",
        "ModelScope 链接" => "ModelScope URL",
        "ModelScope 账户" => "ModelScope accounts",
        "rclone 使用的 Windows 文件系统组件" => "Windows filesystem component for rclone",
        "Rust 桌面版" => "Rust desktop app",
        "Typora 命令" => "Typora command",
        "WebDAV 连接设置" => "WebDAV connection",
        "WebDAV 映射" => "WebDAV",
        "Windows 盘符" => "Windows drives",
        "Windows 直挂仅支持本机监听" => "Windows mounts require local access only",
        "Windows WebClient 配置完成" => "Windows WebClient configured",
        _ => return s,
    };
    text.into()
}

#[cfg(test)]
mod tests {
    use super::{set_english, tr};

    #[test]
    fn static_labels_only() {
        set_english(false);
        assert_eq!(tr("上传".into()), "上传");
        set_english(true);
        assert_eq!(tr("上传".into()), "Upload");
        assert_eq!(
            tr("上传/文件夹/archive.bin".into()),
            "上传/文件夹/archive.bin"
        );
        set_english(false);
    }
}
