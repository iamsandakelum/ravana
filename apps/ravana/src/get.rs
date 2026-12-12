//! `ravana get`: fetches optional third-party runtime files from their
//! makers into Ravana's data folder, each download adding one option, on a
//! live panel in the run's look: where the files come from and go, how
//! they are checked, the download's bar and a row for each file; the
//! panel's last frame stays as the result. Every file is checked before it
//! is kept: against a known SHA-256 where one is pinned, and always against
//! its maker's code signature. The launch screen fetches the same downloads
//! on the same panel, erased at its end so the screen comes back, and asks
//! which are here. The BCPack decoder tables, which streamed textures need,
//! are imported from a copy the user has, told on a sheet and checked by
//! size and SHA-256; Ravana ships none and downloads none.

use std::fmt::Write as _;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use ravana_core::Config;
use ravana_core::panel::{self, Mark, Piece, Surface, Tone};
use ravana_core::progress::{self, Ending, Progress, Spec, Stage, Unit};
use ravana_core::sheet::{Row, Sheet};
use ravana_formats::bcpack::{TABLES_BYTES, TABLES_FILE, TABLES_SHA256};
use ravana_sys::console::Stream;
use ravana_sys::net::Response;
use sha2::{Digest, Sha256};

use crate::cli::Download;
use crate::stopped::{KEY, Shown};
use crate::terminal;
use crate::words::shown_path;
use crate::zip;

/// The Streamline release with DLSS Super Resolution and Frame Generation.
const STREAMLINE_TAG: &str = "v2.14.16";

/// What Streamline's DLSS path loads.
const STREAMLINE_FILES: [&str; 8] = [
    "sl.interposer.dll",
    "sl.common.dll",
    "sl.dlss.dll",
    "sl.dlss_g.dll",
    "sl.reflex.dll",
    "sl.pcl.dll",
    "nvngx_dlss.dll",
    "nvngx_dlssg.dll",
];

/// The AMD FSR SDK release, its upscaling and frame generation.
const FIDELITYFX_TAG: &str = "v2.4.0";

/// FidelityFX files and the SHA-256 of the copies Ravana knows, or `None`
/// where only AMD's signature vouches for the file; every one is known.
const FIDELITYFX_FILES: [(&str, Option<&str>); 3] = [
    (
        "amd_fidelityfx_loader_dx12.dll",
        Some("E2191D3C0828BE45EB8AFFD4E3EC0378F2293ADC345B772A7170EDCF3B021ECB"),
    ),
    (
        "amd_fidelityfx_framegeneration_dx12.dll",
        Some("E6843252F58B0341A0D80F6A20BC0D840643EE95BC48C22CAC08745344577BB6"),
    ),
    (
        "amd_fidelityfx_upscaler_dx12.dll",
        Some("AAD4FCCCCB29084A655F9A4F9F613BD22C8C03FB4A0F8840148CC6543B4CCACE"),
    ),
];

/// The Direct3D 12 Agility runtime version.
const AGILITY_VERSION: &str = "1.614.1";

/// SHA-256 of the Agility runtime's package on nuget.org.
const AGILITY_PACKAGE: &str = "9880AA91602DD51DD6CF7911A2BCA7A2323513B15338573CDE014B3356EEAFF2";

/// The Agility runtime's own file, the one its package is fetched for.
const AGILITY_RUNTIME: &str = "D3D12Core.dll";

/// SHA-256 of `D3D12Core.dll` from that package.
const AGILITY_CORE: &str = "8A23D826B25B4329522FF451CB52B7F2B34D7F2913CFEB878371CE8BD765FE2D";

/// The D3D12 SDK version the Agility runtime is: the middle number of its
/// release, which its core's `D3D12SDKVersion` export gives.
const AGILITY_SDK: u32 = 614;

/// The export of a D3D12 core runtime that says which SDK version it is.
const SDK_VERSION: &str = "D3D12SDKVersion";

/// The D3D12 SDK version of the core runtime at `path`, as its
/// [`SDK_VERSION`] export gives it; none when the file cannot be read or has
/// no such export.
pub(crate) fn sdk_version(path: &Path) -> Option<u32> {
    let data = std::fs::read(path).ok()?;
    let image = ravana_pe::Image::parse(&data).ok()?;
    let rva = image.exports().ok()?.into_iter().find_map(|export| {
        match (export.name.as_deref(), export.target) {
            (Some(SDK_VERSION), ravana_pe::ExportTarget::Rva(rva)) => Some(rva),
            _ => None,
        }
    })?;
    let bytes = image.bytes_at(rva)?.get(..4)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// The D3D12 SDK version of this Windows' own core runtime, in its system
/// folder; none where it cannot be read.
pub(crate) fn windows_d3d12() -> Option<u32> {
    let system = PathBuf::from(std::env::var_os("SystemRoot")?);
    sdk_version(&system.join("System32").join(AGILITY_RUNTIME))
}

/// How this Windows' own D3D12, of SDK version `windows`, stands against the
/// Agility runtime's: newer, as new, or older or unknown, when the Agility
/// runtime would be used.
pub(crate) fn windows_against_agility(windows: Option<u32>) -> Option<std::cmp::Ordering> {
    windows
        .map(|version| version.cmp(&AGILITY_SDK))
        .filter(|order| order.is_ge())
}

/// The Nsight Aftermath SDK release whose library `ravana get aftermath`
/// fetches.
const AFTERMATH_RELEASE: &str = "2026.3.0";

/// That release's Windows archive.
const AFTERMATH_ARCHIVE: &str = "NVIDIA_Nsight_Aftermath_SDK_2026.3.0.26197-windows_x64.zip";

/// SHA-256 of that archive.
const AFTERMATH_PACKAGE: &str = "E38136A60110199559B7365D3EA4EC0CB5588DC2B0F593877D864E0299659A3F";

/// NVIDIA's library `RAVANA_AFTERMATH` loads, from the archive's
/// `lib\x64`.
pub(crate) const AFTERMATH_LIBRARY: &str = "GFSDK_Aftermath_Lib.x64.dll";

/// SHA-256 of that library.
const AFTERMATH_CORE: &str = "E119D214ECBC8ABBBE9F3DC4990A77B999E4FD268071E0A1145C25E487CC0DD7";

/// What the BCPack tables are, on the right of their sheet's title.
const TABLES: &str = "BCPack decoder tables";

/// How the BCPack tables are checked.
const TABLES_CHECK: &str = "its known SHA-256 hash";

/// Bytes read from an archive's end to find its directory.
const TAIL: u64 = 2 << 20;

/// The download's stage: bytes, with nothing said after a count.
const DOWNLOAD: Spec = Spec {
    name: "download",
    unit: Unit::Bytes,
    did: "",
    waits: "waiting",
};

/// What the panel's hint says while the files download.
const KEPT_ONCE: &str = "a file is kept once its checks pass";

/// A maker: what its code signature's name holds, and its name in rows.
#[derive(Debug, Clone, Copy)]
struct Maker {
    /// What the signature's name holds.
    signer: &'static str,
    /// Its name in rows.
    name: &'static str,
}

/// NVIDIA.
const NVIDIA: Maker = Maker {
    signer: "NVIDIA",
    name: "NVIDIA",
};

/// AMD.
const AMD: Maker = Maker {
    signer: "Advanced Micro Devices",
    name: "AMD",
};

/// Microsoft.
const MICROSOFT: Maker = Maker {
    signer: "Microsoft",
    name: "Microsoft",
};

/// A download as its panel words it, and where its files go.
#[derive(Debug, Clone)]
struct Source {
    /// The title's words.
    words: &'static str,
    /// What it is, on the right of the title.
    context: String,
    /// Where it comes from.
    from: Vec<Piece>,
    /// How its files are checked.
    checks: &'static str,
    /// Which PCs need it, when only some do.
    needed: Option<&'static str>,
    /// The folder of its own its files go into, under the extras.
    folder: String,
    /// The files it brings, a row each.
    files: Vec<String>,
    /// The maker whose signature every file carries.
    maker: Maker,
    /// What the last frame's hint says of the maker's licence, once it is
    /// saved.
    licence: &'static str,
}

/// How a file was checked, as its row says.
#[derive(Debug, Clone, Copy)]
enum Check {
    /// By its maker's signature.
    Signed(Maker),
    /// By a SHA-256 Ravana knows.
    Hashed,
}

/// The work of fetching a download's files on its panel into a folder.
type Fetch = fn(&mut Panel, &Path) -> Result<()>;

/// A download `ravana get` fetches from its maker, which the launch screen
/// offers too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Extra {
    /// NVIDIA DLSS through Streamline.
    Dlss,
    /// AMD FSR from AMD's FSR SDK.
    Fsr,
    /// Microsoft's Direct3D 12 Agility runtime.
    D3d12,
}

impl Extra {
    /// Every download, in the order the launch screen lists them.
    pub(crate) const ALL: [Self; 3] = [Self::Dlss, Self::Fsr, Self::D3d12];

