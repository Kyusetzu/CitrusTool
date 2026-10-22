//! `citrustool new`: an ARM ELF (homebrew) as a new CXI project, without RSF.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use citrus_core::formats::elf::{MAX_ELF_SIZE, parse_arm_elf};
use citrus_core::homebrew::{CxiInput, DEFAULT_PROGRAM_ID, DEFAULT_STACK_SIZE, Logo, new_project};
use citrus_core::output::Cancel;

/// The size of an SMDH icon.
const SMDH_LEN: u64 = 0x36C0;
const MAX_BANNER: u64 = 16 * 1024 * 1024;
const MAX_LOGO: u64 = 1024 * 1024;
const MAX_STACK: u32 = 0x100_0000;
const DEFAULT_NAME: &str = "CtrApp";
pub(crate) const DEFAULT_PRODUCT_CODE: &str = "CTR-P-CTAP";

/// The options of `citrustool new`, as given on the command line (`None`: the option is omitted).
#[derive(Debug, Clone, Default)]
pub struct NewOptions {
    pub title_id: Option<String>,
    pub name: Option<String>,
    pub product_code: Option<String>,
    pub stack_size: Option<String>,
    pub icon: Option<PathBuf>,
    pub banner: Option<PathBuf>,
    pub logo: Option<String>,
    pub romfs: Option<PathBuf>,
    pub force: bool,
}

pub fn run_new(elf: &Path, output: &Path, options: NewOptions) -> Result<()> {
    let cancel = Cancel::default();
    crate::signals::install(&cancel)?;
    let text = new_text(elf, output, &options, &cancel)?;
    io::stdout().write_all(text.as_bytes())?;
    Ok(())
}

