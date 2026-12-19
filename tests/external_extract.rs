//! Opt-in compatibility tests. See docs/validation.md for the external tools.
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const FOLDER: &str = "vscripts/modifiers";

fn run(cmd: &mut Command) -> Result<Output> {
    let output = cmd.output().with_context(|| format!("启动失败：{cmd:?}"))?;
    ensure!(
        output.status.success(),
        "{cmd:?} 返回 {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}

fn tempdir() -> Result<tempfile::TempDir> {
    let artifacts = Path::new(env!("CARGO_MANIFEST_DIR")).join("artifacts");
    fs::create_dir_all(&artifacts)?;
    Ok(tempfile::Builder::new()
        .prefix("extract-")
        .tempdir_in(artifacts)?)
}

fn pack(source: &Path, dir: &Path, split_size: Option<u64>) -> Result<PathBuf> {
    fs::create_dir(dir)?;
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fast-vpk-pack"));
    cmd.arg(source).arg("-o").arg(dir.join("pak.vpk"));
    if let Some(size) = split_size {
        cmd.arg("--split").arg(size.to_string());
    }
    run(&mut cmd)?;
    if split_size.is_some() {
        ensure!(dir.join("pak_001.vpk").is_file(), "样本未覆盖多卷");
        Ok(dir.join("pak_dir.vpk"))
    } else {
        Ok(dir.join("pak.vpk"))
    }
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

fn compare(source: &Path, originals: &BTreeMap<String, String>, out: &Path) -> Result<u64> {
    let expected: BTreeSet<_> = originals.keys().cloned().collect();
    let actual = files(out, out)?;
    ensure!(
        actual == expected,
        "{} 应有 {} 个文件，实际 {} 个。缺失 {:?}，多余 {:?}",
        out.display(),
        expected.len(),
        actual.len(),
        expected.difference(&actual).take(5).collect::<Vec<_>>(),
        actual.difference(&expected).take(5).collect::<Vec<_>>()
    );
    let mut total = 0;
    for (name, source_name) in originals {
        let original = fs::read(source.join(source_name))?;
        ensure!(
            original == fs::read(out.join(name))?,
            "内容不一致：{}",
            out.join(name).display()
        );
        total += original.len() as u64;
    }
    Ok(total)
}

fn extract_vpk(
    tool: &Path,
    archive: &Path,
    originals: &BTreeMap<String, String>,
    out: &Path,
) -> Result<()> {
    // vpk x takes individual filenames and doesn't create parent directories.
    // Limit command length and verify results even on exit code 0 (missing entries).
    let mut batch = Vec::new();
    let mut length = 0;
    for name in originals.keys() {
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
        .args(batch))?;
    Ok(())
}

fn fixture(root: &Path) -> Result<()> {
    let folder = root.join(FOLDER);
    fs::create_dir_all(folder.join("Nested"))?;
    fs::write(folder.join("First.LUA"), vec![0x31; 1_200_000])?;
    fs::write(folder.join("Nested/Second.Lua"), vec![0xaf; 1_100_000])?;
    fs::write(folder.join("Nested/third.lua"), b"return true\n")?;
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
    let temp = tempdir()?;
    let source = if let Some(scripts) = env::var_os("VPK_TEST_SCRIPTS") {
        PathBuf::from(scripts)
    } else {
        let root = temp.path().join("scripts");
        fixture(&root)?;
        root
    };
    // The real scripts tree can contain large generated Lua files outside FOLDER.
    // Size a volume to fit its largest file while still exercising multiple volumes.
    let mut split_size = 1;
    let prefix = format!("{FOLDER}/");
    let mut originals = BTreeMap::new();
    for path in files(&source, &source)? {
        split_size = split_size.max(fs::metadata(source.join(&path))?.len());
        let name = path.to_ascii_lowercase();
        if name.starts_with(&prefix) {
            ensure!(
                originals.insert(name, path).is_none(),
                "测试输入小写化后重名"
            );
        }
    }
    ensure!(!originals.is_empty(), "目标目录为空");
    for split in [false, true] {
        let dir = temp.path().join(if split { "split" } else { "single" });
        let archive = pack(&source, &dir, split.then_some(split_size))?;
        let out_vpk = dir.join("vpk");
        let out_viewer = dir.join("viewer");
        fs::create_dir(&out_viewer)?;
        extract_vpk(&vpk, &archive, &originals, &out_vpk)?;
        run(Command::new(&viewer)
            .arg("-i")
            .arg(&archive)
            .arg("-o")
            .arg(&out_viewer)
            .arg("-f")
            .arg(&prefix))?;
        for out in [&out_vpk, &out_viewer] {
            let bytes = compare(&source, &originals, out)?;
            println!(
                "{}：{} 个文件，{bytes} 字节，路径和内容一致",
                out.display(),
                originals.len()
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "需要 DOTA_GAME_DIR 和真实的 VPK_TEST_TEXTURE 编译纹理，见 docs/validation.md"]
fn dota_loads_mixed_case_textures() -> Result<()> {
    let game = PathBuf::from(env::var_os("DOTA_GAME_DIR").context("请设置 DOTA_GAME_DIR")?);
    let texture =
        PathBuf::from(env::var_os("VPK_TEST_TEXTURE").context("请设置 VPK_TEST_TEXTURE")?);
    let tool = game.join("bin/win64/resourceinfo.exe");
    let size = fs::metadata(&texture)?.len();
    let temp = tempdir()?;
    let source = temp.path().join("addon");
    let names = [
        "materials/lower/ok.vtex_c",
        "materials/Upper/file.vtex_c",
        "materials/lower/Name.vtex_c",
        "materials/Upper/Name.vtex_c",
        "materials/lower/ext.VTEX_C",
    ];
    for name in names {
        let dest = source.join(name);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(&texture, dest)?;
    }

    // One texture per split volume tests both the index lookup and the volume number.
    for split in [false, true] {
        let dir = temp.path().join(if split { "split" } else { "single" });
        let archive = pack(&source, &dir, split.then_some(size))?;
        for name in names {
            let query = format!("{}/{}", archive.display(), name.to_ascii_lowercase());
            let output = run(Command::new(&tool)
                .arg("-game")
                .arg(game.join("dota"))
                .arg("-i")
                .arg(&query))?;
            let info = String::from_utf8_lossy(&output.stdout);
            ensure!(
                info.contains("Resource Type: vtex") && info.contains("Resource Blocks: Count"),
                "未读出编译纹理 {query}\n{info}"
            );
            println!("成功读取 {query}");
        }
    }
    Ok(())
}