    /// Its name in words.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Dlss => "DLSS",
            Self::Fsr => "FSR",
            Self::D3d12 => "D3D12",
        }
    }

    /// The release it fetches, as its maker names it.
    pub(crate) fn release(self) -> String {
        match self {
            Self::Dlss => format!("Streamline {STREAMLINE_TAG}"),
            Self::Fsr => format!("AMD FSR SDK {FIDELITYFX_TAG}"),
            Self::D3d12 => format!("Agility SDK {AGILITY_VERSION}"),
        }
    }

    /// About how many megabytes it fetches.
    pub(crate) const fn megabytes(self) -> u32 {
        match self {
            Self::Dlss => 67,
            Self::Fsr => 83,
            Self::D3d12 => 3,
        }
    }

    /// Where it comes from.
    pub(crate) const fn origin(self) -> &'static str {
        match self {
            Self::Dlss => "NVIDIA's GitHub",
            Self::Fsr => "AMD's GitHub",
            Self::D3d12 => "nuget.org",
        }
    }

    /// The maker whose signature every file of it carries, by name.
    pub(crate) fn maker(self) -> &'static str {
        self.source().maker.name
    }

    /// How its panel words it, and where its files go.
    fn source(self) -> Source {
        match self {
            Self::Dlss => streamline_source(),
            Self::Fsr => fidelityfx_source(),
            Self::D3d12 => agility_source(),
        }
    }

    /// The work that fetches its files.
    fn work(self) -> Fetch {
        match self {
            Self::Dlss => streamline,
            Self::Fsr => fidelityfx,
            Self::D3d12 => agility,
        }
    }

    /// The files it keeps that must all be there for it to be ready: every
    /// Streamline file, the FidelityFX files whose hashes Ravana knows, as
    /// the release may lack the other, and the Agility runtime.
    fn needed(self) -> Vec<&'static str> {
        match self {
            Self::Dlss => STREAMLINE_FILES.to_vec(),
            Self::Fsr => FIDELITYFX_FILES
                .iter()
                .filter(|(_, pinned)| pinned.is_some())
                .map(|&(name, _)| name)
                .collect(),
            Self::D3d12 => vec![AGILITY_RUNTIME],
        }
    }

    /// Whether every file it needs is in `config`'s extras. A file takes
    /// its name only once its checks pass, so a file there was checked.
    fn here(self, config: &Config) -> bool {
        let folder = extras(config).join(self.source().folder);
        self.needed()
            .into_iter()
            .all(|name| folder.join(name).is_file())
    }
}

/// The downloads whose files are all in `config`'s extras, in the launch
/// screen's order.
pub(crate) fn kept(config: &Config) -> Vec<Extra> {
    Extra::ALL
        .into_iter()
        .filter(|extra| extra.here(config))
        .collect()
}

/// Fetches `what` into Ravana's data folder on a live panel, or imports
/// it from `file` and prints its sheet; `plain` asks for lines. A failure
/// a panel or sheet shows says that a key closes the window when Ravana
/// has its console to itself, `alone`.
///
/// # Errors
///
/// Returns an error when a download or the import fails or a file fails
/// its checks; one a panel or sheet has shown as [`Shown`].
pub(crate) fn run(
    config: &Config,
    what: Download,
    file: Option<&Path>,
    plain: bool,
    alone: bool,
) -> Result<()> {
    ensure!(
        file.is_none() || what == Download::Bcpack,
        "only bcpack is imported from a file"
    );
    let (source, work) = match what {
        Download::Bcpack => return bcpack(config, file, plain, alone),
        Download::Dlss => (Extra::Dlss.source(), Extra::Dlss.work()),
        Download::Fsr => (Extra::Fsr.source(), Extra::Fsr.work()),
        Download::D3d12 => (Extra::D3d12.source(), Extra::D3d12.work()),
        Download::Aftermath => (aftermath_source(), aftermath as Fetch),
    };
    let target = folder(config, &source.folder)?;
    let surface = terminal::live(plain);
    let mut panel = Panel::start(&source, &target, surface, alone);
    let outcome = work(&mut panel, &target);
    let lines = panel.end(outcome)?;
    terminal::result(&lines, &surface, plain)?;
    Ok(())
}

/// Fetches `extra` into `config`'s extras for the launch screen, as
/// `ravana get` does and on its panel on standard error, a console the
/// screen has; the panel is erased once the work ends, so the screen comes
/// back where it was. What was kept, in words.
///
/// # Errors
///
/// Returns an error when the folder cannot be made, the download fails or
/// a file fails its checks.
pub(crate) fn fetch(config: &Config, extra: Extra) -> Result<String> {
    let source = extra.source();
    let target = folder(config, &source.folder)?;
    let surface = terminal::surface(Stream::Error, false);
    let mut panel = Panel::start(&source, &target, surface, false);
    let outcome = extra.work()(&mut panel, &target);
    panel.close(outcome)
}

/// The folder downloads go into, each in a folder of its own.
pub(crate) fn extras(config: &Config) -> PathBuf {
    config.data_dir().join("redist")
}

/// The folder a download goes into, made if needed.
///
/// # Errors
///
/// Returns an error when the folder cannot be made.
fn folder(config: &Config, name: &str) -> Result<PathBuf> {
    let folder = extras(config).join(name);
    config.create_dir(&folder)?;
    Ok(folder)
}

/// `text`, plain.
fn plain(text: impl Into<String>) -> Piece {
    (Tone::Plain, text.into())
}

/// The quiet dot between facts on one line.
fn dot() -> Piece {
    (Tone::Quiet, String::from(" · "))
}

/// The header's rows of `source` going into `into`: where it comes from,
/// where it goes, how it is checked and which PCs need it.
fn header(source: &Source, into: &str) -> Vec<(&'static str, Vec<Piece>)> {
    let mut rows = vec![
        ("from", source.from.clone()),
        ("into", vec![plain(into)]),
        ("checks", vec![plain(source.checks)]),
    ];
    if let Some(needed) = source.needed {
        rows.push(("needed", vec![plain(needed)]));
    }
    rows
}

/// The row of a file `size` bytes large that passed `check`.
fn checked(name: &str, size: u64, check: Check) -> Row {
    let check = match check {
        Check::Signed(maker) => format!("signed by {}", maker.name),
        Check::Hashed => String::from("known SHA-256"),
    };
    Row::item(
        Mark::Done,
        name,
        &format!("{} · {check}", panel::bytes(size)),
    )
}

/// The row of a file `size` bytes large refused for `why`.
fn refused(name: &str, size: u64, why: &str) -> Row {
    Row::item(
        Mark::Failed,
        name,
        &format!("{} · {why}", panel::bytes(size)),
    )
}

/// The row of a file `server` would not give, answering `status`.
fn answered(name: &str, server: &str, status: u32) -> Row {
    Row::item(Mark::Failed, name, &format!("{server} answered {status}"))
}

/// The row of a file the release does not have.
fn missing(name: &str) -> Row {
    Row::item(Mark::Info, name, "not in this release")
}

/// The row of a file not yet fetched.
fn waiting(name: &str) -> Row {
    Row::item(Mark::Waiting, name, "waiting")
}

/// The row of a file being fetched: `done` bytes of `size`, when known.
fn busy(name: &str, done: u64, size: Option<u64>) -> Row {
    let detail = size.map_or_else(
        || format!("{} so far", panel::bytes(done)),
        |size| progress::part(Unit::Bytes, done.min(size), size),
    );
    Row::item(Mark::Busy, name, &detail)
}

/// `row` as a download stopped by an error leaves it: the file being
/// fetched failed, with how far it got; any other row as it was.
fn stalled(row: Row) -> Row {
    match row {
        Row::Item {
            mark: Mark::Busy,
            text,
            detail,
        } => Row::item(Mark::Failed, &text, &detail),
        row => row,
    }
}

/// The left of the footer of a download that ended well: the files kept,
/// then those the release does not have, or else the time it took.
fn footer(kept: u64, skipped: u64, took: Duration) -> Vec<Piece> {
    let last = if skipped > 0 {
        format!("{} not in this release", panel::grouped(skipped))
    } else {
        panel::duration(took)
    };
    vec![
        plain(panel::counted(kept, "file kept", "files kept")),
        dot(),
        plain(last),
    ]
}

/// What a download kept, in words for a view's news: the files `kept`,
/// each signed by `maker`, those the release does not have, `skipped`,
/// and the maker's `licence` beside them when it was saved.
fn kept_words(kept: u64, skipped: u64, maker: Maker, licence: Option<&str>) -> String {
    let signed = if kept == 1 { "signed" } else { "each signed" };
    let mut words = format!(
        "{}, {signed} by {}",
        panel::counted(kept, "file kept", "files kept"),
        maker.name
    );
    if skipped > 0 {
        let _ = write!(words, ", {} not in this release", panel::grouped(skipped));
    }
    if let Some(licence) = licence {
        let _ = write!(words, "; {licence}");
    }
    words
}

