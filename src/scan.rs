use anyhow::{Context, Result, ensure};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use rayon::prelude::*;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct Source {
    pub path: PathBuf,
    pub relative: String,
    pub size: u64,
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

pub fn root_ignore_file(root: &Path) -> Result<Option<PathBuf>> {
    let path = root.join(".vpkignore");
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && !is_link(&meta) => Ok(Some(path.canonicalize()?)),
        Ok(_) => Ok(None),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("检查排除规则失败：{}", path.display())),
    }
}

pub fn scan(
    root: &Path,
    patterns: &[String],
    files: &[PathBuf],
    threads: usize,
) -> Result<Vec<Source>> {
    // Always match relative to the input, even if the rule file lives elsewhere.
    let mut builder = GitignoreBuilder::new(".");
    builder.allow_unclosed_class(false);
    for file in files {
        if let Some(error) = builder.add(file) {
            return Err(error).with_context(|| format!("读取排除规则失败：{}", file.display()));
        }
    }
    for pattern in patterns {
        builder
            .add_line(None, pattern)
            .with_context(|| format!("无效的排除规则：{pattern}"))?;
    }
    let rules = builder.build().context("编译排除规则失败")?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .context("创建扫描线程失败")?;

    // Read each level concurrently, without keeping parent directory handles open.
    let mut pending = vec![root.to_owned()];
    let mut sources = Vec::new();
    while !pending.is_empty() {
        let batches: Vec<_> = pool.install(|| {
            pending
                .par_iter()
                .map(|dir| {
                    read_directory(root, dir, &rules)
                        .with_context(|| format!("扫描目录失败：{}", dir.display()))
                })
                .collect::<Result<_>>()
        })?;
        pending.clear();
        for batch in batches {
            pending.extend(batch.directories);
            sources.extend(batch.sources);
        }
    }
    Ok(sources)
}

#[derive(Default)]
struct Batch {
    directories: Vec<PathBuf>,
    sources: Vec<Source>,
}

fn read_directory(root: &Path, dir: &Path, rules: &Gitignore) -> Result<Batch> {
    let mut batch = Batch::default();
    for item in fs::read_dir(dir)? {
        let entry = item?;
        let path = entry.path();
        // DirEntry::metadata never follows symlinks and reuses enumeration data on Windows.
        let meta = entry
            .metadata()
            .with_context(|| format!("读取文件信息失败：{}", path.display()))?;
        if is_link(&meta) {
            continue;
        }
        let relative = path.strip_prefix(root)?;
        if meta.is_dir() {
            // A later !pattern can re-include a file beneath an excluded directory.
            if rules.num_whitelists() != 0 || !rules.matched(relative, true).is_ignore() {
                batch.directories.push(path);
            }
        } else if meta.is_file()
            && !rules
                .matched_path_or_any_parents(relative, false)
                .is_ignore()
        {
            let name = relative
                .to_str()
                .with_context(|| format!("路径无法表示为 UTF-8：{}", path.display()))?;
            #[cfg(not(windows))]
            ensure!(!name.contains(['\\', ':']), "VPK 路径含非法字符：{name}");
            let relative = name.replace(std::path::MAIN_SEPARATOR, "/");
            ensure!(
                !relative.starts_with(" /") && !relative.ends_with(". "),
                "VPK 路径与保留标记冲突：{relative}"
            );
            batch.sources.push(Source {
                path,
                relative,
                size: meta.len(),
            });
        }
    }
    Ok(batch)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(sources: Vec<Source>) -> Vec<String> {
        let mut names: Vec<_> = sources.into_iter().map(|s| s.relative).collect();
        names.sort();
        names
    }

    #[test]
    fn preserves_hidden_ignored_and_extensionless_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        fs::create_dir(root.join(".git"))?;
        fs::create_dir(root.join("材质"))?;
        fs::write(root.join(".gitignore"), "*")?;
        fs::write(root.join(".git/HEAD"), "")?;
        fs::write(root.join("材质/Mïx name.vpk"), b"vpk")?;
        let sources = scan(&root, &[], &[], 2)?;
        for source in &sources {
            assert_eq!(source.size, fs::metadata(&source.path)?.len());
        }
        assert_eq!(
            names(sources),
            [".git/HEAD", ".gitignore", "材质/Mïx name.vpk"]
        );
        Ok(())
    }

    #[test]
    fn explicit_rules_use_input_root_and_allow_reinclusion() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("data");
        fs::create_dir_all(root.join("cache/sub"))?;
        fs::create_dir_all(root.join("assets/sub"))?;
        let rules = temp.path().join(".vpkignore");
        fs::write(
            &rules,
            "\u{feff}/root.txt\r\n# comment\r\ncache/\r\n*.tmp\r\n",
        )?;
        for path in [
            "root.txt",
            "assets/root.txt",
            "assets/sub/a1.dat",
            "assets/a10.dat",
            "cache/sub/drop",
            "cache/sub/keep.tmp",
            "other.tmp",
        ] {
            fs::write(root.join(path), "")?;
        }
        let patterns = ["assets/**/a?.dat".into(), "!cache/sub/keep.tmp".into()];
        let sources = scan(&root.canonicalize()?, &patterns, &[rules], 2)?;
        assert_eq!(
            names(sources),
            ["assets/a10.dat", "assets/root.txt", "cache/sub/keep.tmp"]
        );
        Ok(())
    }

    #[test]
    fn rejects_unreadable_or_invalid_rules() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        assert!(scan(root, &["[".into()], &[], 1).is_err());
        assert!(scan(root, &[], &[root.join("missing")], 1).is_err());
        Ok(())
    }
}
