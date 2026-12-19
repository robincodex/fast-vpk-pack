use crate::scan::Source;
use anyhow::{Result, bail, ensure};
use md5::{Digest, Md5};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};

const MAGIC: u32 = 0x55aa1234;
const INLINE: u16 = 0x7fff;
const HEADER: u64 = 28;
const HASHES: u64 = 48;
pub const MAX_SIZE: u64 = 2 << 30;

pub struct Entry<'a> {
    pub source: &'a Source,
    pub volume: usize,
    pub offset: u64,
    crc_pos: usize,
}

pub struct Plan<'a> {
    pub entries: Vec<Entry<'a>>,
    pub sizes: Vec<u64>,
    pub inline: bool,
    tree: Vec<u8>,
}

fn parts(path: &str) -> (&str, &str, &str) {
    let (dir, file) = path.rsplit_once('/').unwrap_or((" ", path));
    match file.rsplit_once('.') {
        Some((name, ext)) if !name.is_empty() && !ext.is_empty() => (ext, dir, name),
        _ => (" ", dir, file),
    }
}

fn string(tree: &mut Vec<u8>, s: &str) {
    tree.extend_from_slice(s.as_bytes());
    tree.push(0);
}

// Dota 2 looks up lowercase names. Keep the original paths for I/O and diagnostics.
fn archive_paths(sources: &[Source]) -> Result<HashMap<Cow<'_, str>, &Source>> {
    let mut files = HashMap::with_capacity(sources.len());
    for source in sources {
        let path = if source.relative.bytes().any(|b| b.is_ascii_uppercase()) {
            Cow::Owned(source.relative.to_ascii_lowercase())
        } else {
            Cow::Borrowed(source.relative.as_str())
        };
        if let Some(other) = files.insert(path, source) {
            bail!(
                "包内路径冲突：{} 和 {} 转换为 ASCII 小写后均为 {}",
                other.relative,
                source.relative,
                source.relative.to_ascii_lowercase()
            );
        }
    }
    // Check ancestors only after collecting every file, regardless of scan order.
    for (path, source) in &files {
        for (end, _) in path.match_indices('/') {
            let dir = &path[..end];
            if let Some(file) = files.get(dir) {
                bail!(
                    "包内路径冲突：{} 和 {} 转换为 ASCII 小写后，{dir} 同时是文件和目录",
                    file.relative,
                    source.relative
                );
            }
        }
    }
    Ok(files)
}

impl<'a> Plan<'a> {
    pub fn new(sources: &'a [Source], split: Option<u64>) -> Result<Self> {
        let inline = split.is_none();
        let cap = split.unwrap_or(MAX_SIZE);
        ensure!(
            (1..=MAX_SIZE).contains(&cap),
            "分包大小应大于 0 且不超过 2 GiB"
        );
        let paths = archive_paths(sources)?;
        let mut sorted: Vec<_> = paths
            .iter()
            .map(|(path, &source)| (parts(path), source))
            .collect();
        sorted.sort_unstable_by_key(|(key, _)| *key);

        let mut tree = Vec::new();
        let mut entries = Vec::with_capacity(sorted.len());
        let mut sizes = if inline || !sorted.is_empty() {
            vec![0u64]
        } else {
            Vec::new()
        };
        let (mut last_ext, mut last_dir) = ("", "");
        for ((ext, dir, name), source) in sorted {
            ensure!(
                source.size <= MAX_SIZE,
                "文件 {} 单独超过 2 GiB，--split 无法拆开单个文件，请缩小文件或用 --exclude 排除它",
                source.relative
            );
            if ext != last_ext {
                if !last_ext.is_empty() {
                    tree.extend([0, 0]);
                }
                string(&mut tree, ext);
                last_ext = ext;
                last_dir = "";
            }
            if dir != last_dir {
                if !last_dir.is_empty() {
                    tree.push(0);
                }
                string(&mut tree, dir);
                last_dir = dir;
            }
            if inline {
                ensure!(
                    source.size <= cap - sizes[0],
                    "单包超过 2 GiB，请使用 --split 1GiB 分包"
                );
            } else {
                ensure!(
                    source.size <= cap,
                    "文件 {}（{} 字节）超过分包大小（{} 字节），请增大 --split",
                    source.relative,
                    source.size,
                    cap
                );
                if sizes.last().unwrap() + source.size > cap {
                    ensure!(
                        sizes.len() < INLINE as usize,
                        "分包数量超出 VPK 上限，请增大 --split"
                    );
                    sizes.push(0);
                }
            }
            let volume = sizes.len() - 1;
            let offset = sizes[volume];
            sizes[volume] += source.size;
            let archive = if inline { INLINE } else { volume as u16 };
            string(&mut tree, name);
            entries.push(Entry {
                source,
                volume,
                offset,
                crc_pos: tree.len(),
            });
            tree.extend([0; 6]); // CRC32 placeholder and zero preload bytes
            tree.extend(archive.to_le_bytes());
            tree.extend((offset as u32).to_le_bytes());
            tree.extend((source.size as u32).to_le_bytes());
            tree.extend([0xff, 0xff]);
        }
        if !entries.is_empty() {
            tree.extend([0, 0]);
        }
        tree.push(0);
        let plan = Self {
            entries,
            sizes,
            inline,
            tree,
        };
        ensure!(
            plan.index_size() <= MAX_SIZE,
            "VPK 含索引和校验区超过 2 GiB，请使用 --split 1GiB 或减少文件数"
        );
        Ok(plan)
    }