/// The ending of a download that went well: the files' `rows`, the
/// footer of the `kept` and `skipped` files or the time it `took`, and
/// `hint`.
fn finished(rows: Vec<Row>, kept: u64, skipped: u64, took: Duration, hint: &str) -> Ending {
    Ending::new(rows)
        .footer(footer(kept, skipped, took))
        .hint(hint)
}

/// The ending of a download `error` stopped: the files' `rows`, the one
/// being fetched failed, then the stopped row with the error; the footer
/// keeps the time and the count of errors, its hint that a key closes the
/// window when `alone`.
fn stopped(rows: Vec<Row>, error: &anyhow::Error, alone: bool) -> Ending {
    Ending::new(rows.into_iter().map(stalled).collect())
        .block(vec![crate::stopped::row(&format!("{error:#}"))])
        .hint(if alone { KEY } else { "" })
}

/// A file refused by its checks: its row, and why, as an error.
#[derive(Debug)]
struct Refused {
    /// Its row.
    row: Row,
    /// Why.
    error: anyhow::Error,
}

/// A download on its live panel: the progress, its download stage, each
/// file's row as it stands, the bytes fetched, the files kept and those
/// the release does not have, and whether the maker's licence was saved.
#[derive(Debug)]
struct Panel {
    /// The progress.
    progress: Progress,
    /// The download's stage.
    stage: Arc<Stage>,
    /// Each file's row.
    rows: Vec<Row>,
    /// The bytes fetched.
    fetched: u64,
    /// The files kept.
    kept: u64,
    /// The files the release does not have.
    skipped: u64,
    /// The maker every file is signed by.
    maker: Maker,
    /// What the hint says of the maker's licence once it is saved.
    licence: &'static str,
    /// Whether the maker's licence was saved.
    saved: bool,
    /// When the download began.
    began: Instant,
    /// Where the panel is drawn; a console shows the error that stops it.
    surface: Surface,
    /// Whether Ravana has its console to itself, which a key closes.
    alone: bool,
}

impl Panel {
    /// Starts the panel of `source` going into `into`, with a waiting row
    /// for each of its files, on `surface`; a failure's hint says that a
    /// key closes the window when `alone`.
    fn start(source: &Source, into: &Path, surface: Surface, alone: bool) -> Self {
        let progress = Progress::start(
            source.words,
            &source.context,
            header(source, &shown_path(into)),
            &[DOWNLOAD],
            source.files.len(),
            surface,
        );
        progress.hint(KEPT_ONCE);
        let stage = progress.stage(0);
        stage.tell_tenths();
        stage.begin(0);
        stage.open();
        let rows: Vec<Row> = source.files.iter().map(|name| waiting(name)).collect();
        for (index, row) in rows.iter().enumerate() {
            progress.line(index).put(row.clone());
        }
        Self {
            progress,
            stage,
            rows,
            fetched: 0,
            kept: 0,
            skipped: 0,
            maker: source.maker,
            licence: source.licence,
            saved: false,
            began: Instant::now(),
            surface,
            alone,
        }
    }

    /// Shows `row` for the file at `index`.
    fn show(&mut self, index: usize, row: Row) {
        self.progress.line(index).put(row.clone());
        self.rows[index] = row;
    }

    /// Fetches `url`, the bytes `range` (first and last) only when given,
    /// counting the bytes on the download's bar and, for `file`, on the row
    /// of the file at its index, named, as a part of its size when known;
    /// the row keeps how far it got when the request fails.
    ///
    /// # Errors
    ///
    /// Returns an error when the request fails.
    fn fetch(
        &mut self,
        url: &str,
        range: Option<(u64, u64)>,
        file: Option<(usize, &str, Option<u64>)>,
    ) -> Result<Response> {
        let stage = Arc::clone(&self.stage);
        let line = file.map(|(index, name, size)| {
            let line = self.progress.line(index);
            line.put(busy(name, 0, size));
            line
        });
        let mut done = 0_u64;
        let response = ravana_sys::net::get_with(url, range, &mut |count| {
            stage.advance(count);
            done += count;
            if let (Some(line), Some((_, name, size))) = (&line, file) {
                line.put(busy(name, done, size));
            }
        });
        self.fetched += done;
        if let Some((index, name, size)) = file {
            self.rows[index] = busy(name, done, size);
        }
        response.map_err(Into::into)
    }

    /// Says that `more` bytes are still to fetch beyond those fetched, so
    /// the download's bar fills towards the whole; said once, when the
    /// whole is known.
    fn plan(&self, more: u64) {
        self.stage.grow(self.fetched + more);
        self.stage.close();
    }

    /// Keeps `bytes` at `path` as the file at `index` once they pass their
    /// checks, `pinned` the SHA-256 they must have when given.
    ///
    /// # Errors
    ///
    /// Returns an error when the file fails a check or cannot be kept.
    fn keep(
        &mut self,
        index: usize,
        path: &Path,
        bytes: &[u8],
        pinned: Option<&str>,
    ) -> Result<()> {
        match keep(path, bytes, pinned, self.maker) {
            Ok(row) => {
                self.show(index, row);
                self.kept += 1;
                Ok(())
            }
            Err(Refused { row, error }) => {
                self.show(index, row);
                Err(error)
            }
        }
    }

    /// Shows that the release does not have the file at `index`, `name`.
    fn skip(&mut self, index: usize, name: &str) {
        self.show(index, missing(name));
        self.skipped += 1;
    }

    /// Writes the maker's licence, `bytes`, to `path`, for the last
    /// frame's hint to say so.
    ///
    /// # Errors
    ///
    /// Returns an error when the licence cannot be written.
    fn save(&mut self, path: &Path, bytes: &[u8]) -> Result<()> {
        std::fs::write(path, bytes).with_context(|| format!("writing {}", path.display()))?;
        self.saved = true;
        Ok(())
    }

    /// Ends the panel as `outcome` says: the files' rows stay under the
    /// download's bar, with the files kept and the time taken, and the
    /// licence's hint when it was saved, or with the error that stopped
    /// it. The rows and the footer as lines, for standard output.
    ///
    /// # Errors
    ///
    /// Returns the error that stopped the download, as [`Shown`] when the
    /// panel showed it on a console.
    fn end(self, outcome: Result<()>) -> Result<Vec<String>> {
        let Self {
            progress,
            stage,
            rows,
            kept,
            skipped,
            licence,
            saved,
            began,
            surface,
            alone,
            ..
        } = self;
        match outcome {
            Ok(()) => {
                stage.close();
                stage.finish();
                let hint = if saved { licence } else { "" };
                Ok(progress.end(finished(rows, kept, skipped, began.elapsed(), hint)))
            }
            Err(error) => {
                stage.fail();
                progress.error(1);
                let _ = progress.end(stopped(rows, &error, alone));
                Err(if matches!(surface, Surface::Console { .. }) {
                    anyhow::Error::new(Shown(error))
                } else {
                    error
                })
            }
        }
    }

    /// Ends the panel as `outcome` says and erases it, for the view that
    /// asked for the download to come back: the files kept, in words, with
    /// the maker's licence when it was saved.
    ///
    /// # Errors
    ///
    /// Returns the error that stopped the download, for that view to tell.
    fn close(self, outcome: Result<()>) -> Result<String> {
        let Self {
            progress,
            stage,
            kept,
            skipped,
            maker,
            licence,
            saved,
            ..
        } = self;
        match outcome {
            Ok(()) => {
                stage.close();
                stage.finish();
                progress.clear();
                Ok(kept_words(kept, skipped, maker, saved.then_some(licence)))
            }
            Err(error) => {
                stage.fail();
                progress.clear();
                Err(error)
            }
        }
    }
}

/// DLSS through Streamline, as its panel words it.
fn streamline_source() -> Source {
    Source {
        words: "get dlss",
        context: String::from("NVIDIA DLSS through Streamline"),
        from: vec![
            plain(Extra::Dlss.origin()),
            dot(),
            plain(format!("Streamline {STREAMLINE_TAG}")),
        ],
        checks: "NVIDIA's signature on every file",
        needed: None,
        folder: format!("nvidia-streamline-{STREAMLINE_TAG}"),
        files: Vec::from(STREAMLINE_FILES.map(String::from)),
        maker: NVIDIA,
        licence: "NVIDIA's licences are saved beside them",
    }
}

