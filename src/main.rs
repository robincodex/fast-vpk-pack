use anyhow::{Context, Result, ensure};
use clap::Parser;
use fast_vpk_pack::{
    output, scan,
    vpk::{MAX_SIZE, Plan},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
    time::Instant,
};

#[derive(Parser)]
#[command(
    version,
    about = "将目录打包为 Source 2 VPK（默认单包，最大 2 GiB）",
    help_template = "{name} {version}\n{about}\n\n用法：{bin} [选项] <目录>\n\n{all-args}",
    disable_help_flag = true,
    disable_version_flag = true
)]
struct Args {
    /// 输入目录，包内路径的 ASCII 字母统一转为小写，同名冲突时报错
    #[arg(value_name = "目录", help_heading = "参数")]
    input: PathBuf,
    /// 输出 .vpk 文件，默认位于输入目录旁
    #[arg(short, long, value_name = "路径", help_heading = "选项")]
    output: Option<PathBuf>,
    /// 分包大小，例如 512MB 或 1GiB，最大 2GiB
    #[arg(long, value_parser = parse_size, value_name = "大小", help_heading = "选项")]
    split: Option<u64>,
    /// 按原路径区分大小写匹配，可重复使用，! 开头表示重新包含
    #[arg(long, value_name = "模式", help_heading = "选项")]
    exclude: Vec<String>,
    /// UTF-8 规则文件，可重复使用，在根目录 .vpkignore 之后、--exclude 之前处理
    #[arg(long, value_name = "文件", help_heading = "选项")]
    exclude_from: Vec<PathBuf>,
    /// 关闭输入根目录 .vpkignore 的自动加载，将其作为普通文件处理
    #[arg(long, help_heading = "选项")]
    no_vpkignore: bool,
    /// 工作线程数（1 到 256，默认自动选择）
    #[arg(short = 'j', long, value_parser = clap::value_parser!(u16).range(1..=256),
        value_name = "数量", help_heading = "选项")]
    threads: Option<u16>,
    /// 仅输出错误信息
    #[arg(short, long, help_heading = "选项")]
    quiet: bool,
    /// 显示帮助
    #[arg(short, long, action = clap::ArgAction::Help, help_heading = "选项")]
    help: Option<bool>,
    /// 显示版本
    #[arg(short = 'V', long, action = clap::ArgAction::Version, help_heading = "选项")]
    version: Option<bool>,
}

fn parse_size(s: &str) -> Result<u64, String> {
    let i = s.bytes().take_while(u8::is_ascii_digit).count();
    let (digits, unit) = s.split_at(i);
    let factor = match unit.trim().to_ascii_lowercase().as_str() {
        "b" | "" => 1,
        "mb" => 1_000_000,
        "gb" => 1_000_000_000,
        "mib" => 1 << 20,
        "gib" => 1 << 30,
        _ => return Err("请使用正整数和 B、MB、GB、MiB 或 GiB，例如 1GiB".into()),
    };
    digits
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(factor))
        .filter(|n| (1..=MAX_SIZE).contains(n))
        .ok_or_else(|| "分包大小应大于 0 且不超过 2 GiB".into())
}

fn target(root: &Path, output: Option<PathBuf>) -> Result<PathBuf> {
    let path = if let Some(path) = output {
        path
    } else {
        let mut name = root
            .file_name()
            .context("打包磁盘根目录时请指定 -o")?
            .to_owned();
        name.push(".vpk");
        root.with_file_name(name)
    };
    ensure!(
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("vpk")),
        "输出文件名应以 .vpk 结尾"
    );
    let path = std::path::absolute(path)?;
    let parent = path.parent().context("输出路径无效")?;
    fs::create_dir_all(parent).with_context(|| format!("无法创建输出目录 {}", parent.display()))?;
    Ok(parent
        .canonicalize()?
        .join(path.file_name().context("缺少输出文件名")?))
}

