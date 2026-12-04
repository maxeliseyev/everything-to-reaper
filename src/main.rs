//! One converter binary for the REAPER action and command-line use.
#![forbid(unsafe_code)]

mod ableton;
mod binary;
mod media;
mod protools;
mod report;
mod rpp;
mod steinberg;

use std::{
    ffi::OsStr,
    fs,
    io::{self, Write as _},
    path::{self, Path, PathBuf},
    process::ExitCode,
};

use anyhow::{Context as _, Result, bail, ensure};
use clap::Parser;
use tempfile::NamedTempFile;

#[derive(Debug, Parser)]
#[command(
    version,
    about = "Convert Pro Tools (.ptx/.ptf), Nuendo (.npr), Cubase (.cpr) and Ableton Live (.als) projects to REAPER"
)]
struct Cli {
    /// Source project; its format is detected by extension.
    #[arg(required_unless_present = "reaper_request")]
    input: Option<PathBuf>,

    /// Output .rpp (by default, next to the source).
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Reuse an existing .rpp without changing it.
    #[arg(long)]
    no_overwrite: bool,

    #[arg(long, hide = true, conflicts_with_all = ["input", "output", "no_overwrite"])]
    reaper_request: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy)]
enum Format {
    ProTools,
    Steinberg,
    Ableton,
}

fn format(input: &Path) -> Result<(Format, &str)> {
    let ext = input
        .extension()
        .and_then(OsStr::to_str)
        .unwrap_or_default();
    match ext.to_ascii_lowercase().as_str() {
        "ptx" | "ptf" => Ok((Format::ProTools, ext)),
        "cpr" | "npr" => Ok((Format::Steinberg, ext)),
        "als" => Ok((Format::Ableton, ext)),
        _ => bail!(
            "поддерживаются только .ptx, .ptf, .cpr, .npr и .als: {}",
            input.display()
        ),
    }
}

fn default_output(input: &Path, ext: &str) -> Result<PathBuf> {
    let mut stem = input.file_stem().context("нет имени файла")?.to_os_string();
    stem.push(format!(" (from {ext}).rpp"));
    Ok(input.with_file_name(stem))
}

fn run(args: Cli) -> Result<()> {
    if let Some(request) = &args.reaper_request {
        let data = fs::read_to_string(request).context("не удалось прочитать запрос REAPER")?;
        let (input, output) = data.split_once('\0').context("неполный запрос REAPER")?;
        ensure!(
            !input.is_empty() && !output.is_empty() && !output.contains('\0'),
            "некорректный запрос REAPER"
        );
        return convert(Path::new(input), Some(Path::new(output)), true);
    }
    convert(
        &args.input.context("нет входного файла")?,
        args.output.as_deref(),
        args.no_overwrite,
    )
}

fn convert(input: &Path, output: Option<&Path>, no_overwrite: bool) -> Result<()> {
    let input = path::absolute(input)?;
    let (family, ext) = format(&input)?;
    let ext = if matches!(family, Format::ProTools) {
        ext.to_ascii_lowercase()
    } else {
        ext.to_owned()
    };
    let output = match output {
        Some(path) => path::absolute(path)?,
        None => default_output(&input, &ext)?,
    };
    ensure!(
        output
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|s| s.eq_ignore_ascii_case("rpp")),
        "результат должен иметь расширение .rpp"
    );
    if no_overwrite && output.try_exists()? {
        writeln!(io::stdout().lock(), "{}", output.display())?;
        return Ok(());
    }

    let dir = input.parent().context("нет папки исходного проекта")?;
    let out_dir = output.parent().context("нет папки результата")?;
    let raw =
        fs::read(&input).with_context(|| format!("не удалось прочитать {}", input.display()))?;
    let (project, report) = match family {
        Format::ProTools => protools::convert(raw, &input, dir, &output),
        Format::Steinberg => steinberg::convert(raw, &input, dir, &output),
        Format::Ableton => ableton::convert(&raw, &input, dir, &output),
    }
    .with_context(|| format!("не удалось разобрать {}", input.display()))?;
    let rpp = project.render(out_dir)?;
    let mut report_name = output
        .file_stem()
        .context("нет имени результата")?
        .to_os_string();
    report_name.push(" - report.txt");
    let report_path = output.with_file_name(report_name);

    let rpp_file = stage(out_dir, rpp.as_bytes())?;
    let report_file = stage(out_dir, report.as_bytes())?;
    if no_overwrite {
        match rpp_file.persist_noclobber(&output) {
            Ok(_) => {}
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                writeln!(io::stdout().lock(), "{}", output.display())?;
                return Ok(());
            }
            Err(e) => {
                return Err(e.error)
                    .with_context(|| format!("не удалось создать {}", output.display()));
            }
        }
    } else {
        rpp_file
            .persist(&output)
            .map_err(|e| e.error)
            .with_context(|| format!("не удалось сохранить {}", output.display()))?;
    }
    report_file
        .persist(&report_path)
        .map_err(|e| e.error)
        .with_context(|| format!("не удалось сохранить {}", report_path.display()))?;
    writeln!(io::stdout().lock(), "{}", report.trim_end_matches('\n'))?;
    Ok(())
}

fn stage(dir: &Path, data: &[u8]) -> Result<NamedTempFile> {
    let mut tmp = NamedTempFile::new_in(dir)
        .with_context(|| format!("не удалось создать временный файл в {}", dir.display()))?;
    tmp.write_all(data)?;
    Ok(tmp)
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // REAPER's ExecProcess returns text from stdout; shell users still get stderr.
            let reaper = std::env::args_os().any(|arg| arg == "--reaper-request");
            if reaper {
                println!("Ошибка: {e:#}");
            } else {
                eprintln!("Ошибка: {e:#}");
            }
            ExitCode::FAILURE
        }
    }
}
