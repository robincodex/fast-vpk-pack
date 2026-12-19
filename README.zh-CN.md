# fast-vpk-pack

[English](README.md) | 简体中文

用 Rust 把文件夹打包成 Source 2 VPK v2。只提供打包功能。Windows x64 用户可以直接运行 `fast-vpk-pack.exe`。

## 快速开始

从 [GitHub Releases](https://github.com/robincodex/fast-vpk-pack/releases/latest) 下载 Windows x64 压缩包，解压后在程序所在目录打开 PowerShell。命令行帮助、进度和错误提示使用中文。

第一个参数是输入目录，包内路径从该目录下一级开始。

```powershell
# 输出到同级目录的 my_addon.vpk
.\fast-vpk-pack.exe .\my_addon

# 指定输出文件，缺少的目录会自动创建
.\fast-vpk-pack.exe .\my_addon -o .\dist\my_addon.vpk

# 大项目建议使用分包
.\fast-vpk-pack.exe .\my_addon -o .\dist\my_addon.vpk --split 1GiB

# 在构建脚本中限制工作线程，只输出错误
.\fast-vpk-pack.exe .\my_addon --split 512MB -j 8 --quiet
if ($LASTEXITCODE -ne 0) { throw "VPK 打包失败" }
```

默认单包。**整个 VPK 含文件头、索引、数据和校验区超过 2 GiB 时会报错**，请显式指定 `--split`。不会自动切换模式。

分包示例会生成 `my_addon_dir.vpk` 索引和 `my_addon_000.vpk`、`my_addon_001.vpk` 等数据卷。使用时打开索引，全部文件须放在同一目录。每个源文件完整地放入一个卷，单个文件超过指定大小会报错。数据卷限制不包括独立的索引文件。

## 参数

| 参数                          | 作用                                                                                               |
| ----------------------------- | -------------------------------------------------------------------------------------------------- |
| `-o, --output <路径>`         | 指定以 `.vpk` 结尾的输出名。分包时传基本文件名，例如 `pak01.vpk`                                   |
| `--split <大小>`              | 每个数据卷的硬上限。正整数，最大 2 GiB。无单位表示字节。MB、GB 按 1000 进制，MiB、GiB 按 1024 进制 |
| `--no-vpkignore`              | 关闭自动加载，将根目录的 `.vpkignore` 作为普通文件处理                                             |
| `--exclude <模式>`            | 排除匹配路径，可重复                                                                               |
| `--exclude-from <文件>`       | 加载 UTF-8 规则文件，可重复                                                                        |
| `-j, --threads <数量>`        | 1 到 256。默认按可用逻辑处理器数选择，最多 12 个                                                   |
| `-q, --quiet`                 | 关闭进度和完成信息，保留错误                                                                       |
| `-h, --help`、`-V, --version` | 查看帮助或版本                                                                                     |

进度和错误写入标准错误流。退出码 0 表示成功，1 表示打包失败，2 表示命令行参数解析失败。

## 包内路径与 Dota 2 兼容性

从 v0.1.1 起，打包器会将包内目录、文件名和扩展名中的 ASCII 字母 `A–Z` 转为 `a–z`。例如 `Scripts/AI/Boss.LUA` 会写成 `scripts/ai/boss.lua`。非 ASCII 字符、源文件名、文件内容和输出 VPK 文件名保持不变。

排除规则先按原始路径匹配。若两个待打包文件转小写后同名，或同一路径同时对应文件和目录，程序会在写入归档前报错并列出两条源路径。请重命名或排除其中一个文件。

**升级旧包时请从源目录重新打包。** 旧包中含大写字母的路径可能导致 Dota 2 找不到资源。分包时文件顺序和偏移可能变化，请同时替换索引和所有数据卷。

## 排除规则

将 UTF-8 编码的 `.vpkignore` 放在输入根目录，程序会自动应用其中的规则并排除该文件本身。子目录的 `.vpkignore` 和所有 `.gitignore` 均作为普通文件处理。

默认包含隐藏文件、无扩展名文件、空文件和嵌套的 `.vpk`。空目录没有 VPK 条目。跳过符号链接、Windows 重解析点和其他非普通文件。

```powershell
.\fast-vpk-pack.exe .\my_addon --exclude "*.sqlite3" --exclude ".git/**"
.\fast-vpk-pack.exe .\my_addon --exclude-from .\extra.rules --exclude "!cache/keep.txt"
```

以下为 `my_addon/.vpkignore` 示例。

```gitignore
# 忽略缓存和编辑器配置
*.sqlite3
.vscode/
cache/
# 仅匹配根目录下的临时文件夹
/temp/
# 匹配任意层级中的单字符编号
scripts/**/debug?.lua
!scripts/tools/debug1.lua
```

- 路径相对于输入目录，使用 `/`，区分大小写。规则文件路径相对于命令行的当前目录。
- `*` 匹配单层内的字符，`**` 可跨目录，`?` 匹配单个字符，`!` 恢复匹配项。空行与开头为 `#` 的注释会跳过。
- 先读取输入根目录的 `.vpkignore`，再依次读取 `--exclude-from` 文件，最后依次应用 `--exclude` 参数。同一路径最后一条匹配生效，文件直接匹配优先于父目录规则，可从已排除的目录中恢复具体文件。
- 使用 v0.1.1 及更早版本时，需显式添加 `--exclude-from .\my_addon\.vpkignore --exclude '/.vpkignore'`。

## 覆盖与资源占用

建议使用独立输出目录。重复打包会替换目标文件，自动跳过输入目录内本次目标对应的旧包。新数据先写到输出目录下的临时目录，须留足容纳整套新包的空间。发布新分卷时最后替换索引，并清理旧索引中可确认的多余卷。切换到分包模式时保留原有独立单包。

发布期间发生普通文件操作错误会尝试恢复备份。多个分卷无法作为一个整体原子替换。不要同时向同一目标打包，打包期间请避免修改源文件。强制结束进程或断电可能留下以 `.fast-vpk-` 开头的临时目录。

程序并行扫描、读取和计算每个文件的 CRC32，按预先规划的偏移写入，合并小文件的写操作。每个活跃写入任务使用 1 MiB 缓冲区，索引和路径信息另占内存。单包还需要读取临时包的数据区计算整个包的 MD5，分包的索引校验无需重读各数据卷。

## 从源码构建

使用 Rust stable 和 Windows MSVC C++ 构建工具。在项目根目录运行以下命令。

```powershell
cargo build --release --locked
cargo test --locked
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
```

生成的程序位于 `target\release\fast-vpk-pack.exe`。

## GitHub 自动发布

每个 Release 提供独立的 `fast-vpk-pack.exe`、包含程序和双语说明的 `fast-vpk-pack-vX.Y.Z-win-x64.zip`，以及 `SHA256SUMS.txt`。下载后可运行 `Get-FileHash .\fast-vpk-pack.exe -Algorithm SHA256`，与校验文件中的对应记录比对。校验 ZIP 时将命令中的文件名替换为压缩包名。

发布前先提交 `Cargo.toml` 中的版本号和更新后的 `Cargo.lock`，再将同版本的正式标签推送到 GitHub。以 0.1.1 为例，在准备发布的提交上运行以下命令。

```powershell
git tag -a v0.1.1 -m "fast-vpk-pack v0.1.1"
git push origin v0.1.1
```

推送到 `master` 或手动运行 [Release Windows x64](https://github.com/robincodex/fast-vpk-pack/actions/workflows/release.yml) 时，GitHub Actions 会检查格式、运行 Clippy 和常规测试，然后构建并验证 Windows x64 发布包。只有推送与项目版本一致的 `vX.Y.Z` 标签才会创建 Release 并自动生成发布说明。[外部兼容性测试](docs/validation.md) 依赖本机工具，需单独执行。

## 兼容性实测（v0.1.1）

- Dota 2 的 `resourceinfo.exe` 在单包和分包中均成功读取了 5 种路径大小写组合的纹理。`vpk.exe` 和 Source2Viewer-CLI 分别从两种包中提取了 361 个脚本，路径和内容全部符合预期。
- 重新打包一个包含 61,912 个文件的项目后，142 条 Lua 路径转为小写。所有文件内容逐字节一致，`vpk.exe` 按小写路径成功提取这 142 个脚本，Source2Viewer-CLI 整包校验通过。尚未在游戏内验证 Lua 执行。

## 本机性能实测（v0.1.0）

Windows x64，输入为 D 盘上的 `infinite_helix2`，输出到 E 盘。原目录 45,347 个文件，共 6,774,018,404 字节。两边都按 1 GiB 分包，以下为进程外计时，包含进程启动、扫描、写入和正常退出。各轮串行运行，没有强制清空系统缓存。

| 工具                                         |      首轮 |      复测 | 归档文件数 |
| -------------------------------------------- | --------: | --------: | ---------: |
| 工作区原有 `vpk.exe -M -c 1024`              | 138.97 秒 | 123.11 秒 |     45,345 |
| `fast-vpk-pack --split 1GiB`（自动 12 线程） |   4.83 秒 |   5.25 秒 |     45,347 |

旧工具通过目录联接读取同一份输入，跳过了 `materials/.gitignore` 和 `scripts/.vscode/settings.json`。新工具复测时峰值工作集约 42 MiB。速度会受磁盘、缓存、后台负载和文件分布影响。

- 用原有 `vpk.exe l` 列出了全部 45,347 个条目。VpkExtract 解包后逐文件比对相对路径和 SHA-256，全部一致。
- 独立读取 v2 索引并校验三个 MD5 字段及每个文件的 CRC32，全部通过。使用 16 线程重新打包，索引与 7 个数据卷的 SHA-256 均与首次默认配置一致。
- 完整 6.31 GiB 分包通过了 Source2Viewer-CLI 的 `--vpk_verify`。