    pub fn data_start(&self) -> u64 {
        if self.inline {
            HEADER + self.tree.len() as u64
        } else {
            0
        }
    }

    pub fn index_size(&self) -> u64 {
        HEADER + self.tree.len() as u64 + HASHES + if self.inline { self.sizes[0] } else { 0 }
    }

    // Match vpk.exe's unsigned v2 layout. No per-chunk MD5 table.
    pub fn finish(&mut self, mut index: impl Write + Read + Seek, crcs: &[u32]) -> Result<()> {
        ensure!(crcs.len() == self.entries.len(), "文件校验数量不匹配");
        for (entry, crc) in self.entries.iter().zip(crcs) {
            self.tree[entry.crc_pos..entry.crc_pos + 4].copy_from_slice(&crc.to_le_bytes());
        }
        let data_len = if self.inline { self.sizes[0] as u32 } else { 0 };
        let mut header = Vec::with_capacity(HEADER as usize);
        for field in [
            MAGIC,
            2,
            self.tree.len() as u32,
            data_len,
            0,
            HASHES as u32,
            0,
        ] {
            header.extend(field.to_le_bytes());
        }
        index.rewind()?;
        index.write_all(&header)?;
        index.write_all(&self.tree)?;
        let mut digest = Md5::new();
        digest.update(&header);
        digest.update(&self.tree);
        if data_len > 0 {
            let mut buf = vec![0; 1024 * 1024];
            let mut left = data_len as usize;
            while left > 0 {
                let n = left.min(buf.len());
                index.read_exact(&mut buf[..n])?;
                digest.update(&buf[..n]);
                left -= n;
            }
        }
        index.seek(SeekFrom::Start(self.index_size() - HASHES))?;
        for hash in [Md5::digest(&self.tree), Md5::digest([])] {
            digest.update(hash);
            index.write_all(&hash)?;
        }
        index.write_all(&digest.finalize())?;
        index.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn source(name: &str, size: u64) -> Source {
        Source {
            relative: name.into(),
            path: name.into(),
            size,
        }
    }

    #[test]
    fn rejects_conflicting_names_before_writing() {
        // Construct the inputs directly so this runs on case-insensitive Windows volumes.
        for (left, right, conflict) in [
            (
                "Scripts/AI/Boss.LUA",
                "scripts/ai/boss.lua",
                "scripts/ai/boss.lua",
            ),
            ("Dir/Ä.TXT", "dir/Ä.txt", "dir/Ä.txt"),
            ("Models", "models/Boss/mesh.vmdl_c", "models"),
            ("images/UI/Icon.png", "Images/ui", "images/ui"),
        ] {
            for split in [None, Some(10)] {
                let files = [source(left, 1), source(right, 1)];
                let err = Plan::new(&files, split)
                    .err()
                    .expect("conflict accepted")
                    .to_string();
                for part in ["冲突", left, right, conflict] {
                    assert!(err.contains(part), "{part} missing from {err}");
                }
            }
        }
    }

    #[test]
    fn merges_directories_without_folding_non_ascii_or_changing_source_names() -> Result<()> {
        let files = [
            source("AI/Ä.LUA", 1),
            source("ai/ä.lua", 1),
            source("Ai/Sub/File.LUA", 1),
            source("ai/sub/file.txt", 1),
        ];
        let plan = Plan::new(&files, None)?;
        assert_eq!(plan.entries.len(), 4);
        assert_eq!(files[0].relative, "AI/Ä.LUA");
        assert_eq!(files[0].path, std::path::Path::new("AI/Ä.LUA"));
        assert_eq!(plan.tree.windows(4).filter(|w| *w == b"lua\0").count(), 1);
        assert_eq!(plan.tree.windows(3).filter(|w| *w == b"ai\0").count(), 1);
        Ok(())
    }

    #[test]
    fn exact_limit_and_overflow() {
        let mut files = [source("a", 0)];
        let overhead = Plan::new(&files, None).unwrap().index_size();
        files[0].size = MAX_SIZE - overhead;
        assert_eq!(Plan::new(&files, None).unwrap().index_size(), MAX_SIZE);
        files[0].size += 1;
        assert!(Plan::new(&files, None).is_err());
        assert!(Plan::new(&files, Some(MAX_SIZE)).is_ok());
        files[0].size = MAX_SIZE + 1;
        assert!(Plan::new(&files, Some(MAX_SIZE)).is_err());
    }

    #[test]
    fn v2_hash_section() -> Result<()> {
        let files = [source("scripts/技能.txt", 3)];
        for split in [None, Some(3)] {
            let mut plan = Plan::new(&files, split)?;
            let mut data = vec![0; plan.index_size() as usize];
            if plan.inline {
                let start = plan.data_start() as usize;
                data[start..start + 3].copy_from_slice(b"123");
            }
            plan.finish(Cursor::new(&mut data), &[0x884863d2])?;
            let end = data.len();
            assert_eq!(&data[end - 16..], &Md5::digest(&data[..end - 16])[..]);
            assert_eq!(
                &data[end - 48..end - 32],
                &Md5::digest(&data[28..28 + plan.tree.len()])[..]
            );
            assert_eq!(&data[end - 32..end - 16], &Md5::digest([])[..]);
        }
        Ok(())
    }
}