/// Takes Streamline's DLSS files out of NVIDIA's release archive into
/// `target`, with its licence, counting them on `panel`.
///
/// # Errors
///
/// Returns an error when the archive cannot be read or a file fails its
/// checks.
fn streamline(panel: &mut Panel, target: &Path) -> Result<()> {
    let url = format!(
        "https://github.com/NVIDIA-RTX/Streamline/releases/download/{STREAMLINE_TAG}/streamline-sdk-{STREAMLINE_TAG}.zip"
    );
    let total = panel.fetch(&url, Some((0, 0)), None)?.total;
    ensure!(total > 0, "the release archive has no length");
    let tail_start = total.saturating_sub(TAIL);
    let tail = part(
        panel.fetch(&url, Some((tail_start, total - 1)), None)?,
        tail_start,
    )?;
    let (offset, size) = zip::directory_span(&tail)?;
    let directory = if offset >= tail_start {
        let start = usize::try_from(offset - tail_start)?;
        tail.get(start..start + usize::try_from(size)?)
            .context("the archive directory is cut short")?
            .to_vec()
    } else {
        part(
            panel.fetch(&url, Some((offset, offset + size - 1)), None)?,
            offset,
        )?
    };
    let entries = zip::entries(&directory)?;
    let mut wanted = Vec::with_capacity(STREAMLINE_FILES.len());
    for name in STREAMLINE_FILES {
        wanted.push(
            entries
                .iter()
                .find(|entry| entry.name.ends_with(&format!("bin/x64/{name}")))
                .with_context(|| format!("the archive holds no {name}"))?,
        );
    }
    let licence = entries.iter().find(|entry| {
        entry.name.to_ascii_lowercase().ends_with("license.txt") && !entry.name.contains("bin/")
    });
    let last = |entry: &zip::Entry| (entry.header + zip::span_of(entry)).min(total) - 1;
    panel.plan(
        wanted
            .iter()
            .copied()
            .chain(licence)
            .map(|entry| last(entry) + 1 - entry.header)
            .sum(),
    );
    for (index, (entry, name)) in wanted.iter().zip(STREAMLINE_FILES).enumerate() {
        let end = last(entry);
        let file = Some((index, name, Some(end + 1 - entry.header)));
        let piece = part(
            panel.fetch(&url, Some((entry.header, end)), file)?,
            entry.header,
        )?;
        let bytes = zip::unpack(entry, &piece)?;
        panel.keep(index, &target.join(name), &bytes, None)?;
    }
    if let Some(licence) = licence {
        let piece = part(
            panel.fetch(&url, Some((licence.header, last(licence))), None)?,
            licence.header,
        )?;
        panel.save(
            &target.join("nvidia-streamline-license.txt"),
            &zip::unpack(licence, &piece)?,
        )?;
    }
    Ok(())
}

/// FSR from AMD's FSR SDK, as its panel words it.
fn fidelityfx_source() -> Source {
    Source {
        words: "get fsr",
        context: String::from("AMD FSR 3.1 and 4"),
        from: vec![
            plain(Extra::Fsr.origin()),
            dot(),
            plain(format!("AMD FSR SDK {FIDELITYFX_TAG}")),
        ],
        checks: "known SHA-256 hashes and AMD's signature",
        needed: None,
        folder: format!("amd-fidelityfx-{FIDELITYFX_TAG}"),
        files: Vec::from(FIDELITYFX_FILES.map(|(name, _)| String::from(name))),
        maker: AMD,
        licence: "AMD's licence is saved beside them",
    }
}

/// Fetches the FidelityFX files into `target`, with AMD's licence,
/// counting them on `panel`; a file AMD vouches for by signature alone may
/// be missing from the release.
///
/// # Errors
///
/// Returns an error when a file fails to download or its checks.
fn fidelityfx(panel: &mut Panel, target: &Path) -> Result<()> {
    let base = format!(
        "https://raw.githubusercontent.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/{FIDELITYFX_TAG}/Kits/FidelityFX"
    );
    for (index, (name, pinned)) in FIDELITYFX_FILES.into_iter().enumerate() {
        let file = Some((index, name, None));
        let response = panel.fetch(&format!("{base}/signedbin/{name}"), None, file)?;
        if response.status != 200 {
            if pinned.is_none() {
                panel.skip(index, name);
                continue;
            }
            panel.show(index, answered(name, "the server", response.status));
            bail!("{name}: the server answered {}", response.status);
        }
        panel.keep(index, &target.join(name), &response.body, pinned)?;
    }
    let licence = panel.fetch(&format!("{base}/docs/license.md"), None, None)?;
    if licence.status == 200 {
        panel.save(&target.join("amd-fidelityfx-license.md"), &licence.body)?;
    }
    Ok(())
}

/// The name of the Agility runtime's package on nuget.org.
fn agility_package() -> String {
    format!("microsoft.direct3d.d3d12.{AGILITY_VERSION}.nupkg")
}

/// The Direct3D 12 Agility runtime, as its panel words it.
fn agility_source() -> Source {
    Source {
        words: "get d3d12",
        context: format!("Direct3D 12 Agility {AGILITY_VERSION}"),
        from: vec![
            plain(Extra::D3d12.origin()),
            dot(),
            plain(format!("Microsoft.Direct3D.D3D12 {AGILITY_VERSION}")),
        ],
        checks: "known SHA-256 hashes and Microsoft's signature",
        needed: Some("only where Windows' own Direct3D 12 is older; Windows 11 has a current one"),
        folder: format!("d3d12-agility-{AGILITY_VERSION}"),
        files: vec![agility_package(), String::from(AGILITY_RUNTIME)],
        maker: MICROSOFT,
        licence: "Microsoft's licence is saved beside it",
    }
}

/// Microsoft's Direct3D 12 Agility runtime, for Windows builds whose own
/// Direct3D 12 is older than the shader model Ravana's shaders need: the
/// package fetched and checked, and its runtime and licence kept in
/// `target`, counted on `panel`.
///
/// # Errors
///
/// Returns an error when the package or the runtime fails its checks.
fn agility(panel: &mut Panel, target: &Path) -> Result<()> {
    let name = agility_package();
    let url = format!(
        "https://api.nuget.org/v3-flatcontainer/microsoft.direct3d.d3d12/{AGILITY_VERSION}/{name}"
    );
    let response = panel.fetch(&url, None, Some((0, name.as_str(), None)))?;
    if response.status != 200 {
        panel.show(0, answered(&name, "nuget.org", response.status));
        bail!("nuget.org answered {}", response.status);
    }
    let package = response.body;
    let size = u64::try_from(package.len())?;
    if sha256(&package) != AGILITY_PACKAGE {
        panel.show(0, refused(&name, size, "not the package Ravana knows"));
        bail!("the package is not the one Ravana knows");
    }
    panel.show(0, checked(&name, size, Check::Hashed));
    let entries = listing(&package)?;
    let core = take(
        &package,
        &entries,
        &format!("build/native/bin/x64/{AGILITY_RUNTIME}"),
    )?;
    panel.keep(1, &target.join(AGILITY_RUNTIME), &core, Some(AGILITY_CORE))?;
    if let Ok(licence) = take(&package, &entries, "LICENSE.txt") {
        panel.save(&target.join("microsoft-d3d12-license.txt"), &licence)?;
    }
    Ok(())
}

/// NVIDIA's Nsight Aftermath library, as its panel words it.
fn aftermath_source() -> Source {
    Source {
        words: "get aftermath",
        context: format!("NVIDIA Nsight Aftermath {AFTERMATH_RELEASE}"),
        from: vec![
            plain("NVIDIA's developer site"),
            dot(),
            plain(format!("Nsight Aftermath SDK {AFTERMATH_RELEASE}")),
        ],
        checks: "known SHA-256 hashes and NVIDIA's signature",
        needed: Some("only for the card driver's crash dumps, RAVANA_AFTERMATH, on an NVIDIA card"),
        folder: format!("nvidia-aftermath-{AFTERMATH_RELEASE}"),
        files: vec![
            String::from(AFTERMATH_ARCHIVE),
            String::from(AFTERMATH_LIBRARY),
        ],
        maker: NVIDIA,
        licence: "NVIDIA's licence is saved beside it",
    }
}

/// NVIDIA's Nsight Aftermath library, for the card driver's crash dumps
/// `RAVANA_AFTERMATH` asks for: the SDK's Windows archive fetched from
/// NVIDIA, which serves it without a login, and checked, and its library
/// and licence kept in `target`, counted on `panel`.
///
/// # Errors
///
/// Returns an error when the archive or the library fails its checks.
fn aftermath(panel: &mut Panel, target: &Path) -> Result<()> {
    let url = format!(
        "https://developer.nvidia.com/downloads/assets/tools/secure/nsight-aftermath-sdk/{}/windows_x64/{AFTERMATH_ARCHIVE}",
        AFTERMATH_RELEASE.replace('.', "_")
    );
    let response = panel.fetch(&url, None, Some((0, AFTERMATH_ARCHIVE, None)))?;
    if response.status != 200 {
        panel.show(
            0,
            answered(AFTERMATH_ARCHIVE, "NVIDIA's site", response.status),
        );
        bail!("NVIDIA's site answered {}", response.status);
    }
    let package = response.body;
    let size = u64::try_from(package.len())?;
    if sha256(&package) != AFTERMATH_PACKAGE {
        panel.show(
            0,
            refused(AFTERMATH_ARCHIVE, size, "not the archive Ravana knows"),
        );
        bail!("the archive is not the one Ravana knows");
    }
    panel.show(0, checked(AFTERMATH_ARCHIVE, size, Check::Hashed));
    let entries = listing(&package)?;
    let library = take(&package, &entries, &format!("lib/x64/{AFTERMATH_LIBRARY}"))?;
    panel.keep(
        1,
        &target.join(AFTERMATH_LIBRARY),
        &library,
        Some(AFTERMATH_CORE),
    )?;
    if let Ok(licence) = take(&package, &entries, "LICENSE") {
        panel.save(&target.join("nvidia-aftermath-license.txt"), &licence)?;
    }
    Ok(())
}

