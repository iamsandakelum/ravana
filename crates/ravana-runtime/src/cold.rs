//! Cold mapped views leave the working set, unless `RAVANA_TRIM_VIEWS=0`:
//! a thread of its own at the lowest priority, every 60 seconds and as the
//! PC turns short of memory, takes out of the working set the pages of the
//! views the graphics driver maps of its shader cache files, `.nvph` files
//! in a `DXCache` folder under an `NVIDIA` one, 64 MiB at a time with 2 ms
//! between. Their pages are the files' own and clean, so they go to the
//! standby list, from which the driver's next read takes them back without
//! a read of the disk while the PC has the memory. Under the compatibility
//! layer, whose Linux keeps a process's pages by rules of its own, nothing
//! is done, which is said.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

/// Whether cold mapped views leave the working set: `RAVANA_TRIM_VIEWS`,
/// on unless 0.
static TRIM_VIEWS: Flag = Flag::new("RAVANA_TRIM_VIEWS", Rule::OnUnlessZero);

/// The time between passes while the PC has memory.
const EVERY: Duration = Duration::from_secs(60);

/// How often the PC's memory is looked at for its turn short.
const LOOK: Duration = Duration::from_secs(1);

/// The pause between steps of a view's leaving the working set.
const STEP_PAUSE: Duration = Duration::from_millis(2);

/// Whether `path`, a mapped file's as Windows names it, is one of the
/// graphics driver's shader cache files: an `.nvph` file in a `DXCache`
/// folder under an `NVIDIA` one, in any case.
fn driver_cache(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let shader_cache = std::path::Path::new(&lower)
        .extension()
        .is_some_and(|extension| extension == "nvph");
    shader_cache && lower.contains("\\nvidia\\dxcache\\")
}

/// The committed regions of the mapped views outside the title's
/// reservations whose file `wanted` takes, each start and bytes; each
/// view's file asked once.
fn views(wanted: impl Fn(&str) -> bool) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut asked: HashMap<usize, bool> = HashMap::new();
    ravana_sys::vm::walk(|region| {
        if !region.committed()
            || !region.mapped()
            || ravana_watch::reservations::holding(region.base, region.size).is_some()
        {
            return;
        }
        let taken = *asked.entry(region.allocation_base).or_insert_with(|| {
            ravana_sys::vm::mapped_file_path(region.allocation_base)
                .is_some_and(|path| wanted(&path))
        });
        if taken {
            found.push((region.base, region.size));
        }
    });
    found
}

/// Takes the views of the driver's shader cache files out of the working
/// set: the regions taken and their bytes.
fn trim() -> (usize, u64) {
    let found = views(driver_cache);
    let mut bytes = 0_u64;
    for &(base, size) in &found {
        if ravana_sys::vm::leave_working_set(base, size, STEP_PAUSE) {
            bytes += u64::try_from(size).unwrap_or(0);
        }
    }
    (found.len(), bytes)
}

/// Starts the thread that takes cold mapped views out of the working set,
/// unless `RAVANA_TRIM_VIEWS=0`; under the compatibility layer says that
/// it is left to Linux.
pub(crate) fn schedule() {
    if !TRIM_VIEWS.on() {
        return;
    }
    if ravana_sys::layer::layered() {
        tracing::info!(target: "host", "the driver's shader cache views are left in the working set: the compatibility layer leaves a process's pages to Linux");
        return;
    }
    let started = std::thread::Builder::new()
        .name(String::from("ravana cold views"))
        .spawn(|| {
            let _ = ravana_sys::cpu::set_current_thread_level(-2);
            let mut last: Option<Instant> = None;
            let mut was_short = false;
            loop {
                std::thread::sleep(LOOK);
                let short = ravana_graphics::resource::room::short();
                let turned = short && !was_short;
                was_short = short;
                if !turned && last.is_some_and(|last| last.elapsed() < EVERY) {
                    continue;
                }
                last = Some(Instant::now());
                let began = Instant::now();
                let (views, bytes) = trim();
                if views > 0 {
                    tracing::info!(target: "host", views, mib = bytes >> 20, ms = began.elapsed().as_millis(), short, "the driver's shader cache views left the working set");
                }
            }
        })
        .is_ok();
    if !started {
        tracing::warn!(target: "host", "no thread takes cold mapped views out of the working set");
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::ffi::OsStrExt as _;
    use std::time::Duration;

    use super::{driver_cache, views};

    /// The driver's shader cache files are known by their extension and
    /// their folders, in any case; other files are not.
    #[test]
    fn driver_cache_files_are_known() {
        assert!(driver_cache(
            r"\Device\HarddiskVolume3\Users\Someone\AppData\Local\NVIDIA\DXCache\a1b2.nvph"
        ));
        assert!(driver_cache(
            r"\Device\HarddiskVolume1\x\nvidia\dxcache\B.NVPH"
        ));
        assert!(!driver_cache(
            r"\Device\HarddiskVolume3\x\NVIDIA\DXCache\a1b2.toc"
        ));
        assert!(!driver_cache(r"\Device\HarddiskVolume3\x\pipelines\12.bin"));
        assert!(!driver_cache(r"\Device\HarddiskVolume3\x\other\a.nvph"));
    }

    /// A shader cache file of the driver's mapped and read whole is found
    /// among the views and leaves the working set once taken out, its
    /// bytes read as before after; under the compatibility layer, in the
    /// test lane on Linux, it is found and its pages stay.
    #[test]
    fn a_driver_cache_view_leaves_the_working_set() {
        let Ok(root) = tempfile::tempdir() else {
            return;
        };
        let folder = root.path().join("NVIDIA").join("DXCache");
        if std::fs::create_dir_all(&folder).is_err() {
            return;
        }
        let path = folder.join("test.nvph");
        let bytes: Vec<u8> = (0..=255_u8).cycle().take(32 << 20).collect();
        if std::fs::write(&path, &bytes).is_err() {
            return;
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let Ok(file) =
            ravana_sys::file::MappedFile::open(&wide, ravana_sys::vm::Placement::ANYWHERE)
        else {
            return;
        };
        let touched: u64 = file
            .bytes()
            .iter()
            .step_by(4096)
            .map(|&byte| u64::from(byte))
            .sum();
        assert_eq!(touched, 0);
        let base = file.bytes().as_ptr().addr();
        let found = views(driver_cache);
        assert!(found.iter().any(|&(at, _)| at == base), "{found:?}");
        let pages: Vec<usize> = (0..(32 << 20) / 4096)
            .map(|page| base + page * 4096)
            .collect();
        let resident = |pages: &[usize]| {
            ravana_sys::vm::resident(pages).map(|found| found.iter().filter(|&&held| held).count())
        };
        assert!(resident(&pages).unwrap_or(0) > pages.len() * 9 / 10);
        let left = found
            .iter()
            .filter(|&&(at, _)| at == base)
            .all(|&(at, size)| ravana_sys::vm::leave_working_set(at, size, Duration::ZERO));
        let after = resident(&pages).unwrap_or(0);
        if ravana_sys::layer::layered() {
            assert!(!left);
            assert!(after > pages.len() * 9 / 10, "{after}");
        } else {
            assert!(left);
            assert!(after < pages.len() / 100, "{after}");
        }
        assert_eq!(file.bytes()[(16 << 20) + 9], 9);
    }
}
