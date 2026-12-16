use crate::vpk::{Entry, Plan};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
};

const BUFFER: usize = 1024 * 1024;
const MAX_FILES: usize = 64;

// Independent file handles keep seek cursors private to each worker. Adjacent
// small files share a single output write; large files stream through the same buffer.
struct Worker {
    buf: Vec<u8>,
    output: Option<(usize, File)>,
}

impl Worker {
    fn new() -> Self {
        Self {
            buf: vec![0; BUFFER],
            output: None,
        }
    }

    fn copy_batch(
        &mut self,
        entries: &[Entry<'_>],
        crcs: &mut [u32],
        paths: &[PathBuf],
        base: u64,
        progress: &impl Fn(u64, usize),
    ) -> Result<()> {
        let first = &entries[0];
        if self.output.as_ref().map(|pair| pair.0) != Some(first.volume) {
            let path = &paths[first.volume];
            let file = OpenOptions::new()
                .write(true)
                .open(path)
                .with_context(|| format!("无法打开临时卷 {}", path.display()))?;
            self.output = Some((first.volume, file));
        }
        let out = &mut self.output.as_mut().unwrap().1;
        out.seek(SeekFrom::Start(base + first.offset))?;
        let mut used = 0;
        for (entry, crc) in entries.iter().zip(crcs) {
            let src = entry.source;
            let mut input = File::open(&src.path)
                .with_context(|| format!("无法打开源文件 {}", src.relative))?;
            let mut remaining = src.size as usize;
            let mut hasher = crc32fast::Hasher::new();
            while remaining > 0 {
                let n = remaining.min(BUFFER - used);
                let part = &mut self.buf[used..used + n];
                input
                    .read_exact(part)
                    .with_context(|| format!("读取失败，文件可能已改变：{}", src.relative))?;
                hasher.update(part);
                remaining -= n;
                used += n;
                if used == BUFFER {
                    out.write_all(&self.buf)?;
                    progress(used as u64, 0);
                    used = 0;
                }
            }
            ensure!(
                input.read(&mut [0])? == 0,
                "文件大小在打包期间发生变化：{}",
                src.relative
            );
            *crc = hasher.finalize();
        }
        if used > 0 {
            out.write_all(&self.buf[..used])?;
        }
        progress(used as u64, entries.len());
        Ok(())
    }
}

pub fn write_data(
    plan: &Plan<'_>,
    paths: &[PathBuf],
    threads: usize,
    progress: impl Fn(u64, usize) + Sync,
) -> Result<Vec<u32>> {
    ensure!(paths.len() == plan.sizes.len(), "临时卷数量不正确");
    let mut crcs = vec![0; plan.entries.len()];
    let mut slots = crcs.as_mut_slice();
    let mut batches = Vec::new();
    let mut entries = plan.entries.as_slice();
    while let Some(first) = entries.first() {
        let mut len = 1;
        while len < entries.len() && len < MAX_FILES {
            let next = &entries[len];
            if next.volume != first.volume
                || next.offset + next.source.size > first.offset + BUFFER as u64
            {
                break;
            }
            len += 1;
        }
        let (batch, rest) = entries.split_at(len);
        let (batch_crcs, rest_crcs) = slots.split_at_mut(len);
        batches.push((batch, batch_crcs));
        entries = rest;
        slots = rest_crcs;
    }
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    let report = &progress;
    pool.install(|| {
        batches
            .into_par_iter()
            .try_for_each_init(Worker::new, |worker, (batch, crcs)| {
                worker
                    .copy_batch(batch, crcs, paths, plan.data_start(), report)
                    .context("写入 VPK 数据失败")
            })
    })?;
    Ok(crcs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::scan;
    use std::fs;

    #[test]
    fn streams_and_detects_size_changes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let bytes = vec![42; BUFFER * 2 + 1];
        fs::write(root.join("big"), &bytes)?;
        let files = scan(root, &[], &[], 1)?;
        let plan = Plan::new(&files, Some(10_000_000))?;
        let paths = [root.join("out")];
        File::create(&paths[0])?.set_len(plan.sizes[0])?;
        let crcs = write_data(&plan, &paths, 2, |_, _| {})?;
        assert_eq!(crcs, [crc32fast::hash(&bytes)]);
        assert_eq!(fs::read(&paths[0])?, bytes);
        fs::write(root.join("big"), b"short")?;
        assert!(write_data(&plan, &paths, 2, |_, _| {}).is_err());
        Ok(())
    }
}
