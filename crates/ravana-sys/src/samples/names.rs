//! Names of functions, read from modules' debug information through the
//! debug help library, `dbghelp.dll`, loaded from System32 the first time
//! a session opens, so a process that names nothing never loads it. A
//! session reads only the modules loaded into it, from their files on
//! disk; a module's PDB is looked for in the folders the session was given
//! and taken only where it matches the module, never from a symbol server
//! or `_NT_SYMBOL_PATH`. The library serves one caller at a time, so every
//! call into it holds one lock.
//!
//! [`Namer`] names the functions a profile meets: those of the image it
//! profiles by that image's PDB, where one is found; those of the native
//! layer, the base and kernel libraries and the window system by their
//! exports, where the function starts at one; every other one, and every
//! one nothing names, by its module and its offset there.
//!
//! A session opened for lines, [`Names::open_for_lines`], also tells the
//! functions inlined at an address and the files and lines of each,
//! [`Names::frames`]; a PDB loaded alone, as an image, names its module's
//! offsets with no image at hand.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ops::Range;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use windows::Win32::System::Diagnostics::Debug::{
    IMAGEHLP_LINEW64, IMAGEHLP_MODULEW64, SYMOPT_AUTO_PUBLICS, SYMOPT_DISABLE_SYMSRV_AUTODETECT,
    SYMOPT_FAIL_CRITICAL_ERRORS, SYMOPT_IGNORE_NT_SYMPATH, SYMOPT_LOAD_LINES, SYMOPT_NO_PROMPTS,
    SYMOPT_UNDNAME, SymExport, SymPdb,
};

use crate::{library, process};

/// The bytes of room for a name.
const NAME_ROOM: usize = 1024;

/// The size of the fixed part of the library's symbol record.
const SYMBOL_BYTES: u32 = 88;

/// The library's options: names undecorated, no dialog or error box, no
/// symbol path from the environment and no symbol server looked for.
const OPTIONS: u32 = SYMOPT_UNDNAME
    | SYMOPT_FAIL_CRITICAL_ERRORS
    | SYMOPT_NO_PROMPTS
    | SYMOPT_IGNORE_NT_SYMPATH
    | SYMOPT_DISABLE_SYMSRV_AUTODETECT
    | SYMOPT_AUTO_PUBLICS;

/// The system's modules whose exports name their functions.
const SYSTEM: [&str; 4] = ["ntdll.dll", "kernelbase.dll", "kernel32.dll", "win32u.dll"];

/// A function's symbol as the library gives it, with room for its name.
#[repr(C)]
struct Symbol {
    /// The size of the fixed part.
    size_of_struct: u32,
    /// Unused here.
    type_index: u32,
    /// Unused here.
    reserved: [u64; 2],
    /// Unused here.
    index: u32,
    /// Unused here.
    size: u32,
    /// Unused here.
    mod_base: u64,
    /// Unused here.
    flags: u32,
    /// Unused here.
    value: u64,
    /// The function's first address.
    address: u64,
    /// Unused here.
    register: u32,
    /// Unused here.
    scope: u32,
    /// Unused here.
    tag: u32,
    /// The name's length.
    name_len: u32,
    /// The room for the name.
    max_name_len: u32,
    /// The name.
    name: [u8; NAME_ROOM],
}

/// `SymSetOptions`.
type SetOptions = unsafe extern "system" fn(u32) -> u32;

/// `SymInitializeW`.
type Initialize = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32;

/// `SymLoadModuleExW`.
type LoadModule = unsafe extern "system" fn(
    *mut c_void,
    *mut c_void,
    *const u16,
    *const u16,
    u64,
    u32,
    *const c_void,
    u32,
) -> u64;

/// `SymGetModuleInfoW64`.
type ModuleInfo = unsafe extern "system" fn(*mut c_void, u64, *mut IMAGEHLP_MODULEW64) -> i32;

/// `SymFromAddr`.
type FromAddress = unsafe extern "system" fn(*mut c_void, u64, *mut u64, *mut Symbol) -> i32;

/// `SymCleanup`.
type Cleanup = unsafe extern "system" fn(*mut c_void) -> i32;

/// `SymAddrIncludeInlineTrace`.
type InlineCount = unsafe extern "system" fn(*mut c_void, u64) -> u32;