/// The entries of the archive `package`, held whole.
///
/// # Errors
///
/// Returns an error when its directory cannot be found or read.
fn listing(package: &[u8]) -> Result<Vec<zip::Entry>> {
    let (offset, span) = zip::directory_span(&package[package.len().saturating_sub(65_536)..])
        .or_else(|_| zip::directory_span(package))?;
    let start = usize::try_from(offset)?;
    let directory = package
        .get(start..start + usize::try_from(span)?)
        .context("the archive's directory is cut short")?;
    zip::entries(directory)
}

/// The file `name` of the archive `package`, held whole, among its
/// `entries`, unpacked.
///
/// # Errors
///
/// Returns an error when the archive holds no such file or it cannot be
/// unpacked.
fn take(package: &[u8], entries: &[zip::Entry], name: &str) -> Result<Vec<u8>> {
    let entry = entries
        .iter()
        .find(|entry| entry.name == name)
        .with_context(|| format!("the archive holds no {name}"))?;
    let header = usize::try_from(entry.header)?;
    zip::unpack(entry, package.get(header..).context("a damaged archive")?)
}

/// Imports Microsoft's BCPack decoder tables from `file`, a copy the user
/// has, into the data folder when it is the file Ravana's decoder is
/// written against, by its size and SHA-256, and prints the sheet that
/// says so on standard output; a file refused is told on standard error,
/// as a sheet on a console whose hint says that a key closes the window
/// when `alone`. Without a file, says where a copy of one's own goes,
/// [`unnamed`]. `plain` asks for lines.
///
/// # Errors
///
/// Returns an error when the file cannot be read or kept or it is not the
/// file Ravana knows, or when no file is named while the tables are not
/// here, as [`Shown`] when its sheet told it.
fn bcpack(config: &Config, file: Option<&Path>, plain: bool, alone: bool) -> Result<()> {
    let Some(file) = file else {
        return unnamed(config, plain, alone);
    };
    let bytes = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let size = u64::try_from(bytes.len())?;
    let hash = sha256(&bytes);
    if bytes.len() != TABLES_BYTES || hash != TABLES_SHA256 {
        let error = anyhow!(
            "{} is not the BCPack table file Ravana knows ({} bytes, SHA-256 {hash}); not \
             imported",
            file.display(),
            panel::grouped(size)
        );
        let name = file
            .file_name()
            .map_or_else(String::new, |name| panel::clean(&name.to_string_lossy()));
        let sheet = refusal(&shown_path(file), &name, size, alone);
        if matches!(
            terminal::surface(Stream::Error, plain),
            Surface::Console { .. }
        ) && terminal::print(&sheet, Stream::Error, plain).is_ok()
        {
            return Err(anyhow::Error::new(Shown(error)));
        }
        return Err(error);
    }
    crate::tables::keep(config, &bytes)?;
    terminal::print(
        &imported(&shown_path(file), &shown_path(&config.data_dir()), size),
        Stream::Output,
        plain,
    )?;
    Ok(())
}

/// Says where a copy of the BCPack tables of one's own goes, as `ravana
/// get bcpack` without a file asks, on a sheet: on standard output while
/// the tables in the data folder are ready, else on standard error, whose
/// hint then says that a key closes the window when `alone`. `plain` asks
/// for lines.
///
/// # Errors
///
/// Returns an error while the tables are not here, as nothing was
/// imported; as [`Shown`] when its sheet told it.
fn unnamed(config: &Config, plain: bool, alone: bool) -> Result<()> {
    let into = shown_path(&config.data_dir());
    if crate::tables::ready(config) {
        terminal::print(&where_to(&into, true, alone), Stream::Output, plain)?;
        return Ok(());
    }
    let error = anyhow!("no file named: {}", crate::tables::get(config));
    if matches!(
        terminal::surface(Stream::Error, plain),
        Surface::Console { .. }
    ) && terminal::print(&where_to(&into, false, alone), Stream::Error, plain).is_ok()
    {
        return Err(anyhow::Error::new(Shown(error)));
    }
    Err(error)
}

/// The sheet of `ravana get bcpack` without a file: the tables in `into`
/// imported and checked when `ready`, else not here, as Ravana ships and
/// downloads none; the steps to a copy of one's own; and nothing imported,
/// for no file was named, or, while they are not here, that a key closes
/// the window when `alone`.
fn where_to(into: &str, ready: bool, alone: bool) -> Sheet {
    let (state, hint) = if ready {
        (
            Row::item(Mark::Done, TABLES_FILE, "imported and checked"),
            "no file named",
        )
    } else {
        (
            Row::item(
                Mark::Failed,
                TABLES_FILE,
                "not here: Ravana ships and downloads none",
            ),
            if alone { KEY } else { "no file named" },
        )
    };
    Sheet::new("get bcpack")
        .context(TABLES)
        .label("into", vec![plain(into)])
        .label("checks", vec![plain(TABLES_CHECK)])
        .block(vec![state])
        .block(crate::tables::steps(into, ""))
        .footer(vec![plain("nothing imported")], hint)
}

/// The sheet of BCPack tables `size` bytes large imported from `from` into
/// `into`.
fn imported(from: &str, into: &str, size: u64) -> Sheet {
    Sheet::new("get bcpack")
        .context(TABLES)
        .label("from", vec![plain(from)])
        .label("into", vec![plain(into)])
        .label("checks", vec![plain(TABLES_CHECK)])
        .block(vec![checked(TABLES_FILE, size, Check::Hashed)])
        .footer(
            vec![plain("1 file imported")],
            "the game's streamed textures need it",
        )
}

/// The sheet of a file `from`, named `name` and `size` bytes large, that
/// is not the BCPack tables Ravana knows; its hint gives the tables' size,
/// or says that a key closes the window when `alone`.
fn refusal(from: &str, name: &str, size: u64, alone: bool) -> Sheet {
    let hint = if alone {
        String::from(KEY)
    } else {
        format!(
            "the tables are a {} file",
            panel::bytes(u64::try_from(TABLES_BYTES).unwrap_or(u64::MAX))
        )
    };
    Sheet::new("get bcpack")
        .context(TABLES)
        .label("from", vec![plain(from)])
        .label("checks", vec![plain(TABLES_CHECK)])
        .block(vec![refused(name, size, "not the tables Ravana knows")])
        .footer(vec![plain("nothing imported")], &hint)
}

/// The body of `response` to a request for the bytes from `first`, when
/// the server answered with that part.
///
/// # Errors
///
/// Returns an error when the server does not answer with that part.
fn part(response: Response, first: u64) -> Result<Vec<u8>> {
    ensure!(
        response.status == 206 || (response.status == 200 && first == 0),
        "the server answered {} to a part request",
        response.status
    );
    Ok(response.body)
}

/// Checks `bytes` and writes them to `path`: against `pinned` when given,
/// then the written file's signature against `maker`'s. A file that fails
/// is not kept. Its row when kept.
///
/// # Errors
///
/// Returns its row, refused, and why when a check fails or the file
/// cannot be written.
fn keep(path: &Path, bytes: &[u8], pinned: Option<&str>, maker: Maker) -> Result<Row, Refused> {
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let refuse = |why: &str, error: anyhow::Error| Refused {
        row: refused(&name, size, why),
        error,
    };
    let hash = sha256(bytes);
    if pinned.is_some_and(|pinned| hash != pinned) {
        return Err(refuse(
            "not the file Ravana knows",
            anyhow!("{name} is not the file Ravana knows (SHA-256 {hash}); not kept"),
        ));
    }
    let partial = path.with_extension("part");
    if let Err(error) = std::fs::write(&partial, bytes) {
        return Err(refuse(
            "not written",
            anyhow::Error::new(error).context(format!("writing {}", partial.display())),
        ));
    }
    let mut wide: Vec<u16> = partial.as_os_str().encode_wide().collect();
    wide.push(0);
    let signer = ravana_sys::trust::signer(&wide);
    if !signer
        .as_deref()
        .is_some_and(|signer| signer.contains(maker.signer))
    {
        let _ = std::fs::remove_file(&partial);
        return Err(refuse(
            &format!("not signed by {}", maker.name),
            anyhow!(
                "{name} is not validly signed by {} ({}); not kept",
                maker.signer,
                signer.unwrap_or_else(|| String::from("no valid signature"))
            ),
        ));
    }
    if let Err(error) = std::fs::rename(&partial, path) {
        return Err(refuse(
            "not written",
            anyhow::Error::new(error).context(format!("keeping {}", path.display())),
        ));
    }
    Ok(checked(&name, size, Check::Signed(maker)))
}

