# modelscope-client

本项目使用的同步 Rust 客户端，支持中国站模型、数据集及 `master` 分支。无需 Python、PySide6、Git LFS 或本地检出仓库。网络操作应置于工作线程中。

## 依据与边界

核对了官方 [modelscope_hub v0.7.3](https://github.com/modelscope/modelscope_hub/tree/v0.7.3/src/modelscope_hub) 和 [main 8a13f51](https://github.com/modelscope/modelscope_hub/tree/8a13f51f77a3565c0166de0929352b50afa11128/src/modelscope_hub) 的 HTTP 行为，旧版本携带的是 0.2.0。上游 SDK 为 Apache-2.0。本 crate 在 GPL-3.0-only 下独立实现本程序用到的操作。

- [Token 权限](https://github.com/modelscope/modelscope_hub/blob/v0.7.3/src/modelscope_hub/constants.py)分 Read、Write、Admin 三级，统一使用 Bearer 鉴权。身份接口不报告权限级别，无法按前缀判别。写入需要 Write 或 Admin 和目标仓库相应权限。HTTP 403 会提示检查权限。
- [公开接口](https://github.com/modelscope/modelscope_hub/blob/v0.7.3/src/modelscope_hub/_openapi.py)支持写权限 Token 通过 `DELETE /openapi/v1/{models|datasets}/{owner}/{name}/files` 按路径删除。一次至多 100 个不同文件，批次内原子提交。跨批次可能部分成功。
- [高层接口](https://github.com/modelscope/modelscope_hub/blob/v0.7.3/src/modelscope_hub/api.py)还支持通配符删除、分类管理、Studio、MCP 和 Agent 等操作。本 crate 仅实现文件管理所需范围。
- [兼容接口](https://github.com/modelscope/modelscope_hub/blob/v0.7.3/src/modelscope_hub/_legacy_api.py)提供目录树、数据集分页、下载地址、LFS batch 和提交。普通上传使用 Base64，LFS 使用 SHA-256 查重和流式 PUT。`upload_file_resumable` 对至少 64 MiB 的 LFS 对象尝试分片续传，服务端不支持时回退到单次 PUT。
- `list_files` 获取普通列表。界面、索引和 WebDAV 使用 `list_files_with_dates`，优先读取每个文件的 `CommittedDate` 并转换为 UTC 秒级 RFC 3339。目录取最新子项时间。大仓库递归接口可能将所有时间返回为 0，超过 200 个文件缺失时间时优先尝试有界 Git 浅克隆（仅提交和目录树，深度上限 1536），排除不可靠的浅层边界提交。未安装 Git 或仍有缺失时按子目录补查，最多 6 个并发、96 个目录，10 秒后不再启动新请求。网络失败或结果不足时保留空值，不伪造创建或修改时间。
- 未找到官方通用复制或移动 API。同仓库内的纯 LFS 文件先比对最新列表和哈希，复用已存储对象，创建目标与可选删除源文件合并成一次提交。该 HTTP 接口没有公开的分支版本条件参数，跨客户端同时编辑仍存在竞争风险。
- 普通或混合内容通过 Git Smart HTTP 只获取树和提交。需要有写权限的 Token 与 Git for Windows，默认支持系统和当前用户的标准安装路径。服务端必须声明 `filter`。禁止延迟抓取正文，创建的新包仅含新树和提交。服务端比较原分支 ID 后才更新，不覆盖并发提交。该模式不自动回退到下载再上传。
- `copy_or_move_many` 将同一父目录中选定的文件和目录在一个提交中复制或移动到同一目标目录。任意源缺失、目标占用、路径交叉或重复时拒绝整批操作，不拆分提交。允许仅改变名称大小写。
- `snapshot_files` 在固定提交上并行读取数据集分页，校验总数和路径唯一性，跳过日期补查。`commits` 多取一层父提交，避免把浅克隆边界的全部文件计入改动。
- `copy_entries_to` 支持跨仓库复制、移动与旧版本恢复。移动先固定源分支，核验所有目标的大小和 SHA-256 后通过 Git 比较父提交再删除源文件。历史提交仅能作为复制源。
- 凭据只发往 HTTPS 的 modelscope.cn 及其子域名，Git 认证不写入命令行或远端 URL。

## 验证

```powershell
cargo test -p modelscope-client
cargo test -p modelscope-client --lib -- --include-ignored
```

常规测试使用临时 Git 裸仓库执行复制、重命名和移动，并核对原始 blob 没有出现在客户端。网络测试只访问公开模型和数据集。测试不使用本机账户凭据，不在真实 ModelScope 仓库中执行写入。目标平台是否允许某个账户执行写入，以其访问权限和服务端响应为准。