/// `SymQueryInlineTrace`.
type InlineQuery =
    unsafe extern "system" fn(*mut c_void, u64, u32, u64, u64, *mut u32, *mut u32) -> i32;

/// `SymFromInlineContext`.
type FromInline = unsafe extern "system" fn(*mut c_void, u64, u32, *mut u64, *mut Symbol) -> i32;

/// `SymGetLineFromInlineContextW`.
type LineFromInline =
    unsafe extern "system" fn(*mut c_void, u64, u32, u64, *mut u32, *mut IMAGEHLP_LINEW64) -> i32;

/// The library's functions for inlined functions and lines, found
/// together or not at all.
#[derive(Debug, Clone, Copy)]
struct Inline {
    /// `SymAddrIncludeInlineTrace`.
    count: InlineCount,
    /// `SymQueryInlineTrace`.
    query: InlineQuery,
    /// `SymFromInlineContext`.
    from: FromInline,
    /// `SymGetLineFromInlineContextW`.
    line: LineFromInline,
}

/// The library's functions this module calls.
#[derive(Debug, Clone, Copy)]
struct Library {
    /// `SymSetOptions`.
    set_options: SetOptions,
    /// `SymInitializeW`.
    initialize: Initialize,
    /// `SymLoadModuleExW`.
    load_module: LoadModule,
    /// `SymGetModuleInfoW64`.
    module_info: ModuleInfo,
    /// `SymFromAddr`.
    from_address: FromAddress,
    /// `SymCleanup`.
    cleanup: Cleanup,
    /// Those for inlined functions and lines; none where one is missing.
    inline: Option<Inline>,
}

/// The library, loaded from System32 the first time it is asked for; none
/// where it cannot be.
fn library() -> Option<&'static Library> {
    static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
    LIBRARY.get_or_init(load).as_ref()
}

/// Loads the library and finds its functions; none where one is missing.
fn load() -> Option<Library> {
    let module = library::load_system32("dbghelp.dll")?;
    let find = |name: &str| library::procedure(module, name);
    let set_options = find("SymSetOptions")?;
    let initialize = find("SymInitializeW")?;
    let load_module = find("SymLoadModuleExW")?;
    let module_info = find("SymGetModuleInfoW64")?;
    let from_address = find("SymFromAddr")?;
    let cleanup = find("SymCleanup")?;
    Some(Library {
        set_options: unsafe { std::mem::transmute::<usize, SetOptions>(set_options) },
        initialize: unsafe { std::mem::transmute::<usize, Initialize>(initialize) },
        load_module: unsafe { std::mem::transmute::<usize, LoadModule>(load_module) },
        module_info: unsafe { std::mem::transmute::<usize, ModuleInfo>(module_info) },
        from_address: unsafe { std::mem::transmute::<usize, FromAddress>(from_address) },
        cleanup: unsafe { std::mem::transmute::<usize, Cleanup>(cleanup) },
        inline: inline(&find),
    })
}

/// The functions for inlined functions and lines, `find` finding each by
/// name; none where one is missing.
fn inline(find: &dyn Fn(&str) -> Option<usize>) -> Option<Inline> {
    let count = find("SymAddrIncludeInlineTrace")?;
    let query = find("SymQueryInlineTrace")?;
    let from = find("SymFromInlineContext")?;
    let line = find("SymGetLineFromInlineContextW")?;
    Some(Inline {
        count: unsafe { std::mem::transmute::<usize, InlineCount>(count) },
        query: unsafe { std::mem::transmute::<usize, InlineQuery>(query) },
        from: unsafe { std::mem::transmute::<usize, FromInline>(from) },
        line: unsafe { std::mem::transmute::<usize, LineFromInline>(line) },
    })
}

/// The turn of calling into the library, which serves one caller at a
/// time.
fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `text` in UTF-16 with its NUL.
fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// The text of the UTF-16 `words` up to their NUL.
fn narrow(words: &[u16]) -> String {
    let end = words
        .iter()
        .position(|&word| word == 0)
        .unwrap_or(words.len());
    String::from_utf16_lossy(&words[..end])
}

/// What a module's names come from once loaded into a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Its PDB, at the path given.
    Pdb(PathBuf),
    /// Its exports alone.
    Exports,
    /// Nothing: the library could not load it.
    Nothing,
}

