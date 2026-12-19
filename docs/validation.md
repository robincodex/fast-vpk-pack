# 验证与性能

## 自动回归

执行 [README 的构建与检查命令](../README.zh-CN.md)。调整格式或写入逻辑后，补跑 `cargo test --release --locked`。保留 `tests/cli.rs` 的独立二进制解析，不要从实现中复用读取或偏移计算逻辑。2 GiB 边界可以用计划测试和硬链接覆盖，避免检入大文件。

## 外部兼容性

1. 在独立的 `artifacts` 子目录生成单包和分包。用工作区自带的 `vpk.exe l` 检查列表，分包传入索引。
2. 用本机 VpkExtract 的 `-i <包或索引> -o <空目录>` 解压。按原始路径应用排除规则，再将预期路径的 ASCII 大写字母转为小写。严格核对实际路径大小写、文件数、字节总量和每个文件的 SHA-256，检查缺失和额外文件。测试源应包含 Unicode、点文件、空文件、嵌套 VPK 和无扩展名文件。
3. 独立计算目录树和校验区的摘要，按每个条目读取数据并比对 CRC32。原工具的 `checkhash` 可能仅报告 0 条缓存行，不能代替上述检查。
4. 更换线程数后比较整组产物的 SHA-256。与旧工具比对时注意它可能跳过点文件、改变大小写或使用本地代码页。

## 双工具目录解压测试

在项目根目录放置 `vpk.exe`。本机测试使用从 ValveResourceFormat 源码 `fde6474` 和已有 Release 核心库构建的 Source2Viewer-CLI 14.0.0。测试默认查找 `artifacts/vrf/bin/CLI/release/Source2Viewer-CLI.exe`，也可以用下面的环境变量指定其他位置。

```powershell
$env:SOURCE2VIEWER_CLI = 'C:\Tools\Source2Viewer-CLI.exe'
cargo test --release --locked --test external_extract extract_folder_with_both_tools -- --ignored --nocapture
```

测试需要外部工具，默认的 `cargo test` 会跳过它。显式运行时缺少任一工具会报错。默认生成跨卷样本，含混合大小写的目录、文件名、扩展名和名称前缀相同的相邻目录。也可以用真实项目的 `scripts` 目录替代样本。

```powershell
$env:VPK_TEST_SCRIPTS = 'D:\SteamLibrary\steamapps\common\dota 2 beta\game\dota_addons\infinite_helix2\scripts'
cargo test --release --locked --test external_extract extract_folder_with_both_tools -- --ignored --nocapture
Remove-Item Env:VPK_TEST_SCRIPTS
```

测试将整个输入分别打为单包和分包。分卷上限取整个输入中最大文件的字节数，要求至少生成两个数据卷。两种工具在各自的空目录提取 `vscripts/modifiers/`，严格比对小写化后的相对路径与原始文件的每个字节，多出或缺少文件都会失败。

- `vpk.exe x` 接受文件清单，须先创建父目录。测试从源目录枚举文件，分批调用，避免 Windows 命令行过长。不能只判断退出码。
- Source2Viewer-CLI 使用 `-i <索引或单包> -o <目录> -f vscripts/modifiers/`。末尾斜杠可避免前缀误匹配。不使用 `-d`，以便按原始字节比较。
- 在保留原始大小写的旧包中，本机 `vpk.exe l` 能列出 `Mixed/file.txt` 和 `lower/File.txt`，但 `vpk.exe x` 对这两项会报告找不到文件，退出码仍为 0。v0.1.1 起，测试按小写路径提取并检查实际文件。读取旧包中的混合大小写路径可用 Source2Viewer-CLI。

## Dota 2 包内路径查找

自动回归需要本机的 Dota 2 工具和一个可正常读取的编译纹理。将下面的纹理路径改为本地文件，测试会把它复制到临时目录。仓库不附带游戏资源。

```powershell
$env:DOTA_GAME_DIR = 'D:\SteamLibrary\steamapps\common\dota 2 beta\game'
$env:VPK_TEST_TEXTURE = 'C:\Fixtures\example.vtex_c'
cargo test --release --locked --test external_extract dota_loads_mixed_case_textures -- --ignored --nocapture
```

测试覆盖全小写、目录含大写、文件名含大写、两者都含大写和大写扩展名五种情况。分别写入单包和每卷一张纹理的分包，用 `resourceinfo.exe` 按小写路径读取，逐项确认纹理类型和资源块信息。

### 手动对照

能枚举目录树或解压整包，不代表游戏可以按路径逐项读取。排查进入地图后缺脚本或资源时，可用 Dota 2 自带的 `resourceinfo.exe` 做独立对照。取一个已验证可读的编译纹理，在测试目录内复制成 `materials/lower/ok.vtex_c`、`materials/Upper/file.vtex_c`、`materials/lower/Name.vtex_c` 和 `materials/Upper/Name.vtex_c`。将同一目录分别用两个工具分包，再逐个访问纹理。

```powershell
$game = 'D:\SteamLibrary\steamapps\common\dota 2 beta\game'
$index = (Resolve-Path '.\artifacts\sample_dir.vpk').Path
foreach ($name in 'lower/ok', 'Upper/file', 'lower/Name', 'Upper/Name') {
    & "$game\bin\win64\resourceinfo.exe" -game "$game\dota" -i "$index/materials/$name.vtex_c"
}
```

本机对照中，按原大小写写入索引时，只有全小写样本能读出纹理信息。将索引路径的 ASCII 大写字母转为小写并更新索引校验，保持卷号、偏移和数据不变，四项均能读取，与 `vpk.exe` 打包结果一致。做此类对照前，先确认小写化不会造成重名。

Lua 和 KV 是文本，不能用编译资源的头版本判断内容有效性。对这些文件用 `vpk.exe x` 单独提取并比对字节。遇到报错时应区分路径查找失败、源包缺少文件和脚本执行出错。实际客户端行为仍需结合对应版本的游戏日志确认。

## 性能复测

使用同一源目录和同一输出盘，串行运行 Release 构建与对照程序，记录线程数、是否重打、文件数量、字节数、耗时和缓存条件。用 `--split 1GiB` 对照 `vpk.exe -M -c 1024`，并核对实际卷长。旧工具会向输入目录的父目录写文件，先隔离基准输出。

完整的真实项目回归需要为基准包、新包、解包目录和替换临时数据预留空间。清理时仅处理本次生成且位于已核实测试目录内的文件。若使用目录联接访问输入，单独移除联接本身，切勿递归处理目标目录。
