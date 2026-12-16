//! Opt-in compatibility test. See docs/validation.md for the external tools.
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const FOLDER: &str = "vscripts/modifiers";

fn run(cmd: &mut Command) -> Result<()> {
    let output = cmd.output().with_context(|| format!("启动失败：{cmd:?}"))?;
    ensure!(
        output.status.success(),
        "{cmd:?} 返回 {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

// Use the filesystem as the reference, independently of the packer's scanner.
fn files(root: &Path, start: &Path) -> Result<BTreeSet<String>> {
    let mut paths = BTreeSet::new();
    let mut pending = vec![start.to_owned()];
    while let Some(dir) = pending.pop() {
        for item in fs::read_dir(&dir).with_context(|| format!("读取目录 {}", dir.display()))? {
            let item = item?;
            let path = item.path();
            if item.file_type()?.is_dir() {
                pending.push(path);
            } else {
                ensure!(
                    item.file_type()?.is_file(),
                    "非普通文件：{}",
                    path.display()
                );
                paths.insert(
                    path.strip_prefix(root)?
                        .to_str()
                        .context("非 UTF-8 路径")?
                        .replace('\\', "/"),
                );
            }
        }
    }
    Ok(paths)
}

fn compare(source: &Path, expected: &BTreeSet<String>, out: &Path) -> Result<u64> {
    let actual = files(out, out)?;
    ensure!(
        actual == *expected,
        "{} 应有 {} 个文件，实际 {} 个。缺失 {:?}，多余 {:?}",
        out.display(),
        expected.len(),
        actual.len(),
        expected.difference(&actual).take(5).collect::<Vec<_>>(),
        actual.difference(expected).take(5).collect::<Vec<_>>()
    );
    let mut total = 0;
    for name in expected {
        let original = fs::read(source.join(name))?;
        ensure!(
            original == fs::read(out.join(name))?,
            "内容不一致：{}",
            out.join(name).display()
        );
        total += original.len() as u64;
    }
    Ok(total)
}

fn extract_vpk(tool: &Path, archive: &Path, expected: &BTreeSet<String>, out: &Path) -> Result<()> {
    // vpk x takes individual filenames and doesn't create parent directories.
    // Limit command length and verify results even on exit code 0 (missing entries).
    let mut batch = Vec::new();
    let mut length = 0;
    for name in expected {
        fs::create_dir_all(out.join(name).parent().unwrap())?;
        if length + name.len() > 16000 {
            run(Command::new(tool)
                .current_dir(out)
                .arg("x")
                .arg(archive)
                .args(&batch))?;
            batch.clear();
            length = 0;
        }
        batch.push(name);
        length += name.len() + 3;
    }
    run(Command::new(tool)
        .current_dir(out)
        .arg("x")
        .arg(archive)
        .args(batch))
}

fn fixture(root: &Path) -> Result<()> {
    let folder = root.join(FOLDER);
    fs::create_dir_all(folder.join("nested"))?;
    fs::write(folder.join("first.lua"), vec![0x31; 1_200_000])?;
    fs::write(folder.join("nested/second.lua"), vec![0xaf; 1_100_000])?;
    fs::write(folder.join("nested/third.lua"), b"return true\n")?;
    // The trailing slash in the Source2Viewer path filter must exclude this sibling.
    fs::create_dir_all(root.join("vscripts/modifiers_extra"))?;
    fs::write(root.join("vscripts/modifiers_extra/other.lua"), b"outside")?;
    Ok(())
}

#[test]
#[ignore = "需要 vpk.exe 和 Source2Viewer-CLI.exe，见 docs/validation.md"]
fn extract_folder_with_both_tools() -> Result<()> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let vpk = repo.join("vpk.exe");
    let viewer = env::var_os("SOURCE2VIEWER_CLI")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo.join("artifacts/vrf/bin/CLI/release/Source2Viewer-CLI.exe"));
    ensure!(vpk.is_file(), "请将 vpk.exe 放在项目根目录");
    ensure!(
        viewer.is_file(),
        "请将 SOURCE2VIEWER_CLI 设置为 Source2Viewer-CLI 可执行文件的路径"
    );
    let artifacts = repo.join("artifacts");
    fs::create_dir_all(&artifacts)?;
    let temp = tempfile::Builder::new()
        .prefix("extract-")
        .tempdir_in(artifacts)?;
    let source = if let Some(scripts) = env::var_os("VPK_TEST_SCRIPTS") {
        PathBuf::from(scripts)
    } else {
        let root = temp.path().join("scripts");
        fixture(&root)?;
        root
    };
    let expected = files(&source, &source.join(FOLDER))?;
    ensure!(!expected.is_empty(), "目标目录为空");
    for split in [false, true] {
        let dir = temp.path().join(if split { "split" } else { "single" });
        fs::create_dir(&dir)?;
        let mut pack = Command::new(env!("CARGO_BIN_EXE_fast-vpk-pack"));
        pack.arg(&source).arg("-o").arg(dir.join("pak.vpk"));
        if split {
            pack.args(["--split", "2MiB"]);
        }
        run(&mut pack)?;
        let archive = dir.join(if split { "pak_dir.vpk" } else { "pak.vpk" });
        if split {
            ensure!(dir.join("pak_001.vpk").is_file(), "样本未覆盖多卷");
        }
        let out_vpk = dir.join("vpk");
        let out_viewer = dir.join("viewer");
        fs::create_dir(&out_viewer)?;
        extract_vpk(&vpk, &archive, &expected, &out_vpk)?;
        run(Command::new(&viewer)
            .arg("-i")
            .arg(&archive)
            .arg("-o")
            .arg(&out_viewer)
            .arg("-f")
            .arg(format!("{FOLDER}/")))?;
        for out in [&out_vpk, &out_viewer] {
            let bytes = compare(&source, &expected, out)?;
            println!(
                "{}：{} 个文件，{bytes} 字节，路径和内容一致",
                out.display(),
                expected.len()
            );
        }
    }
    Ok(())
}