/// A function named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// Its name.
    pub name: String,
    /// Its first address.
    pub start: u64,
}

/// A function at an address, inlined there or holding it, with where in
/// the source the address lies within it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Its name.
    pub name: String,
    /// The source file, where the debug information gives one.
    pub file: Option<String>,
    /// The line in it; 0 with no file.
    pub line: u32,
    /// Whether it was inlined at the address rather than holding it.
    pub inlined: bool,
}

/// A session of the library: the modules loaded into it and where their
/// PDBs are looked for.
pub struct Names {
    /// The library.
    library: &'static Library,
    /// The value naming the session to the library, unique in the process
    /// and no handle of anything.
    session: *mut c_void,
    /// The room a symbol is read into.
    symbol: Box<Symbol>,
}

unsafe impl Send for Names {}

impl std::fmt::Debug for Names {
    /// The session's value.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Names")
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl Names {
    /// A session whose modules' PDBs are looked for in `folders`; none
    /// where the library cannot be loaded or refuses.
    pub fn open(folders: &[PathBuf]) -> Option<Self> {
        Self::open_with(folders, OPTIONS)
    }

    /// A session as [`Names::open`] makes, whose modules load their lines
    /// too, for [`Names::frames`].
    pub fn open_for_lines(folders: &[PathBuf]) -> Option<Self> {
        Self::open_with(folders, OPTIONS | SYMOPT_LOAD_LINES)
    }

    /// A session as [`Names::open`] makes, the library given `options`.
    fn open_with(folders: &[PathBuf], options: u32) -> Option<Self> {
        static SESSIONS: AtomicUsize = AtomicUsize::new(0x5256_0000);
        let library = library()?;
        let session =
            std::ptr::without_provenance_mut::<c_void>(SESSIONS.fetch_add(16, Ordering::Relaxed));
        let joined = std::env::join_paths(folders).unwrap_or_default();
        let search = wide(&joined);
        let _turn = turn();
        unsafe { (library.set_options)(options) };
        if unsafe { (library.initialize)(session, search.as_ptr(), 0) } == 0 {
            return None;
        }
        Some(Self {
            library,
            session,
            symbol: Box::new(Symbol {
                size_of_struct: SYMBOL_BYTES,
                type_index: 0,
                reserved: [0; 2],
                index: 0,
                size: 0,
                mod_base: 0,
                flags: 0,
                value: 0,
                address: 0,
                register: 0,
                scope: 0,
                tag: 0,
                name_len: 0,
                max_name_len: 0,
                name: [0; NAME_ROOM],
            }),
        })
    }

    /// Loads the module whose image file is `image`, taken to lie at
    /// `base` for `size` bytes; what its names come from.
    pub fn load(&mut self, image: &Path, base: u64, size: u32) -> Source {
        let file = wide(image.as_os_str());
        let null = std::ptr::null_mut();
        let _turn = turn();
        let loaded = unsafe {
            (self.library.load_module)(
                self.session,
                null,
                file.as_ptr(),
                std::ptr::null(),
                base,
                size,
                std::ptr::null(),
                0,
            )
        };
        if loaded == 0 {
            return Source::Nothing;
        }
        let mut module = IMAGEHLP_MODULEW64 {
            SizeOfStruct: u32::try_from(size_of::<IMAGEHLP_MODULEW64>()).unwrap_or(0),
            ..IMAGEHLP_MODULEW64::default()
        };
        if unsafe { (self.library.module_info)(self.session, loaded, &raw mut module) } == 0 {
            return Source::Nothing;
        }
        match module.SymType {
            kind if kind == SymPdb => Source::Pdb(PathBuf::from(narrow(&module.LoadedPdbName))),
            kind if kind == SymExport => Source::Exports,
            _ => Source::Nothing,
        }
    }

    /// The function holding `address` in a module loaded; none where no
    /// symbol does.
    pub fn function(&mut self, address: u64) -> Option<Function> {
        self.symbol.size_of_struct = SYMBOL_BYTES;
        self.symbol.max_name_len = u32::try_from(NAME_ROOM - 1).unwrap_or(0);
        let mut displacement = 0_u64;
        let _turn = turn();
        let found = unsafe {
            (self.library.from_address)(
                self.session,
                address,
                &raw mut displacement,
                &raw mut *self.symbol,
            )
        } != 0;
        if !found {
            return None;
        }
        Some(Function {
            name: self.symbol_name(),
            start: self.symbol.address,
        })
    }

    /// The name of the symbol last read.
    fn symbol_name(&self) -> String {
        let length = usize::try_from(self.symbol.name_len)
            .unwrap_or(0)
            .min(NAME_ROOM);
        String::from_utf8_lossy(&self.symbol.name[..length]).into_owned()
    }

    /// The functions at `address` in a module loaded, innermost first:
    /// those inlined there, then the one holding it, each with its file
    /// and line where the module's lines were loaded,
    /// [`Names::open_for_lines`]. The holding function alone, with no file,
    /// where the library cannot tell inlined functions; none where no
    /// symbol holds the address.
    pub fn frames(&mut self, address: u64) -> Vec<Frame> {
        let Some(inline) = self.library.inline else {
            return self
                .function(address)
                .map(|function| Frame {
                    name: function.name,
                    file: None,
                    line: 0,
                    inlined: false,
                })
                .into_iter()
                .collect();
        };
        let _turn = turn();
        let count = unsafe { (inline.count)(self.session, address) };
        let mut context = 0_u32;
        let mut index = 0_u32;
        let queried = count > 0
            && unsafe {
                (inline.query)(
                    self.session,
                    address,
                    0,
                    address,
                    address,
                    &raw mut context,
                    &raw mut index,
                )
            } != 0;
        let (first, inlined) = if queried { (context, count) } else { (0, 0) };
        (0..=inlined)
            .filter_map(|step| {
                self.frame_in(inline, address, first.saturating_add(step))
                    .map(|frame| Frame {
                        inlined: step < inlined,
                        ..frame
                    })
            })
            .collect()
    }

    /// The function of inline context `context` at `address`, with its
    /// file and line where known; none where no symbol is found. Called
    /// with the library's turn held.
    fn frame_in(&mut self, inline: Inline, address: u64, context: u32) -> Option<Frame> {
        self.symbol.size_of_struct = SYMBOL_BYTES;
        self.symbol.max_name_len = u32::try_from(NAME_ROOM - 1).unwrap_or(0);
        let mut displacement = 0_u64;
        let found = unsafe {
            (inline.from)(
                self.session,
                address,
                context,
                &raw mut displacement,
                &raw mut *self.symbol,
            )
        } != 0;
        if !found {
            return None;
        }
        let mut line = IMAGEHLP_LINEW64 {
            SizeOfStruct: u32::try_from(size_of::<IMAGEHLP_LINEW64>()).unwrap_or(0),
            ..IMAGEHLP_LINEW64::default()
        };
        let mut within = 0_u32;
        let lined = unsafe {
            (inline.line)(
                self.session,
                address,
                context,
                0,
                &raw mut within,
                &raw mut line,
            )
        } != 0;
        let file = (lined && !line.FileName.is_null())
            .then(|| unsafe { line.FileName.to_string() }.ok())
            .flatten();
        Some(Frame {
            name: self.symbol_name(),
            line: if file.is_some() { line.LineNumber } else { 0 },
            file,
            inlined: false,
        })
    }
}

impl Drop for Names {
    /// Ends the session.
    fn drop(&mut self) {
        let _turn = turn();
        unsafe { (self.library.cleanup)(self.session) };
    }
}

/// A module's image as loaded: where it lies and the file it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Its first address.
    pub base: u64,
    /// The address past its last.
    pub end: u64,
    /// Its file.
    pub path: PathBuf,
}

