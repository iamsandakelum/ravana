//! Headers, sections, imports, exports and TLS of a PE32+ image.

use object::LittleEndian as LE;
use object::pe::{IMAGE_DIRECTORY_ENTRY_TLS, ImageNtHeaders64, ImageTlsDirectory64};
use object::pod;
use object::read::pe::{self, ImageNtHeaders, ImageOptionalHeader, Import, PeFile64};

use crate::{PeError, PeResult};

/// A parsed image borrowing the file's bytes.
#[derive(Debug)]
pub struct Image<'data> {
    /// The parsed file.
    file: PeFile64<'data, &'data [u8]>,
    /// The file's bytes.
    data: &'data [u8],
}

/// Header fields the loader needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Headers {
    /// RVA of the entry point, 0 for none.
    pub entry_point: u32,
    /// Preferred load address.
    pub image_base: u64,
    /// Size of the mapped image.
    pub size_of_image: u32,
    /// Stack reserve for the main thread.
    pub stack_reserve: u64,
    /// Stack commit for the main thread.
    pub stack_commit: u64,
    /// COFF characteristics.
    pub characteristics: u16,
    /// DLL characteristics.
    pub dll_characteristics: u16,
    /// Subsystem.
    pub subsystem: u16,
}

/// One section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// Section name.
    pub name: String,
    /// RVA of the first byte.
    pub virtual_address: u32,
    /// Size in memory.
    pub virtual_size: u32,
    /// Section flags.
    pub characteristics: u32,
}

/// How an import is named.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Symbol {
    /// By name.
    Name(String),
    /// By ordinal.
    Ordinal(u16),
}

/// One imported function and the IAT slot the loader fills for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSymbol {
    /// The function.
    pub symbol: Symbol,
    /// RVA of its IAT slot.
    pub iat_rva: u32,
}

/// The functions imported from one DLL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportModule {
    /// DLL name as written in the image.
    pub name: String,
    /// Imported functions in IAT order.
    pub symbols: Vec<ImportSymbol>,
}

/// Where an export points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportTarget {
    /// Code or data in this image.
    Rva(u32),
    /// Another DLL's export, as `dll.name` or `dll.#ordinal`.
    Forward(String),
}

/// One exported symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    /// Export name, if any.
    pub name: Option<String>,
    /// Export ordinal.
    pub ordinal: u16,
    /// Where it points.
    pub target: ExportTarget,
}

/// The static TLS directory, with virtual addresses as written in the image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tls {
    /// First byte of the TLS template.
    pub raw_data_start: u64,
    /// One past the last byte of the TLS template.
    pub raw_data_end: u64,
    /// Address of the image's `_tls_index` variable.
    pub index_address: u64,
    /// Bytes zero-filled after the template.
    pub zero_fill: u32,
    /// TLS callbacks in order.
    pub callbacks: Vec<u64>,
}

impl<'data> Image<'data> {
    /// Parses `data` as a PE32+ image.
    ///
    /// # Errors
    ///
    /// Returns [`PeError::Malformed`] when the headers are invalid or the
    /// image is not 64-bit.
    pub fn parse(data: &'data [u8]) -> PeResult<Self> {
        Ok(Self {
            file: PeFile64::parse(data)?,
            data,
        })
    }

    /// Header fields the loader needs.
    pub fn headers(&self) -> Headers {
        let nt = self.file.nt_headers();
        let optional = nt.optional_header();
        Headers {
            entry_point: optional.address_of_entry_point(),
            image_base: optional.image_base(),
            size_of_image: optional.size_of_image(),
            stack_reserve: optional.size_of_stack_reserve(),
            stack_commit: optional.size_of_stack_commit(),
            characteristics: nt.file_header().characteristics.get(LE).0,
            dll_characteristics: optional.dll_characteristics().0,
            subsystem: optional.subsystem().0,
        }
    }

    /// Every section.
    pub fn sections(&self) -> Vec<Section> {
        self.file
            .section_table()
            .iter()
            .map(|section| Section {
                name: String::from_utf8_lossy(section.raw_name()).into_owned(),
                virtual_address: section.virtual_address.get(LE),
                virtual_size: section.virtual_size.get(LE),
                characteristics: section.characteristics.get(LE).0,
            })
            .collect()
    }

    /// Every imported DLL and function, in import directory order.
    ///
    /// # Errors
    ///
    /// Returns [`PeError::Malformed`] when the import directory is invalid.
    pub fn imports(&self) -> PeResult<Vec<ImportModule>> {
        let Some(table) = self.file.import_table()? else {
            return Ok(Vec::new());
        };
        let mut modules = Vec::new();
        let mut descriptors = table.descriptors()?;
        while let Some(descriptor) = descriptors.next()? {
            let name = String::from_utf8_lossy(table.name(descriptor.name.get(LE))?).into_owned();
            let iat = descriptor.first_thunk.get(LE);
            let lookup = match descriptor.original_first_thunk.get(LE) {
                0 => iat,
                rva => rva,
            };
            let mut thunks = table.thunks(lookup)?;
            let mut symbols = Vec::new();
            let mut slot = iat;
            while let Some(thunk) = thunks.next::<ImageNtHeaders64>()? {
                let symbol = match table.import::<ImageNtHeaders64>(thunk)? {
                    Import::Ordinal(ordinal) => Symbol::Ordinal(ordinal),
                    Import::Name(_, name) => {
                        Symbol::Name(String::from_utf8_lossy(name).into_owned())
                    }
                };
                symbols.push(ImportSymbol {
                    symbol,
                    iat_rva: slot,
                });
                slot = slot
                    .checked_add(8)
                    .ok_or_else(|| malformed("IAT past 4 GiB"))?;
            }
            modules.push(ImportModule { name, symbols });
        }
        Ok(modules)
    }