/// The upper-case hex SHA-256 of `bytes`.
pub(crate) fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            let _ = write!(text, "{byte:02X}");
            text
        })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;
    use std::time::Duration;

    use ravana_core::display::{DisplayMode, FrameRate, Vrr};
    use ravana_core::graphics::Graphics;
    use ravana_core::output::Hud;
    use ravana_core::panel::{
        self, COLOURED, Glyphs, Mark, NARROWEST, PLAIN, Piece, Tone, square_glyph, stray_glyphs,
        visible_width,
    };
    use ravana_core::progress::Ending;
    use ravana_core::sheet::{Row, Sheet};
    use ravana_core::{Config, Console, Output};
    use ravana_formats::bcpack::TABLES_BYTES;

    use super::{
        AGILITY_SDK, AGILITY_VERSION, AMD, Check, Extra, KEY, MICROSOFT, NVIDIA, Source,
        aftermath_source, agility_source, answered, busy, checked, extras, fidelityfx_source,
        finished, footer, header, imported, kept, kept_words, missing, refusal, refused,
        sdk_version, sha256, stalled, stopped, streamline_source, waiting, where_to,
        windows_against_agility, windows_d3d12,
    };
    use crate::guard::WIDEST;

    /// Settings with nothing chosen, Ravana's home in `home`.
    fn config(home: &Path) -> Config {
        Config {
            game_dir: None,
            game_from: None,
            home: home.to_path_buf(),
            source: None,
            console: Console::SeriesX,
            output: Output::Auto,
            hud: Hud::Wide,
            graphics: Graphics::default(),
            display: DisplayMode::Fullscreen,
            monitor: None,
            resolution: None,
            refresh: None,
            frame_rate: FrameRate::Thirty,
            vrr: Vrr::Auto,
            warm: true,
        }
    }

    /// Puts a stand-in for each file `extra` needs where `config`'s extras
    /// keep it, as a download whose checks passed leaves it; nothing is
    /// fetched.
    ///
    /// # Errors
    ///
    /// Returns the error of making the folder or writing a file.
    pub(crate) fn place(config: &Config, extra: Extra) -> std::io::Result<()> {
        let folder = extras(config).join(extra.source().folder);
        std::fs::create_dir_all(&folder)?;
        for name in extra.needed() {
            std::fs::write(folder.join(name), b"kept")?;
        }
        Ok(())
    }

    /// A download reads as here once every file it needs is in its folder
    /// under the extras: all eight of Streamline's, the three FidelityFX
    /// files, whose hashes Ravana knows, and the Agility runtime without
    /// its package; one file gone and it is not. Each names its release and
    /// about what it fetches.
    #[test]
    fn reads_what_is_here() {
        let home = tempfile::tempdir().unwrap();
        let config = config(home.path());
        assert_eq!(kept(&config), Vec::<Extra>::new());
        place(&config, Extra::Fsr).unwrap();
        assert_eq!(kept(&config), [Extra::Fsr]);
        let fsr = extras(&config).join("amd-fidelityfx-v2.4.0");
        assert!(fsr.join("amd_fidelityfx_loader_dx12.dll").is_file());
        assert!(fsr.join("amd_fidelityfx_upscaler_dx12.dll").is_file());
        place(&config, Extra::D3d12).unwrap();
        place(&config, Extra::Dlss).unwrap();
        assert_eq!(kept(&config), Extra::ALL);
        let streamline = extras(&config).join("nvidia-streamline-v2.14.16");
        assert_eq!(std::fs::read_dir(&streamline).unwrap().count(), 8);
        std::fs::remove_file(streamline.join("nvngx_dlssg.dll")).unwrap();
        assert_eq!(kept(&config), [Extra::Fsr, Extra::D3d12]);
        assert!(
            extras(&config)
                .join("d3d12-agility-1.614.1")
                .join("D3D12Core.dll")
                .is_file()
        );
        let said: Vec<(&str, String, u32)> = Extra::ALL
            .iter()
            .map(|extra| (extra.name(), extra.release(), extra.megabytes()))
            .collect();
        assert_eq!(
            said,
            [
                ("DLSS", String::from("Streamline v2.14.16"), 67),
                ("FSR", String::from("AMD FSR SDK v2.4.0"), 83),
                ("D3D12", String::from("Agility SDK 1.614.1"), 3),
            ]
        );
    }

    /// What a download kept reads, for the launch screen's news: the files
    /// kept and whose signature each carries, those the release lacks, and
    /// the licence when it was saved.
    #[test]
    fn words_what_was_kept() {
        assert_eq!(
            kept_words(8, 0, NVIDIA, Some(streamline_source().licence)),
            "8 files kept, each signed by NVIDIA; NVIDIA's licences are saved beside them"
        );
        assert_eq!(
            kept_words(2, 1, AMD, None),
            "2 files kept, each signed by AMD, 1 not in this release"
        );
        assert_eq!(
            kept_words(1, 0, MICROSOFT, Some(agility_source().licence)),
            "1 file kept, signed by Microsoft; Microsoft's licence is saved beside it"
        );
    }

    /// The frame `ravana get dlss` leaves, as the mockup draws it: 80 columns
    /// wide, without colour, in the square set.
    const DLSS: &str = r"┌──────────────────────────────────────────────────────────────────────────────┐
│ RAVANA 0.4.0-beta4 · get dlss                 NVIDIA DLSS through Streamline │
├──────────────────────────────────────────────────────────────────────────────┤
│ from      NVIDIA's GitHub · Streamline v2.14.16                              │
│ into      %LOCALAPPDATA%\Ravana\data\redist\nvidia-streamline-v2.14.16       │
│ checks    NVIDIA's signature on every file                                   │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ download    ══════════════════════ 67.4 MiB in 1:12                        │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ sl.interposer.dll                             612.0 KiB · signed by NVIDIA │
│ √ sl.common.dll                                   5.6 MiB · signed by NVIDIA │
│ √ sl.dlss.dll                                   740.5 KiB · signed by NVIDIA │
│ √ sl.dlss_g.dll                                   1.4 MiB · signed by NVIDIA │
│ √ sl.reflex.dll                                 389.0 KiB · signed by NVIDIA │
│ √ sl.pcl.dll                                    361.5 KiB · signed by NVIDIA │
│ √ nvngx_dlss.dll                                 56.2 MiB · signed by NVIDIA │
│ √ nvngx_dlssg.dll                                 2.2 MiB · signed by NVIDIA │
├──────────────────────────────────────────────────────────────────────────────┤
│ 8 files kept · 1:12                  NVIDIA's licences are saved beside them │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
└──────────────────────────────────────────────────────────────────────────────┘";

    /// The frame `ravana get fsr` leaves, as the mockup draws it.
    const FSR: &str = r"┌──────────────────────────────────────────────────────────────────────────────┐
│ RAVANA 0.4.0-beta4 · get fsr                               AMD FSR 3.1 and 4 │
├──────────────────────────────────────────────────────────────────────────────┤
│ from      AMD's GitHub · AMD FSR SDK v2.4.0                                  │
│ into      %LOCALAPPDATA%\Ravana\data\redist\amd-fidelityfx-v2.4.0            │
│ checks    known SHA-256 hashes and AMD's signature                           │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ download    ══════════════════════ 83.3 MiB in 9.4 s                       │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ amd_fidelityfx_loader_dx12.dll                    38.3 KiB · signed by AMD │
│ √ amd_fidelityfx_framegeneration_dx12.dll           28.3 MiB · signed by AMD │
│ √ amd_fidelityfx_upscaler_dx12.dll                  55.0 MiB · signed by AMD │
├──────────────────────────────────────────────────────────────────────────────┤
│ 3 files kept · 9.4 s                      AMD's licence is saved beside them │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
└──────────────────────────────────────────────────────────────────────────────┘";

    /// The frame `ravana get d3d12` leaves, as the mockup draws it.
    const D3D12: &str = r"┌──────────────────────────────────────────────────────────────────────────────┐
│ RAVANA 0.4.0-beta4 · get d3d12                   Direct3D 12 Agility 1.614.1 │
├──────────────────────────────────────────────────────────────────────────────┤
│ from      nuget.org · Microsoft.Direct3D.D3D12 1.614.1                       │
│ into      %LOCALAPPDATA%\Ravana\data\redist\d3d12-agility-1.614.1            │
│ checks    known SHA-256 hashes and Microsoft's signature                     │
│ needed    only where Windows' own Direct3D 12 is older; Windows 11 has a     │
│           current one                                                        │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ download    ══════════════════════ 3.0 MiB in 1.2 s                        │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ microsoft.direct3d.d3d12.1.614.1.nupkg             3.0 MiB · known SHA-256 │
│ √ D3D12Core.dll                                4.9 MiB · signed by Microsoft │
├──────────────────────────────────────────────────────────────────────────────┤
│ 1 file kept · 1.2 s                   Microsoft's licence is saved beside it │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
└──────────────────────────────────────────────────────────────────────────────┘";

    /// The frame `ravana get aftermath` leaves, as the mockup draws it.
    const AFTERMATH: &str = r"┌──────────────────────────────────────────────────────────────────────────────┐