impl Image {
    /// The image of the module loaded at `base`; none where Windows does
    /// not say.
    pub fn at(base: usize) -> Option<Self> {
        let (start, end) = library::image_span(base)?;
        Some(Self {
            base: u64::try_from(start).ok()?,
            end: u64::try_from(end).ok()?,
            path: PathBuf::from(library::file_name(base)?),
        })
    }

    /// The image of the module holding `address`; none where no module
    /// does.
    pub fn holding(address: usize) -> Option<Self> {
        let (_, base) = process::module_at(address)?;
        Self::at(base)
    }

    /// Its file's name.
    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    }

    /// Its bytes, as the library takes them.
    fn size(&self) -> u32 {
        u32::try_from(self.end.saturating_sub(self.base)).unwrap_or(u32::MAX)
    }
}

/// A function as a profile names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// Its name: the debug information's or the export's, else its module
    /// and offset there, `module+0x1a2b`, else its address.
    pub name: String,
    /// Its module's file name, `?` where none holds it.
    pub module: String,
    /// Its offset in its module.
    pub offset: u64,
    /// Whether the debug information or an export named it.
    pub known: bool,
}

/// A module a namer has met.
#[derive(Debug, Clone)]
struct Met {
    /// Where it lies.
    span: Range<u64>,
    /// Its file's name.
    name: String,
    /// Whether its exports name its functions.
    exports: bool,
}

