use crate::{scan::Source, vpk::Plan, write::write_data};
use anyhow::{Context, Result, bail, ensure};
use md5::{Digest, Md5};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};
use tempfile::TempDir;

fn pop_string(tree: &mut &[u8]) -> Option<bool> {
    let n = tree.iter().position(|&b| b == 0)?;
    *tree = &tree[n + 1..];
    Some(n != 0)
}

// Only retire numbered files explicitly referenced by a valid old split index.
// Never glob the destination directory: similarly named VPKs can be unrelated.
fn previous_volumes(path: &Path) -> Option<BTreeSet<u16>> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mut header = [0; 28];
    file.read_exact(&mut header).ok()?;
    let field = |i: usize| u32::from_le_bytes(header[i * 4..i * 4 + 4].try_into().unwrap());
    if field(0) != 0x55aa1234
        || field(1) != 2
        || field(3) != 0
        || field(4) != 0
        || field(5) != 48
        || field(6) != 0
        || meta.len() != 28 + u64::from(field(2)) + 48
    {
        return None;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let (mut tree, hashes) = bytes.split_at_checked(field(2) as usize)?;
    if hashes.len() != 48 || Md5::digest(tree)[..] != hashes[..16] {
        return None;
    }
    let mut checksum = Md5::new();
    checksum.update(header);
    checksum.update(tree);
    checksum.update(&hashes[..32]);
    if checksum.finalize()[..] != hashes[32..] {
        return None;
    }
    let mut volumes = BTreeSet::new();
    while pop_string(&mut tree)? {
        while pop_string(&mut tree)? {
            while pop_string(&mut tree)? {
                let (entry, rest) = tree.split_first_chunk::<18>()?;
                if entry[16..] != [255, 255] {
                    return None;
                }
                let volume = u16::from_le_bytes([entry[6], entry[7]]);
                if volume >= 0x7fff {
                    return None;
                }
                volumes.insert(volume);
                tree = rest.get(u16::from_le_bytes([entry[4], entry[5]]) as usize..)?;
            }
        }
    }
    tree.is_empty().then_some(volumes)
}

// When -o points inside the input tree, exclude the previous output itself,
// but keep unrelated VPKs (including other numbered files) as ordinary inputs.
pub fn skip_previous(sources: &mut Vec<Source>, output: &Path, split: bool) -> Result<()> {
    let stem = output
        .file_stem()
        .and_then(|s| s.to_str())
        .context("无效的输出名称")?;
    let index = output.with_file_name(format!("{stem}_dir.vpk"));
    let mut skip = BTreeSet::new();
    let mut remember = |path: &Path| {
        if let Ok(actual) = path.canonicalize() {
            skip.insert(actual);
        }
    };
    remember(output);
    let old = previous_volumes(&index);
    if split || old.is_some() {
        remember(&index);
    }
    if let Some(volumes) = old {
        for n in volumes {
            remember(&output.with_file_name(format!("{stem}_{n:03}.vpk")));
        }
    }
    sources.retain(|source| !skip.contains(&source.path));
    Ok(())
}

fn regular(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) => {
            ensure!(meta.is_file(), "目标不是普通文件：{}", path.display());
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("无法检查输出路径 {}", path.display())),
    }
}