│ RAVANA 0.4.0-beta4 · get aftermath          NVIDIA Nsight Aftermath 2026.3.0 │
├──────────────────────────────────────────────────────────────────────────────┤
│ from      NVIDIA's developer site · Nsight Aftermath SDK 2026.3.0            │
│ into      %LOCALAPPDATA%\Ravana\data\redist\nvidia-aftermath-2026.3.0        │
│ checks    known SHA-256 hashes and NVIDIA's signature                        │
│ needed    only for the card driver's crash dumps, RAVANA_AFTERMATH, on an    │
│           NVIDIA card                                                        │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ download    ══════════════════════ 4.8 MiB in 2.6 s                        │
├──────────────────────────────────────────────────────────────────────────────┤
│ √ NVIDIA_Nsight_Aftermath_SDK_2026.3.0.26197-windows_x64.zip                 │
│                                                      4.8 MiB · known SHA-256 │
│ √ GFSDK_Aftermath_Lib.x64.dll                     8.8 MiB · signed by NVIDIA │
├──────────────────────────────────────────────────────────────────────────────┤
│ 1 file kept · 2.6 s                      NVIDIA's licence is saved beside it │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
└──────────────────────────────────────────────────────────────────────────────┘";

    /// The sheet of a file that is not the BCPack tables, as the mockup
    /// draws it.
    const REFUSED: &str = r"┌──────────────────────────────────────────────────────────────────────────────┐