    /// Every exported symbol.
    ///
    /// # Errors
    ///
    /// Returns [`PeError::Malformed`] when the export directory is invalid.
    pub fn exports(&self) -> PeResult<Vec<Export>> {
        let Some(table) = self.file.export_table()? else {
            return Ok(Vec::new());
        };
        Ok(table
            .exports()?
            .into_iter()
            .map(|export| Export {
                name: export
                    .name
                    .map(|name| String::from_utf8_lossy(name).into_owned()),
                ordinal: export.ordinal.0,
                target: match export.target {
                    pe::ExportTarget::Address(rva) => ExportTarget::Rva(rva),
                    pe::ExportTarget::ForwardByName(dll, name) => ExportTarget::Forward(format!(
                        "{}.{}",
                        String::from_utf8_lossy(dll),
                        String::from_utf8_lossy(name)
                    )),
                    pe::ExportTarget::ForwardByOrdinal(dll, ordinal) => ExportTarget::Forward(
                        format!("{}.#{}", String::from_utf8_lossy(dll), ordinal.0),
                    ),
                },
            })
            .collect())
    }

    /// The static TLS directory, if the image has one.
    ///
    /// # Errors
    ///
    /// Returns [`PeError::Malformed`] when the directory or its callback
    /// array lies outside the image.
    pub fn tls(&self) -> PeResult<Option<Tls>> {
        let Some(directory) = self.file.data_directories().get(IMAGE_DIRECTORY_ENTRY_TLS) else {
            return Ok(None);
        };
        let rva = directory.virtual_address.get(LE);
        if rva == 0 {
            return Ok(None);
        }
        let bytes = self
            .bytes_at(rva)
            .ok_or_else(|| malformed("TLS directory outside the image"))?;
        let (tls, _) = pod::from_bytes::<ImageTlsDirectory64>(bytes)
            .map_err(|()| malformed("TLS directory is truncated"))?;
        Ok(Some(Tls {
            raw_data_start: tls.start_address_of_raw_data.get(LE),
            raw_data_end: tls.end_address_of_raw_data.get(LE),
            index_address: tls.address_of_index.get(LE),
            zero_fill: tls.size_of_zero_fill.get(LE),
            callbacks: self.callbacks(tls.address_of_call_backs.get(LE))?,
        }))
    }

    /// The bytes from `rva` to the end of its section's file data.
    pub fn bytes_at(&self, rva: u32) -> Option<&'data [u8]> {
        self.file.section_table().pe_data_at(self.data, rva)
    }

    /// The zero-terminated array of TLS callback addresses at `address`.
    ///
    /// # Errors
    ///
    /// Returns [`PeError::Malformed`] when the array lies outside the image.
    fn callbacks(&self, address: u64) -> PeResult<Vec<u64>> {
        if address == 0 {
            return Ok(Vec::new());
        }
        let rva = address
            .checked_sub(self.headers().image_base)
            .and_then(|offset| u32::try_from(offset).ok())
            .ok_or_else(|| malformed("TLS callbacks outside the image"))?;
        let bytes = self
            .bytes_at(rva)
            .ok_or_else(|| malformed("TLS callbacks outside the image"))?;
        let (entries, _) = bytes.as_chunks::<8>();
        Ok(entries
            .iter()
            .map(|entry| u64::from_le_bytes(*entry))
            .take_while(|&callback| callback != 0)
            .collect())
    }
}

/// A [`PeError::Malformed`] with `message`.
fn malformed(message: &str) -> PeError {
    PeError::Malformed(message.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{Image, Symbol};

    /// The test executable itself parses, imports from kernel32 and has
    /// sections and a non-zero image size.
    #[test]
    fn parses_this_executable() {
        let data = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let image = Image::parse(&data).unwrap();
        assert!(image.headers().size_of_image > 0);
        assert!(
            image
                .sections()
                .iter()
                .any(|section| section.name == ".text")
        );
        let imports = image.imports().unwrap();
        let kernel32 = imports
            .iter()
            .find(|module| module.name.eq_ignore_ascii_case("kernel32.dll"))
            .unwrap();
        assert!(kernel32.symbols.iter().any(|import| import.iat_rva > 0
            && matches!(&import.symbol, Symbol::Name(name) if !name.is_empty())));
    }

    /// Random bytes are refused.
    #[test]
    fn refuses_garbage() {
        assert!(Image::parse(&[0x4D, 0x5A, 0, 0, 1, 2, 3]).is_err());
    }
}
