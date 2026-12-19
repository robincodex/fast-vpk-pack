# fast-vpk-pack

English | [简体中文](README.zh-CN.md)

Pack a directory into a Source 2 VPK v2 archive. This Rust CLI supports single files and split archives, with parallel reads and CRC32 checksums. It only packs files.

## Quick start

Download the Windows x64 ZIP from [GitHub Releases](https://github.com/robincodex/fast-vpk-pack/releases/latest), extract it, and open PowerShell in the directory containing `fast-vpk-pack.exe`. The CLI displays help, progress, and errors in Chinese.

The first argument is the input directory. Archive paths start immediately below it.

```powershell
# Write my_addon.vpk next to my_addon
.\fast-vpk-pack.exe .\my_addon

# Create missing output directories automatically
.\fast-vpk-pack.exe .\my_addon -o .\dist\my_addon.vpk

# Split a large project into volumes of up to 1 GiB
.\fast-vpk-pack.exe .\my_addon -o .\dist\my_addon.vpk --split 1GiB

# Limit worker threads and print only errors in a build script
.\fast-vpk-pack.exe .\my_addon --split 512MB -j 8 --quiet
if ($LASTEXITCODE -ne 0) { throw "VPK packing failed" }
```

The default is a single VPK. **If the complete file exceeds 2 GiB**, including its header, index, data, and checksums, the command fails. Use `--split` to request multiple volumes explicitly.

The split example creates an index named `my_addon_dir.vpk` and data files named `my_addon_000.vpk`, `my_addon_001.vpk`, and so on. Keep them together and open the index. Each source file must fit entirely within one volume. The size limit applies to each data volume and excludes the separate index.

## Options

| Option                        | Description                                                                                                                             |
| ----------------------------- | --------------------------------------------------------------------------------------------------------------------------------------- |
| `-o, --output <path>`         | Output name ending in `.vpk`. For split archives, pass a base name such as `pak01.vpk`.                                                 |
| `--split <size>`              | Maximum size per volume, up to 2 GiB. Use a positive integer. A bare number means bytes. MB and GB are decimal, MiB and GiB are binary. |
| `--no-vpkignore`              | Treat the root `.vpkignore` as an ordinary file and disable automatic rule loading.                                                     |
| `--exclude <pattern>`         | Exclude matching paths. Repeat for multiple patterns.                                                                                   |
| `--exclude-from <file>`       | Load rules from a UTF-8 file. Repeat to load multiple files.                                                                            |
| `-j, --threads <count>`       | Use 1 to 256 workers. The default is the number of available logical processors, capped at 12.                                          |
| `-q, --quiet`                 | Suppress progress and completion messages. Errors remain visible.                                                                       |
| `-h, --help`, `-V, --version` | Show help or print the version.                                                                                                         |

Progress and errors go to stderr. Exit codes are 0 for success, 1 for a packing failure, and 2 for invalid arguments.

## Archive paths and Dota 2

Starting with v0.1.1, the packer converts ASCII `A–Z` to `a–z` in archive directories, filenames, and extensions. For example, `Scripts/AI/Boss.LUA` becomes `scripts/ai/boss.lua`. Non-ASCII characters, source files, file contents, and the output VPK filename stay unchanged.

Exclusions match the original paths first. If two included files map to the same path, or a file would share a path with a directory, the packer reports both source paths and stops before writing the archive. Rename or exclude one of the conflicting files.

**Upgrading an existing addon?** Repack it from the source directory. Mixed-case entries in older archives can fail Dota 2 resource lookups. For split archives, replace the index and all data volumes together because file order and offsets can change.

## Exclusion rules

Put a UTF-8 `.vpkignore` in the input directory to apply exclusions automatically. The packer omits this file from the archive. Nested `.vpkignore` files and all `.gitignore` files are ordinary files.

By default, the packer includes hidden files, extensionless files, empty files, and nested VPKs. Empty directories have no VPK entries. The scanner skips symbolic links, Windows reparse points, and other non-regular files.

```powershell
.\fast-vpk-pack.exe .\my_addon --exclude "*.sqlite3" --exclude ".git/**"
.\fast-vpk-pack.exe .\my_addon --exclude-from .\extra.rules --exclude "!cache/keep.txt"
```

Example `my_addon/.vpkignore` file

```gitignore
# Skip caches and editor settings
*.sqlite3
.vscode/
cache/
# Only match temp at the input root
/temp/
# Match one character after debug at any depth under scripts
scripts/**/debug?.lua
!scripts/tools/debug1.lua
```

- Patterns are case-sensitive and relative to the input root. Use `/` as the separator. Paths to rule files are relative to the current working directory.
- `*` matches within one path component, `**` spans directories, `?` matches one character, and `!` restores a match. Blank lines and comments beginning with `#` are ignored.
- Rules apply in this order — the root `.vpkignore`, each `--exclude-from` file, then each `--exclude` pattern. The last match for a given path wins. A direct file match takes precedence over a parent directory match, so you can restore a specific file inside an excluded folder.
- With v0.1.1 and earlier, pass `--exclude-from .\my_addon\.vpkignore --exclude '/.vpkignore'` explicitly.

## Overwrites and resource usage

Use a separate output directory when possible. Repacking replaces the target and skips previous output for that target inside the source tree. Allow enough disk space to stage a complete new archive in the output directory. For split archives, the packer publishes the index last and removes obsolete volumes identified by the previous index. Switching to split mode leaves an existing standalone VPK in place.

If a file operation fails during publication, the packer attempts to restore backups. Multiple volumes cannot be replaced atomically as a group. Avoid concurrent builds to the same target and keep inputs unchanged during packing. A forced exit or power loss may leave a temporary directory beginning with `.fast-vpk-`.

The packer scans and reads files in parallel, computes CRC32, and batches small writes at precomputed offsets. Each active writer uses a 1 MiB buffer, plus memory for paths and the index. A single-file build rereads staged data to compute the whole-file MD5. A split build computes the index checksums without rereading the data volumes.

## Build from source

Install stable Rust and the MSVC C++ build tools on Windows. Run these commands at the repository root.

```powershell
cargo build --release --locked
cargo test --locked
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
```

The executable is written to `target\release\fast-vpk-pack.exe`.

## GitHub Releases

Each release provides a standalone `fast-vpk-pack.exe`, a `fast-vpk-pack-vX.Y.Z-win-x64.zip` with the executable and both READMEs, and `SHA256SUMS.txt`. To verify a download, run `Get-FileHash .\fast-vpk-pack.exe -Algorithm SHA256` and compare the digest with its entry in `SHA256SUMS.txt`. Substitute the ZIP filename to verify the archive.

To publish, commit the version in `Cargo.toml` and the updated `Cargo.lock`, then push a matching stable version tag to GitHub. For version 0.1.1, run the following from the release commit.

```powershell
git tag -a v0.1.1 -m "fast-vpk-pack v0.1.1"
git push origin v0.1.1
```

Pushes to `master` and manual runs of [Release Windows x64](https://github.com/robincodex/fast-vpk-pack/actions/workflows/release.yml) check formatting, run Clippy and the standard tests, then build and verify the Windows x64 package. Only pushing a matching `vX.Y.Z` tag publishes a release with generated notes. The [external compatibility tests](docs/validation.md) require local tools and run separately.

## Compatibility checks (v0.1.1)

- Dota 2's `resourceinfo.exe` read all five texture path cases in both single and split archives. Both `vpk.exe` and Source2Viewer-CLI extracted 361 scripts from each archive layout with matching paths and contents.
- Repacking a 61,912-file addon changed 142 Lua paths. All file contents matched byte for byte, `vpk.exe` extracted all 142 scripts by their lowercase paths, and Source2Viewer-CLI verified the full archive. In-game Lua execution remains untested.

## Local benchmark (v0.1.0)

The Windows x64 test used `infinite_helix2` on drive D and wrote to drive E. The source contained 45,347 files totaling 6,774,018,404 bytes. Both tools targeted 1 GiB volumes. Wall time includes process startup, scanning, writing, and exit. Runs were sequential, with no forced cache flush.

| Tool                                                | First run | Second run | Files packed |
| --------------------------------------------------- | --------: | ---------: | -----------: |
| Existing `vpk.exe -M -c 1024`                       |  138.97 s |   123.11 s |       45,345 |
| `fast-vpk-pack --split 1GiB` (12 automatic workers) |    4.83 s |     5.25 s |       45,347 |

The existing tool accessed the same source through a directory junction and skipped `materials/.gitignore` and `scripts/.vscode/settings.json`. The new packer peaked at about 42 MiB of working memory on the second run. Performance depends on storage, cache state, background activity, and file sizes.

- `vpk.exe l` listed all 45,347 entries. After extraction with VpkExtract, every relative path and SHA-256 digest matched the source.
- Independent checks verified the three MD5 fields and every file's CRC32. Repacking with 16 threads produced identical SHA-256 digests for the index and all seven volumes.
- The full 6.31 GiB split archive passed Source2Viewer-CLI's `--vpk_verify`.