/// Makes the project and says what it holds and how to build it.
pub(crate) fn new_text(
    elf: &Path,
    output: &Path,
    options: &NewOptions,
    cancel: &Cancel,
) -> Result<String> {
    use std::fmt::Write as _;
    let input = checked_input(elf, options)?;
    let source_name = elf.file_name().map_or_else(
        || "homebrew.elf".to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let mut inputs: Vec<&Path> = vec![elf];
    inputs.extend(options.icon.as_deref());
    inputs.extend(options.banner.as_deref());
    inputs.extend(options.romfs.as_deref());
    let logo_file = match options.logo.as_deref() {
        None | Some("homebrew" | "none") => None,
        Some(path) => Some(Path::new(path)),
    };
    inputs.extend(logo_file);
    new_project(&input, &source_name, output, &inputs, options.force, cancel)?;
    let code = &input.code;
    let mut out = String::new();
    writeln!(
        out,
        "Created {} from {}: program ID {:016X}, text {:#x}, rodata {:#x}, data {:#x} + {:#x} BSS",
        output.display(),
        elf.display(),
        input.program_id,
        code.text.size,
        code.rodata.size,
        code.data.size,
        code.bss_size
    )?;
    writeln!(
        out,
        "Build it with: citrustool build {} -o {}.cxi (or --as cia for an installable CIA)",
        output.display(),
        input.name
    )?;
    Ok(out)
}

/// Every option checked and every file read, before anything is written.
fn checked_input(elf: &Path, options: &NewOptions) -> Result<CxiInput> {
    let elf_bytes = read_capped(elf, MAX_ELF_SIZE, "the ELF")?;
    let code = parse_arm_elf(&elf_bytes).map_err(|err| anyhow!("{}: {err}", elf.display()))?;
    let program_id = match &options.title_id {
        None => DEFAULT_PROGRAM_ID,
        Some(text) => {
            let digits = text
                .strip_prefix("0x")
                .or_else(|| text.strip_prefix("0X"))
                .unwrap_or(text);
            let id = u64::from_str_radix(digits, 16)
                .map_err(|_| anyhow!("--title-id {text} is not a hexadecimal title ID"))?;
            if id >> 32 != 0x0004_0000 {
                bail!("--title-id {text}: a homebrew application's title ID starts with 00040000");
            }
            id
        }
    };
    let name = match &options.name {
        Some(name) => {
            if name.is_empty() || name.len() > 8 || !name.bytes().all(name_byte) {
                bail!("--name {name}: use 1 to 8 ASCII letters, digits, '_' or '-'");
            }
            name.clone()
        }
        None => default_name(elf),
    };
    let product_code = match &options.product_code {
        Some(code) => {
            if code.is_empty() || code.len() > 16 || !code.bytes().all(|b| b.is_ascii_graphic()) {
                bail!("--product-code {code}: use 1 to 16 printable ASCII characters");
            }
            code.clone()
        }
        None => DEFAULT_PRODUCT_CODE.to_string(),
    };
    let stack_size = match &options.stack_size {
        None => DEFAULT_STACK_SIZE,
        Some(text) => {
            let parsed = match text.strip_prefix("0x") {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => text.parse(),
            };
            match parsed {
                Ok(size) if size > 0 && size % 0x1000 == 0 && size <= MAX_STACK => size,
                _ => bail!(
                    "--stack-size {text}: use a multiple of 0x1000 from 0x1000 to {MAX_STACK:#x}"
                ),
            }
        }
    };
    let icon = match &options.icon {
        None => None,
        Some(path) => {
            let icon = read_capped(path, SMDH_LEN, "the icon")?;
            if icon.len() as u64 != SMDH_LEN || !icon.starts_with(b"SMDH") {
                bail!(
                    "{} is not an SMDH icon ({SMDH_LEN:#x} bytes starting with \"SMDH\")",
                    path.display()
                );
            }
            Some(icon)
        }
    };
    let banner = match &options.banner {
        None => None,
        Some(path) => Some(read_nonempty(path, MAX_BANNER, "the banner")?),
    };
    let logo = match options.logo.as_deref() {
        None | Some("homebrew") => Logo::Homebrew,
        Some("none") => Logo::None,
        Some(path) => Logo::Custom(read_nonempty(Path::new(path), MAX_LOGO, "the logo")?),
    };
    let romfs = match &options.romfs {
        None => None,
        Some(dir) => {
            if !dir.is_dir() {
                bail!("--romfs {}: not a folder", dir.display());
            }
            Some(dir.clone())
        }
    };
    Ok(CxiInput {
        code,
        program_id,
        name,
        product_code,
        stack_size,
        icon,
        banner,
        logo,
        romfs,
    })
}

/// The ExHeader name `new` uses without `--name`: the ELF's stem, cut to 8 name characters.
pub(crate) fn default_name(elf: &Path) -> String {
    let stem = elf
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name: String = stem
        .bytes()
        .filter(|&b| name_byte(b))
        .take(8)
        .map(char::from)
        .collect();
    if name.is_empty() {
        DEFAULT_NAME.to_string()
    } else {
        name
    }
}

fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// `path` read whole; a non-file or a file over `cap` bytes is refused before reading.
fn read_capped(path: &Path, cap: u64, what: &str) -> Result<Vec<u8>> {
    let meta = std::fs::metadata(path)
        .with_context(|| format!("cannot read {what} {}", path.display()))?;
    if !meta.is_file() {
        bail!("{what} {} is not a file", path.display());
    }
    if meta.len() > cap {
        bail!("{what} {} is larger than {cap:#x} bytes", path.display());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(cap + 1).read_to_end(&mut bytes))
        .with_context(|| format!("cannot read {what} {}", path.display()))?;
    if bytes.len() as u64 > cap {
        bail!("{what} {} is larger than {cap:#x} bytes", path.display());
    }
    Ok(bytes)
}

fn read_nonempty(path: &Path, cap: u64, what: &str) -> Result<Vec<u8>> {
    let bytes = read_capped(path, cap, what)?;
    if bytes.is_empty() {
        bail!("{what} {} is empty", path.display());
    }
    Ok(bytes)
}