/// Names the functions a profile meets, each once.
#[derive(Debug)]
pub struct Namer {
    /// The library's session, where it opened.
    names: Option<Names>,
    /// The image profiled.
    own: Met,
    /// What the image's names come from.
    source: Source,
    /// The other modules met so far, the system's among them.
    modules: Vec<Met>,
    /// The names given, by address.
    given: HashMap<u64, Named>,
}

impl Namer {
    /// A namer of the functions met in a profile of `own`, whose PDB is
    /// looked for in `folders`, the system's modules named by their
    /// exports.
    pub fn new(own: &Image, folders: &[PathBuf]) -> Self {
        let mut names = Names::open(folders);
        let source = names.as_mut().map_or(Source::Nothing, |names| {
            names.load(&own.path, own.base, own.size())
        });
        let mut modules = Vec::new();
        for name in SYSTEM {
            let Some(image) = library::loaded(name).and_then(Image::at) else {
                continue;
            };
            let exports = names.as_mut().is_some_and(|names| {
                names.load(&image.path, image.base, image.size()) != Source::Nothing
            });
            modules.push(Met {
                span: image.base..image.end,
                name: image.file_name(),
                exports,
            });
        }
        Self {
            names,
            own: Met {
                span: own.base..own.end,
                name: own.file_name(),
                exports: false,
            },
            source,
            modules,
            given: HashMap::new(),
        }
    }

    /// What the profiled image's names come from.
    pub fn source(&self) -> &Source {
        &self.source
    }

    /// The function at `address` named: a function's first address, or
    /// where a thread stood in a leaf with no unwind entry.
    pub fn named(&mut self, address: u64) -> Named {
        if let Some(named) = self.given.get(&address) {
            return named.clone();
        }
        let named = self.name(address);
        self.given.insert(address, named.clone());
        named
    }

    /// [`Self::named`] itself, for an address not named yet.
    fn name(&mut self, address: u64) -> Named {
        if self.own.span.contains(&address) {
            let offset = address - self.own.span.start;
            let pdb = matches!(self.source, Source::Pdb(_));
            let function = self
                .names
                .as_mut()
                .filter(|_| pdb)
                .and_then(|names| names.function(address));
            return match function {
                Some(function) => Named {
                    name: function.name,
                    module: self.own.name.clone(),
                    offset,
                    known: true,
                },
                None => by_offset(&self.own.name, offset),
            };
        }
        let Some(module) = self.module_of(address) else {
            return Named {
                name: format!("{address:#x}"),
                module: String::from("?"),
                offset: address,
                known: false,
            };
        };
        let offset = address - module.span.start;
        let export = self
            .names
            .as_mut()
            .filter(|_| module.exports)
            .and_then(|names| names.function(address))
            .filter(|function| function.start == address);
        match export {
            Some(function) => Named {
                name: format!("{}!{}", module.name, function.name),
                module: module.name,
                offset,
                known: true,
            },
            None => by_offset(&module.name, offset),
        }
    }

    /// The module holding `address`, met before or found now; none where
    /// no module holds it.
    fn module_of(&mut self, address: u64) -> Option<Met> {
        if let Some(module) = self
            .modules
            .iter()
            .find(|module| module.span.contains(&address))
        {
            return Some(module.clone());
        }
        let image = Image::holding(usize::try_from(address).ok()?)?;
        let module = Met {
            span: image.base..image.end,
            name: image.file_name(),
            exports: false,
        };
        self.modules.push(module.clone());
        Some(module)
    }
}

/// A function of `module` nothing names, by its `offset` there.
fn by_offset(module: &str, offset: u64) -> Named {
    Named {
        name: format!("{module}+{offset:#x}"),
        module: module.to_owned(),
        offset,
        known: false,
    }
}