// Move old files aside before publishing new data. The index is always published last.
// If a rename fails, restore backups in reverse order, preserving them on failed rollback.
fn publish(staging: TempDir, new: &[(PathBuf, PathBuf)], obsolete: &[PathBuf]) -> Result<()> {
    if let [(tmp, dst)] = new
        && obsolete.is_empty()
    {
        fs::rename(tmp, dst).with_context(|| format!("无法替换 {}", dst.display()))?;
        return Ok(());
    }
    let mut backups = Vec::new();
    let mut published = Vec::new();
    let result: Result<()> = (|| {
        for dst in new.iter().rev().map(|p| &p.1).chain(obsolete) {
            if regular(dst)? {
                let backup = staging.path().join(format!("old-{}", backups.len()));
                fs::rename(dst, &backup)
                    .with_context(|| format!("无法备份旧文件 {}", dst.display()))?;
                backups.push((dst, backup));
            }
        }
        for (tmp, dst) in new {
            fs::rename(tmp, dst).with_context(|| format!("无法发布 {}", dst.display()))?;
            published.push((tmp, dst));
        }
        Ok(())
    })();
    if let Err(err) = result {
        let mut failed = false;
        for (tmp, dst) in published.into_iter().rev() {
            failed |= fs::rename(dst, tmp).is_err();
        }
        for (dst, backup) in backups.into_iter().rev() {
            failed |= fs::rename(backup, dst).is_err();
        }
        if failed {
            bail!(
                "{err:#}；部分文件未能恢复，请检查 {}",
                staging.keep().display()
            );
        }
        return Err(err);
    }
    staging.close().context("已发布新包，但旧包备份清理失败")?;
    Ok(())
}

pub fn build(
    plan: &mut Plan<'_>,
    output: &Path,
    threads: usize,
    progress: impl Fn(u64, usize) + Sync,
    finishing: impl FnOnce(),
) -> Result<PathBuf> {
    let parent = output.parent().context("无效的输出路径")?;
    let stem = output
        .file_stem()
        .and_then(|s| s.to_str())
        .context("输出名称必须是 UTF-8")?;
    let split_index = parent.join(format!("{stem}_dir.vpk"));
    let volume = |n: usize| parent.join(format!("{stem}_{n:03}.vpk"));
    let index = if plan.inline {
        output.to_owned()
    } else {
        split_index.clone()
    };
    let staging = tempfile::Builder::new()
        .prefix(".fast-vpk-")
        .tempdir_in(parent)?;
    let tmp_index = staging.path().join("index");
    let mut new = Vec::new();
    let mut paths = Vec::new();
    let index_file = File::create_new(&tmp_index)?;
    index_file.set_len(plan.index_size())?;
    if plan.inline {
        paths.push(tmp_index.clone());
    } else {
        for (n, &size) in plan.sizes.iter().enumerate() {
            let path = staging.path().join(n.to_string());
            File::create_new(&path)?.set_len(size)?;
            paths.push(path.clone());
            new.push((path, volume(n)));
        }
    }
    new.push((tmp_index, index.clone()));
    let mut conflicts = BTreeSet::new();
    for (_, dst) in &new {
        if regular(dst)? {
            conflicts.insert(dst.canonicalize()?);
        }
    }
    for entry in &plan.entries {
        ensure!(
            !conflicts.contains(&entry.source.path),
            "输出将覆盖输入文件 {}，请更换 -o 路径",
            entry.source.relative
        );
    }
    let crcs = write_data(plan, &paths, threads, progress)?;
    finishing();
    plan.finish(index_file, &crcs)?;
    let mut obsolete = Vec::new();
    if let Some(old) = previous_volumes(&split_index) {
        if plan.inline {
            obsolete.push(split_index);
        }
        for n in old {
            if plan.inline || usize::from(n) >= plan.sizes.len() {
                obsolete.push(volume(n.into()));
            }
        }
    }
    publish(staging, &new, &obsolete)?;
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_publish_restores_previous_set() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let staging = tempfile::tempdir_in(parent.path())?;
        let data = parent.path().join("a_000.vpk");
        let index = parent.path().join("a_dir.vpk");
        let tmp = staging.path().join("new");
        fs::write(&data, "old data")?;
        fs::write(&index, "old index")?;
        fs::write(&tmp, "new data")?;
        let new = [
            (tmp, data.clone()),
            (staging.path().join("missing"), index.clone()),
        ];
        assert!(publish(staging, &new, &[]).is_err());
        assert_eq!(fs::read(data)?, b"old data");
        assert_eq!(fs::read(index)?, b"old index");
        Ok(())
    }
}
