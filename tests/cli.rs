use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use tempfile::{TempDir, tempdir};

const MIB: usize = 1024 * 1024;

fn project(files: &[(&str, &[u8])]) -> TempDir {
    let dir = tempdir().unwrap();
    for (name, bytes) in files {
        let path = dir.path().join("addon").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    dir
}

fn pack(dir: &TempDir, args: &[&str], success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_fast-vpk-pack"))
        .current_dir(dir.path())
        .args(["addon", "--quiet"])
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.success(), success, "{output:?}");
    if success {
        assert!(output.stdout.is_empty() && stderr.is_empty(), "{output:?}");
    } else {
        assert!(!stderr.is_empty(), "失败时缺少错误提示");
    }
    stderr.into_owned()
}

fn take<const N: usize>(input: &mut &[u8]) -> [u8; N] {
    let (prefix, tail) = input.split_first_chunk().unwrap();
    *input = tail;
    *prefix
}

fn string<'a>(input: &mut &'a [u8]) -> &'a str {
    let len = input.iter().position(|&b| b == 0).unwrap();
    let (prefix, tail) = input.split_at(len);
    *input = &tail[1..];
    std::str::from_utf8(prefix).unwrap()
}

// Decode independently of the packer so that wrong offsets and tree sizes are observable.
fn verify(index: &Path, files: &[(&str, &[u8])]) {
    let mut expected: BTreeMap<_, _> = files.iter().copied().collect();
    let bytes = fs::read(index).unwrap();
    let mut input = bytes.as_slice();
    assert_eq!(u32::from_le_bytes(take(&mut input)), 0x55aa1234);
    let version = u32::from_le_bytes(take(&mut input));
    let tree_size = u32::from_le_bytes(take(&mut input)) as usize;
    let data_size = match version {
        1 => input.len() - tree_size,
        2 => {
            let sizes = [(); 4].map(|_| u32::from_le_bytes(take(&mut input)) as usize);
            assert_eq!(input.len(), tree_size + sizes.iter().sum::<usize>());
            sizes[0]
        }
        _ => panic!("未知 VPK 版本 {version}"),
    };
    let (mut tree, rest) = input.split_at(tree_size);
    let inline = &rest[..data_size];
    let stem = index.file_stem().unwrap().to_str().unwrap();
    let mut volumes = BTreeMap::new();
    loop {
        let ext = string(&mut tree);
        if ext.is_empty() {
            break;
        }
        loop {
            let folder = string(&mut tree);
            if folder.is_empty() {
                break;
            }
            loop {
                let name = string(&mut tree);
                if name.is_empty() {
                    break;
                }
                let mut path = String::new();
                if folder != " " {
                    path.push_str(folder);
                    path.push('/');
                }
                path.push_str(name);
                if ext != " " {
                    path.push('.');
                    path.push_str(ext);
                }
                let crc = u32::from_le_bytes(take(&mut tree));
                let preload = u16::from_le_bytes(take(&mut tree)) as usize;
                let archive = u16::from_le_bytes(take(&mut tree));
                let offset = u32::from_le_bytes(take(&mut tree)) as usize;
                let size = u32::from_le_bytes(take(&mut tree)) as usize;
                assert_eq!(take::<2>(&mut tree), [0xff, 0xff]);
                let mut actual = tree[..preload].to_vec();
                tree = &tree[preload..];
                let data = if archive == 0x7fff {
                    inline
                } else {
                    volumes
                        .entry(archive)
                        .or_insert_with(|| {
                            let prefix = stem.strip_suffix("_dir").unwrap();
                            fs::read(index.with_file_name(format!("{prefix}_{archive:03}.vpk")))
                                .unwrap()
                        })
                        .as_slice()
                };
                actual.extend_from_slice(&data[offset..offset + size]);
                assert_eq!(crc32fast::hash(&actual), crc, "CRC 错误 {path}");
                let wanted = expected
                    .remove(path.as_str())
                    .unwrap_or_else(|| panic!("重复或多余的条目 {path}"));
                assert!(actual == wanted, "内容错误 {path}");
            }
        }
    }
    assert!(tree.is_empty(), "目录树结束位置错误");
    assert!(expected.is_empty(), "缺少条目 {:?}", expected.keys());
}