fn run(mut args: Args) -> Result<()> {
    let start = Instant::now();
    let root = args
        .input
        .canonicalize()
        .with_context(|| format!("无法访问输入目录 {}", args.input.display()))?;
    ensure!(root.is_dir(), "输入必须为目录");
    let dest = target(&root, args.output)?;
    let threads = args.threads.map(usize::from).unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map_or(4, usize::from)
            .min(12)
    });
    if !args.quiet {
        eprintln!("正在扫描 {}（{threads} 个线程）", args.input.display());
    }
    if !args.no_vpkignore
        && let Some(file) = scan::root_ignore_file(&root)?
    {
        let name = file
            .file_name()
            .and_then(|s| s.to_str())
            .context("无效的 .vpkignore 文件名")?;
        args.exclude.push(format!("/{name}"));
        args.exclude_from.insert(0, file);
    }
    let mut sources = scan::scan(&root, &args.exclude, &args.exclude_from, threads)?;
    if dest.starts_with(&root) {
        output::skip_previous(&mut sources, &dest, args.split.is_some())?;
    }
    let mut plan = Plan::new(&sources, args.split)?;
    let total: u64 = plan.sizes.iter().sum();
    let count = sources.len();
    let mib = total as f64 / 1048576.;
    let volumes = plan.sizes.len();
    if !args.quiet {
        eprintln!("共 {count} 个文件，{mib:.2} MiB，{volumes} 卷");
    }
    let bytes = AtomicU64::new(0);
    let files = AtomicUsize::new(0);
    let next = AtomicU64::new(200);
    let writing = Instant::now();
    let report = |n, k| {
        if args.quiet {
            return;
        }
        let done = bytes.fetch_add(n, Relaxed) + n;
        let completed = files.fetch_add(k, Relaxed) + k;
        let elapsed = writing.elapsed();
        let ms = elapsed.as_millis() as u64;
        let due = next.load(Relaxed);
        if ms >= due
            && next
                .compare_exchange(due, ms + 200, Relaxed, Relaxed)
                .is_ok()
        {
            let speed = done as f64 / elapsed.as_secs_f64();
            let eta = (total - done) as f64 / speed.max(1.);
            eprint!(
                "\r写入 {:5.1}%  {completed}/{count} 文件  {:.1} MiB/s  预计剩余 {eta:.1} 秒      ",
                done as f64 * 100. / total.max(1) as f64,
                speed / 1048576.
            );
        }
    };
    let finish = || {
        if !args.quiet {
            eprintln!(
                "\r写入 100.0%  {count}/{count} 文件，正在生成索引和校验区…                  "
            );
        }
    };
    let path = output::build(&mut plan, &dest, threads, report, finish)?;
    if !args.quiet {
        let secs = start.elapsed().as_secs_f64();
        let display = path.to_string_lossy();
        let name = display
            .strip_prefix(r"\\?\")
            .filter(|s| !s.starts_with(r"UNC\"))
            .unwrap_or(&display);
        eprintln!(
            "完成：{name}\n共 {count} 个文件，耗时 {secs:.3} 秒，平均 {:.1} MiB/s",
            mib / secs
        );
    }
    Ok(())
}

fn main() -> ExitCode {
    use clap::error::{ContextKind, ErrorKind};
    let args = match Args::try_parse() {
        Ok(args) => args,
        Err(e) if !e.use_stderr() => e.exit(),
        Err(e) => {
            let arg = e
                .get(ContextKind::InvalidArg)
                .map(ToString::to_string)
                .unwrap_or_default();
            let reason = match e.kind() {
                ErrorKind::MissingRequiredArgument => "缺少输入目录",
                ErrorKind::ArgumentConflict => "参数重复或冲突",
                ErrorKind::UnknownArgument => "无法识别的参数",
                ErrorKind::ValueValidation if arg.contains("--threads") => {
                    "线程数应为 1 到 256 的整数"
                }
                ErrorKind::ValueValidation if arg.contains("--split") => {
                    "请输入正整数和有效单位，最大 2 GiB，例如 1GiB"
                }
                _ => "缺少参数值或格式不正确",
            };
            eprintln!("参数错误：{reason}  {arg}\n请运行 fast-vpk-pack --help 查看用法");
            return ExitCode::from(2);
        }
    };
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("打包失败：{err:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn size_units_and_limits() {
        for (arg, n) in [
            ("1MB", 1_000_000),
            ("2gb", 2_000_000_000),
            ("512MiB", 512 << 20),
            ("2GiB", MAX_SIZE),
        ] {
            assert_eq!(parse_size(arg), Ok(n));
        }
        for arg in ["0", "-1", "3GiB", "0.1mb", "1foo", "99999999999999GB"] {
            assert!(parse_size(arg).is_err());
        }
    }
}