│ RAVANA 0.4.0-beta4 · get bcpack                        BCPack decoder tables │
├──────────────────────────────────────────────────────────────────────────────┤
│ from      D:\Files\x.bin                                                     │
│ checks    its known SHA-256 hash                                             │
├──────────────────────────────────────────────────────────────────────────────┤
│ × x.bin                                4.0 KiB · not the tables Ravana knows │
├──────────────────────────────────────────────────────────────────────────────┤
│ nothing imported                              the tables are a 76.2 KiB file │
├──────────────────────────────────────────────────────────────────────────────┤
│ Released under GPL-3.0 license                      Made with ♥ in Sri Lanka │
└──────────────────────────────────────────────────────────────────────────────┘";

    /// `tenths` tenths of a kibibyte, in bytes.
    fn kib(tenths: u64) -> u64 {
        tenths * 1024 / 10
    }

    /// `tenths` tenths of a mebibyte, in bytes.
    fn mib(tenths: u64) -> u64 {
        tenths * (1 << 20) / 10
    }

    /// The text of `pieces`, without their tones.
    fn text(pieces: Vec<Piece>) -> String {
        pieces.into_iter().map(|(_, text)| text).collect()
    }

    /// The frame a download leaves, put together as its panel's last frame
    /// is: the title and header of `source` going into `into`, the
    /// download's row saying `download`, the files' `rows`, and the footer
    /// `left` with the licence's hint.
    fn frame(
        source: &Source,
        into: &str,
        download: &str,
        rows: Vec<Row>,
        left: Vec<Piece>,
    ) -> Sheet {
        let mut sheet = Sheet::new(source.words).context(&source.context);
        for (label, value) in header(source, into) {
            sheet = sheet.label(label, value);
        }
        sheet
            .block(vec![Row::gauge(
                Mark::Done,
                "download",
                1.0,
                vec![(Tone::Plain, download.to_owned())],
            )])
            .block(rows)
            .footer(left, source.licence)
    }

    /// `sheet` drawn 80 columns wide without colour, in the square set,
    /// every glyph one every console font has; and every line as wide as
    /// the frame at every width it takes, coloured or not.
    fn square(sheet: &Sheet) -> String {
        for width in NARROWEST..=WIDEST {
            for palette in [&COLOURED, &PLAIN] {
                for line in sheet.framed(width + 1, palette) {
                    assert_eq!(visible_width(&line), width, "{width}: {line}");
                }
            }
        }
        let lines: Vec<String> = sheet
            .framed(81, &PLAIN)
            .iter()
            .map(|line| Glyphs::Square.draw(line))
            .collect();
        for line in &lines {
            assert!(line.chars().all(square_glyph), "{line}");
        }
        lines.join("\n")
    }

    /// Rows say each file's size and how it was checked, signed by its
    /// maker or by a SHA-256 Ravana knows; a file the release does not have
    /// is news, not a failure; a file being fetched says how far it got;
    /// the footer counts the files kept, then those skipped or the time
    /// taken.
    #[test]
    fn rows_word_files() {
        assert_eq!(
            checked("sl.interposer.dll", kib(6_120), Check::Signed(NVIDIA)),
            Row::item(
                Mark::Done,
                "sl.interposer.dll",
                "612.0 KiB · signed by NVIDIA"
            )
        );
        assert_eq!(
            checked(
                "amd_fidelityfx_loader_dx12.dll",
                mib(12),
                Check::Signed(AMD)
            ),
            Row::item(
                Mark::Done,
                "amd_fidelityfx_loader_dx12.dll",
                "1.2 MiB · signed by AMD"
            )
        );
        assert_eq!(
            checked("D3D12Core.dll", mib(49), Check::Signed(MICROSOFT)),
            Row::item(Mark::Done, "D3D12Core.dll", "4.9 MiB · signed by Microsoft")
        );
        assert_eq!(
            checked("package.nupkg", mib(30), Check::Hashed),
            Row::item(Mark::Done, "package.nupkg", "3.0 MiB · known SHA-256")
        );
        assert_eq!(
            missing("amd_fidelityfx_upscaler_dx12.dll"),
            Row::item(
                Mark::Info,
                "amd_fidelityfx_upscaler_dx12.dll",
                "not in this release"
            )
        );
        assert_eq!(
            refused("x.bin", 4_096, "not the tables Ravana knows"),
            Row::item(
                Mark::Failed,
                "x.bin",
                "4.0 KiB · not the tables Ravana knows"
            )
        );
        assert_eq!(
            answered("loader.dll", "the server", 404),
            Row::item(Mark::Failed, "loader.dll", "the server answered 404")
        );
        assert_eq!(
            waiting("nvngx_dlssg.dll"),
            Row::item(Mark::Waiting, "nvngx_dlssg.dll", "waiting")
        );
        assert_eq!(
            busy("nvngx_dlss.dll", mib(219), Some(mib(562))),
            Row::item(Mark::Busy, "nvngx_dlss.dll", "21.9 of 56.2 MiB")
        );
        assert_eq!(
            busy("loader.dll", mib(12), None),
            Row::item(Mark::Busy, "loader.dll", "1.2 MiB so far")
        );
        assert_eq!(
            text(footer(8, 0, Duration::from_secs(72))),
            "8 files kept · 1:12"
        );
        assert_eq!(
            text(footer(2, 1, Duration::from_millis(4_100))),
            "2 files kept · 1 not in this release"
        );
        assert_eq!(
            text(footer(1, 0, Duration::from_millis(1_200))),
            "1 file kept · 1.2 s"
        );
        assert_eq!(
            sha256(b"abc"),
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
        assert_eq!(stray_glyphs(include_str!("get.rs")), Vec::<char>::new());
    }

    /// A download that went well ends with its rows and footer and the
    /// licence's hint; one an error stopped marks the file it was fetching
    /// failed with how far it got, leaves the others as they were, and adds
    /// the stopped row with the error, its hint saying that a key closes
    /// the window when Ravana has its console to itself.
    #[test]
    fn failures_mark_rows() {
        let rows = vec![
            checked("sl.interposer.dll", kib(6_120), Check::Signed(NVIDIA)),
            busy("nvngx_dlss.dll", mib(219), Some(mib(562))),
            waiting("nvngx_dlssg.dll"),
        ];
        assert_eq!(
            finished(
                rows.clone(),
                1,
                0,
                Duration::from_secs(72),
                "NVIDIA's licences are saved beside them"
            ),
            Ending::new(rows.clone())
                .footer(footer(1, 0, Duration::from_secs(72)))
                .hint("NVIDIA's licences are saved beside them")
        );
        let error = anyhow::anyhow!("the server answered 503 to a part request");
        let marked = vec![
            rows[0].clone(),
            Row::item(Mark::Failed, "nvngx_dlss.dll", "21.9 of 56.2 MiB"),
            rows[2].clone(),
        ];
        let stopped_row = Row::status(
            Mark::Failed,
            "stopped",
            vec![(
                Tone::Plain,
                String::from("the server answered 503 to a part request"),
            )],
        );
        assert_eq!(
            stopped(rows.clone(), &error, false),
            Ending::new(marked.clone()).block(vec![stopped_row.clone()])
        );
        assert_eq!(
            stopped(rows, &error, true),
            Ending::new(marked).block(vec![stopped_row]).hint(KEY)
        );
        assert_eq!(stalled(waiting("a.dll")), waiting("a.dll"));
    }

    /// The README shows the BCPack tables imported exactly as the sheet is
    /// drawn, for a file of the tables' 77,982 bytes, which reads 76.2 KiB:
    /// 80 columns wide and without colour; a file that is not the tables is
    /// refused as the mockup has it, the title failed, and its hint says
    /// that a key closes the window when Ravana has its console to itself.
    #[test]
    fn readme_shows_get_bcpack() {
        let size = u64::try_from(TABLES_BYTES).unwrap();
        assert_eq!(size, 77_982);
        assert_eq!(panel::bytes(size), "76.2 KiB");
        let sheet = imported(
            r"D:\Files\bcpack-tables.bin",
            r"%LOCALAPPDATA%\Ravana\data",
            size,
        );
        let block = sheet.framed(81, &PLAIN).join("\n");
        let readme = include_str!("../../../README.md").replace("\r\n", "\n");
        assert!(
            readme.contains(&block),
            "README.md should show the import as drawn:\n{block}"
        );
        assert_eq!(
            sheet.lines().last().map(String::as_str),
            Some("1 file imported  the game's streamed textures need it")
        );
        let refused = refusal(r"D:\Files\x.bin", "x.bin", 4_096, false);
        assert_eq!(refused.worst(), Mark::Failed);
        assert!(refused.framed(81, &COLOURED)[1].contains("\x1b[31mget bcpack"));
        assert_eq!(square(&refused), REFUSED);
        assert_eq!(
            refusal(r"D:\Files\x.bin", "x.bin", 4_096, true)
                .lines()
                .last()
                .map(String::as_str),
            Some(format!("nothing imported  {KEY}").as_str())
        );
    }

    /// The frames dlss, fsr, d3d12 and aftermath leave are drawn as their
    /// mockups have them, every line as wide as the frame at every width;
    /// the README's dlss sample waits for one real download's sizes.
    #[test]
    fn draws_downloads() {
        let into = |name: &str| format!(r"%LOCALAPPDATA%\Ravana\data\redist\{name}");
        let nvidia = |name: &str, bytes: u64| checked(name, bytes, Check::Signed(NVIDIA));
        let streamline = streamline_source();
        assert_eq!(streamline.files.len(), 8);
        let dlss = frame(
            &streamline,
            &into(&streamline.folder),
            "67.4 MiB in 1:12",
            vec![
                nvidia("sl.interposer.dll", kib(6_120)),
                nvidia("sl.common.dll", mib(56)),
                nvidia("sl.dlss.dll", kib(7_405)),
                nvidia("sl.dlss_g.dll", mib(14)),
                nvidia("sl.reflex.dll", kib(3_890)),
                nvidia("sl.pcl.dll", kib(3_615)),
                nvidia("nvngx_dlss.dll", mib(562)),
                nvidia("nvngx_dlssg.dll", mib(22)),
            ],
            footer(8, 0, Duration::from_secs(72)),
        );
        assert_eq!(square(&dlss), DLSS);
        let amd = |name: &str, bytes: u64| checked(name, bytes, Check::Signed(AMD));
        let fidelityfx = fidelityfx_source();
        let fsr = frame(
            &fidelityfx,
            &into(&fidelityfx.folder),
            "83.3 MiB in 9.4 s",
            vec![
                amd(&fidelityfx.files[0], kib(383)),
                amd(&fidelityfx.files[1], mib(283)),
                amd(&fidelityfx.files[2], mib(550)),
            ],
            footer(3, 0, Duration::from_millis(9_400)),
        );
        assert_eq!(square(&fsr), FSR);
        let agility = agility_source();
        let d3d12 = frame(
            &agility,
            &into(&agility.folder),
            "3.0 MiB in 1.2 s",
            vec![
                checked(&agility.files[0], mib(30), Check::Hashed),
                checked(&agility.files[1], mib(49), Check::Signed(MICROSOFT)),
            ],
            footer(1, 0, Duration::from_millis(1_200)),
        );
        assert_eq!(square(&d3d12), D3D12);
        assert_eq!(
            d3d12.lines()[0],
            "RAVANA 0.4.0-beta4 · get d3d12 · Direct3D 12 Agility 1.614.1"
        );
        let crash_dumps = aftermath_source();
        let aftermath = frame(
            &crash_dumps,
            &into(&crash_dumps.folder),
            "4.8 MiB in 2.6 s",
            vec![
                checked(&crash_dumps.files[0], mib(48), Check::Hashed),
                checked(&crash_dumps.files[1], mib(88), Check::Signed(NVIDIA)),
            ],
            footer(1, 0, Duration::from_millis(2_600)),
        );
        assert_eq!(square(&aftermath), AFTERMATH);
    }

    /// The BCPack tables imported, a file refused, and the tables not here
    /// and ready without a file named, for the guard over every view.
    pub(crate) fn samples() -> Vec<Sheet> {
        vec![
            imported(
                r"D:\Files\bcpack-tables.bin",
                r"%LOCALAPPDATA%\Ravana\data",
                u64::try_from(TABLES_BYTES).unwrap(),
            ),
            refusal(r"D:\Files\x.bin", "x.bin", 4_096, true),
            where_to(r"%LOCALAPPDATA%\Ravana\data", false, true),
            where_to(r"%LOCALAPPDATA%\Ravana\data", true, true),
        ]
    }

    /// `ravana get bcpack` without a file imports nothing and says where a
    /// copy of one's own goes, as Ravana ships and downloads none: while
    /// the tables are not here its sheet is failed with both steps, its
    /// hint the key that closes the window when Ravana has its console to
    /// itself, and the command fails with the same steps in its words;
    /// once they are here the sheet reads them imported and checked.
    #[test]
    fn without_a_file_says_where_a_copy_goes() {
        let into = r"%LOCALAPPDATA%\Ravana\data";
        let missing = where_to(into, false, false);
        assert_eq!(missing.worst(), Mark::Failed);
        let lines = missing.lines();
        for said in [
            "× bcpack-tables.bin  not here: Ravana ships and downloads none",
            "· run ravana get bcpack FILE  imports a copy you have",
            r"· or put bcpack-tables.bin in %LOCALAPPDATA%\Ravana\data  your own copy",
            "nothing imported  no file named",
        ] {
            assert!(lines.contains(&String::from(said)), "{said}: {lines:#?}");
        }
        assert!(!lines.iter().any(|line| line.contains("ravana.exe")));
        assert_eq!(
            where_to(into, false, true)
                .lines()
                .last()
                .map(String::as_str),
            Some(format!("nothing imported  {KEY}").as_str())
        );
        let ready = where_to(into, true, true);
        assert_eq!(ready.worst(), Mark::Done);
        let lines = ready.lines();
        assert!(
            lines.contains(&String::from("√ bcpack-tables.bin  imported and checked")),
            "{lines:#?}"
        );
        assert_eq!(
            lines.last().map(String::as_str),
            Some("nothing imported  no file named")
        );
        let home = tempfile::tempdir().unwrap();
        let settings = config(home.path());
        let error = super::bcpack(&settings, None, true, false).unwrap_err();
        assert!(
            error.to_string().starts_with(&format!(
                "no file named: run ravana get bcpack FILE, which imports a copy you have into {}",
                crate::words::shown_path(&settings.data_dir())
            )),
            "{error}"
        );
        assert!(!settings.data_dir().exists());
    }

    /// A file named that is not the tables, of their size or not, is
    /// refused, and nothing is kept.
    #[test]
    fn refuses_a_file_that_is_not_the_tables() {
        let home = tempfile::tempdir().unwrap();
        let settings = config(home.path());
        let file = home.path().join("bcpack-tables.bin");
        for size in [4_096, TABLES_BYTES] {
            std::fs::write(&file, vec![0_u8; size]).unwrap();
            let error = super::bcpack(&settings, Some(&file), true, false).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("is not the BCPack table file Ravana knows"),
                "{error}"
            );
        }
        assert!(!crate::tables::kept(&settings).exists());
    }

    /// The D3D12 SDK version a core runtime is reads from its export: this
    /// Windows' own gives one, a file that is not an image none; the Agility
    /// runtime adds nothing where Windows' own is as new or newer, and its
    /// SDK version is its release's middle number.
    #[test]
    fn reads_the_d3d12_sdk_version() {
        use std::cmp::Ordering;
        let folder = tempfile::tempdir().unwrap();
        let other = folder.path().join("D3D12Core.dll");
        std::fs::write(&other, b"not an image").unwrap();
        assert_eq!(sdk_version(&other), None);
        assert!(windows_d3d12().is_some_and(|version| version >= 600));
        assert_eq!(windows_against_agility(Some(616)), Some(Ordering::Greater));
        assert_eq!(windows_against_agility(Some(614)), Some(Ordering::Equal));
        assert_eq!(windows_against_agility(Some(613)), None);
        assert_eq!(windows_against_agility(None), None);
        assert_eq!(
            AGILITY_VERSION.split('.').nth(1),
            Some(AGILITY_SDK.to_string().as_str())
        );
    }
}