#[test]
fn archive_paths_are_ascii_lowercase_with_unchanged_contents() {
    let cases: &[(&str, &str, &[u8])] = &[
        ("README", "readme", b"root"),
        (".gitignore", ".gitignore", b"*.vpk"),
        ("maps/nested.VPK", "maps/nested.vpk", b"\x00\x01\xfe\xff"),
        (
            "lua/技能.alvíss.test.lua",
            "lua/技能.alvíss.test.lua",
            b"abc",
        ),
        ("lua/empty.lua", "lua/empty.lua", b""),
        (
            "Mixed Case/sub/NoExtension",
            "mixed case/sub/noextension",
            b"123456789",
        ),
        ("other/empty.lua", "other/empty.lua", b"not empty"),
        (".vscode/settings.json", ".vscode/settings.json", b"{}"),
        (
            "Scripts/AI/Boss_01.LUA",
            "scripts/ai/boss_01.lua",
            b"MixedCaseContent",
        ),
        (
            "Scripts/AI/É技能.Foo.VTEX_C",
            "scripts/ai/É技能.foo.vtex_c",
            b"texture",
        ),
        (".Hidden/.ENV", ".hidden/.env", b"dotfile"),
    ];
    let files: Vec<_> = cases.iter().map(|&(src, _, bytes)| (src, bytes)).collect();
    let expected: Vec<_> = cases.iter().map(|&(_, dst, bytes)| (dst, bytes)).collect();
    let dir = project(&files);
    pack(&dir, &["-j", "2"], true);
    verify(&dir.path().join("addon.vpk"), &expected);
    pack(&dir, &["--split", "16", "-o", "MyAddon.vpk"], true);
    verify(&dir.path().join("MyAddon_dir.vpk"), &expected);
    assert!(dir.path().join("MyAddon_001.vpk").is_file());
    let names: Vec<_> = fs::read_dir(dir.path().join("addon/Scripts/AI"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(names.iter().any(|name| name == "Boss_01.LUA"));
}

#[test]
fn exclusions_use_the_original_case_before_archive_normalization() {
    let dir = project(&[("Keep/File.LUA", b"yes"), ("Hide/File.LUA", b"no")]);
    pack(&dir, &["--exclude", "keep/", "--exclude", "Hide/"], true);
    verify(&dir.path().join("addon.vpk"), &[("keep/file.lua", b"yes")]);
}

#[test]
fn root_vpkignore_filters_single_and_split_archives() {
    let files: &[(&str, &[u8])] = &[
        ("keep.lua", b"a"),
        ("sub/.vpkignore", b"*.lua"),
        (
            ".vpkignore",
            b"*.bin\n*.exe\n*.dll\n*.cfg\ncustom_game_whitelist.txt\ntools_thumbnail_*",
        ),
        ("tools_asset_info.bin", b"b"),
        ("bin/tool.exe", b"c"),
        ("lib.dll", b"d"),
        ("panorama_debugger.cfg", b"e"),
        ("resource/custom_game_whitelist.txt", b"f"),
        ("tools_thumbnail_cache.sqlite3-wal", b"g"),
    ];
    let dir = project(files);
    pack(&dir, &[], true);
    verify(&dir.path().join("addon.vpk"), &files[..2]);
    pack(&dir, &["--split", "5"], true);
    verify(&dir.path().join("addon_dir.vpk"), &files[..2]);
    pack(&dir, &["--no-vpkignore"], true);
    verify(&dir.path().join("addon.vpk"), files);
}

#[test]
fn root_vpkignore_precedes_explicit_rules_and_reports_errors() {
    let dir = project(&[(".vpkignore", b"*.bin"), ("a.bin", b"a"), ("b.bin", b"b")]);
    fs::write(dir.path().join("extra.rules"), "!*.bin\n").unwrap();
    pack(
        &dir,
        &["--exclude-from", "extra.rules", "--exclude", "b.bin"],
        true,
    );
    verify(&dir.path().join("addon.vpk"), &[("a.bin", b"a")]);
    fs::write(dir.path().join("addon/.vpkignore"), "[").unwrap();
    assert!(pack(&dir, &[], false).contains(".vpkignore"));
    verify(&dir.path().join("addon.vpk"), &[("a.bin", b"a")]);
}

#[test]
fn explicit_rules_and_negation_use_the_working_directory() {
    let files: &[(&str, &[u8])] = &[
        ("keep.lua", b"a"),
        ("scripts/deep/k1.txt", b"b"),
        ("scripts/deep/k11.txt", b"c"),
        ("cache/data.bin", b"d"),
        ("tools.sqlite3", b"e"),
        ("ignored.txt", b"f"),
    ];
    let dir = project(files);
    fs::write(
        dir.path().join(".vpkignore"),
        "# comment\n\n*.txt\n!scripts/**/k?.txt\ncache/\n",
    )
    .unwrap();
    pack(
        &dir,
        &[
            "--exclude-from",
            ".vpkignore",
            "--exclude",
            "*.sqlite3",
            "-o",
            "filtered.vpk",
        ],
        true,
    );
    verify(&dir.path().join("filtered.vpk"), &files[..2]);
}

#[test]
fn repacking_split_output_retires_only_obsolete_volumes() {
    let (a, b, c) = (vec![1; 600_000], vec![2; 600_000], vec![3; 600_000]);
    let files: &[(&str, &[u8])] = &[
        ("a.bin", &a),
        ("b.bin", &b),
        ("c.bin", &c),
        ("d.bin", b"tail"),
    ];
    let dir = project(files);
    let root = dir.path();
    let index = root.join("pak_dir.vpk");
    let args = ["-o", "pak.vpk", "--split", "1MiB"];
    pack(&dir, &args, true);
    verify(&index, files);
    for i in 0..3 {
        let volume = root.join(format!("pak_{i:03}.vpk"));
        assert!(fs::metadata(volume).unwrap().len() <= MIB as u64);
    }
    fs::write(root.join("other_002.vpk"), b"unrelated").unwrap();
    fs::write(root.join("addon/b.bin"), b"new b").unwrap();
    fs::write(root.join("addon/c.bin"), b"new c").unwrap();
    pack(&dir, &args, true);
    verify(
        &index,
        &[files[0], ("b.bin", b"new b"), ("c.bin", b"new c"), files[3]],
    );
    assert!(root.join("pak_000.vpk").is_file());
    assert!(!root.join("pak_001.vpk").exists());
    assert!(!root.join("pak_002.vpk").exists());
    assert_eq!(fs::read(root.join("other_002.vpk")).unwrap(), b"unrelated");
}

#[test]
fn oversized_entry_preserves_previous_split_package() {
    let data = vec![0xaa; MIB];
    let files: &[(&str, &[u8])] = &[("exact.bin", &data)];
    let dir = project(files);
    let args = ["--split", "1MiB"];
    pack(&dir, &args, true);
    let index = dir.path().join("addon_dir.vpk");
    verify(&index, files);
    fs::write(dir.path().join("addon/too_large.bin"), vec![0; MIB + 1]).unwrap();
    pack(&dir, &args, false);
    verify(&index, files);
}

#[test]
fn single_file_limit_includes_header_and_tree() {
    // 256 paths count as 2 GiB of data while using only 8 MiB on disk.
    let dir = project(&[("source.bin", &vec![0; 8 * MIB])]);
    let root = dir.path();
    for i in 1..256 {
        fs::hard_link(
            root.join("addon/source.bin"),
            root.join(format!("addon/{i}.bin")),
        )
        .unwrap();
    }
    fs::write(root.join("addon.vpk"), b"original").unwrap();
    let error = pack(&dir, &[], false);
    assert!(error.contains("--split"), "{error}");
    assert_eq!(fs::read(root.join("addon.vpk")).unwrap(), b"original");
    assert!(!root.join("addon_dir.vpk").exists());
    assert!(!root.join("addon_000.vpk").exists());
}

#[test]
fn repeated_build_inside_input_does_not_include_previous_output() {
    let files: &[(&str, &[u8])] = &[("a.txt", b"hello"), ("dist/test_999.vpk", b"unrelated")];
    let dir = project(files);
    let dest = dir.path().join("addon/dist");
    for args in [
        vec!["-o", "addon/dist/test.vpk"],
        vec!["-o", "addon/dist/test.vpk", "--split", "10"],
    ] {
        for _ in 0..2 {
            pack(&dir, &args, true);
            let name = if args.len() == 2 {
                "test.vpk"
            } else {
                "test_dir.vpk"
            };
            verify(&dest.join(name), files);
        }
    }
    pack(&dir, &["-o", "addon/dist/test.vpk"], true);
    verify(&dest.join("test.vpk"), files);
    assert!(!dest.join("test_dir.vpk").exists());
    assert!(!dest.join("test_000.vpk").exists());
    assert!(dest.join("test_999.vpk").exists());
}

#[test]
fn split_refuses_to_overwrite_an_unrelated_source_volume() {
    let dir = project(&[("test_000.vpk", b"existing")]);
    pack(&dir, &["-o", "addon/test.vpk", "--split", "1MiB"], false);
    assert_eq!(
        fs::read(dir.path().join("addon/test_000.vpk")).unwrap(),
        b"existing"
    );
}

#[test]
fn excluding_all_entries_retires_previous_data_without_orphan_volumes() {
    let dir = project(&[("a.txt", b"hello")]);
    let args = ["--split", "1MiB"];
    pack(&dir, &args, true);
    let data = dir.path().join("addon_000.vpk");
    assert!(data.exists());
    pack(&dir, &["--split", "1MiB", "--exclude", "*"], true);
    assert!(!data.exists());
    verify(&dir.path().join("addon_dir.vpk"), &[]);
}

#[test]
fn invalid_arguments_explain_the_error_even_in_quiet_mode() {
    for (args, message) in [
        (vec!["--quiet"], "输入目录"),
        (vec!["--quiet", ".", "-j", "0"], "线程数"),
        (vec!["--quiet", ".", "--split", "4GiB"], "2 GiB"),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_fast-vpk-pack"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(String::from_utf8(result.stderr).unwrap().contains(message));
    }
}
