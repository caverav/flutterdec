use anyhow::{anyhow, Context, Result};
use goblin::elf::header::{machine_to_str, EM_AARCH64};
use goblin::elf::Elf;
use regex::bytes::Regex;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use zip::result::ZipError;
use zip::ZipArchive;

pub mod dart_profile;
pub mod identity;
pub mod layout;
pub mod registry;

use dart_profile::ResolvedDartProfile;
use identity::{SnapshotIdentity, SnapshotKind, SnapshotLayout, TargetArch};

#[derive(Debug, Clone)]
pub struct SnapshotBundle {
    pub input_path: PathBuf,
    /// Display path of the shared object the snapshot was read from. For an APK
    /// this is the member name, which is not a path any tool can open.
    pub libapp_path: PathBuf,
    /// The member of `input_path` the shared object came from, when it came from
    /// inside a container rather than from the filesystem.
    ///
    /// `libapp_path` alone cannot express the difference, and the difference is
    /// load bearing: an external backend given `lib/arm64-v8a/libapp.so` opens a
    /// path relative to wherever it happens to be running.
    pub libapp_entry: Option<String>,
    pub arch: String,
    pub snapshot_hash: String,
    /// `vm_data` and `vm_instr` are empty for [`SnapshotLayout::Unified`], whose
    /// single image is in the isolate fields.
    pub vm_data: Vec<u8>,
    pub isolate_data: Vec<u8>,
    pub vm_instr: Vec<u8>,
    pub isolate_instr: Vec<u8>,
    pub vm_instr_va: u64,
    pub isolate_instr_va: u64,
    /// GNU build id of the shared object. Symbol files are matched against it.
    pub build_id: Option<String>,
    /// Dart version and layout profile for `snapshot_hash`, when the hash is known.
    pub dart_profile: Option<ResolvedDartProfile>,
    /// The snapshot's features string, when the header parsed.
    ///
    /// `WriteVersionAndFeatures` (`runtime/vm/app_snapshot.cc`) writes the
    /// 32-character snapshot hash then this string, NUL-terminated, at
    /// `kSnapshotHeaderSize`. It records the build flags the snapshot was
    /// produced with.
    pub snapshot_features: Option<String>,
    /// Whether the snapshot was built with compressed pointers, read from the
    /// features string rather than inferred.
    ///
    /// `Dart::FeaturesString` (`runtime/vm/dart.cc`) appends exactly
    /// `compressed-pointers` or `no-compressed-pointers`, so this is a fact
    /// about the binary. It decides the word size of a reference field, and the
    /// value of `kSmiBits`, and therefore which offset table applies. `None`
    /// means the header did not parse and nothing may be assumed.
    pub compressed_pointers: Option<bool>,
    /// The authoritative typed identity. `arch`, `snapshot_hash`,
    /// `snapshot_features`, and `compressed_pointers` above are flattened views
    /// of this value, populated from it so the two cannot disagree.
    /// Compatibility decisions must read this field: it is the only one that
    /// carries how well each fact is known.
    pub identity: SnapshotIdentity,
}

#[derive(Debug, Clone)]
struct SymbolSpan {
    va: u64,
    file_offset: usize,
    size: usize,
}

pub struct ApkSession {
    path: PathBuf,
    entry_names: Vec<String>,
    entry_index: HashMap<String, usize>,
    zip: RefCell<ZipArchive<fs::File>>,
    entry_cache: RefCell<HashMap<String, Vec<u8>>>,
}

impl ApkSession {
    pub fn open(path: &Path) -> Result<Self> {
        let mut zip = open_apk_zip(path)?;
        let mut entry_names = Vec::with_capacity(zip.len());
        let mut entry_index = HashMap::with_capacity(zip.len());
        for idx in 0..zip.len() {
            let entry = zip.by_index(idx).map_err(|err| apk_error(path, err))?;
            // zip 9 made `name()` fallible: it decodes the raw name bytes on demand
            // (UTF-8 first, then CP437) and returns `Cow<str>` instead of a `&str`.
            let name = entry
                .name()
                .map_err(|err| apk_error(path, err))?
                .to_string();
            entry_index.entry(name.clone()).or_insert(idx);
            entry_names.push(name);
        }
        Ok(Self {
            path: path.to_path_buf(),
            entry_names,
            entry_index,
            zip: RefCell::new(zip),
            entry_cache: RefCell::new(HashMap::new()),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn entry_names(&self) -> &[String] {
        &self.entry_names
    }

    pub fn read_entry(&self, entry_name: &str) -> Result<Vec<u8>> {
        if let Some(bytes) = self.entry_cache.borrow().get(entry_name) {
            return Ok(bytes.clone());
        }

        let index =
            self.entry_index.get(entry_name).copied().ok_or_else(|| {
                anyhow!("entry {} not found in {}", entry_name, self.path.display())
            })?;
        let mut out = Vec::new();
        {
            let mut zip = self.zip.borrow_mut();
            zip.by_index(index)
                .and_then(|mut entry| Ok(entry.read_to_end(&mut out)?))
                .map_err(|err| apk_error(&self.path, err))
                .with_context(|| format!("read apk entry {entry_name}"))?;
        }
        self.entry_cache
            .borrow_mut()
            .insert(entry_name.to_string(), out.clone());
        Ok(out)
    }
}

/// Lowercase hex rendering of a byte string, used for every digest this workspace
/// prints.
///
/// `digest` 0.11 returns `hybrid_array::Array`, which no longer implements
/// `LowerHex`, so `format!("{:x}", hasher.finalize())` is gone. This lives in the
/// bottom crate so adapter, core, and cli share one digest encoding instead of
/// each growing a copy.
pub fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn find_libapp_in_apk_session(apk: &ApkSession) -> Result<(PathBuf, Vec<u8>)> {
    let preferred = ["lib/arm64-v8a/libapp.so", "base/lib/arm64-v8a/libapp.so"];

    for want in preferred {
        if apk.entry_index.contains_key(want) {
            let out = apk.read_entry(want)?;
            return Ok((PathBuf::from(want), out));
        }
    }

    for name in apk.entry_names() {
        if name.ends_with("/libapp.so") || name == "libapp.so" {
            let out = apk.read_entry(name)?;
            return Ok((PathBuf::from(name), out));
        }
    }

    Err(InputUnusable::new(apk.path.display(), InputProblem::NoLibapp).into())
}

/// A file the operator named on the command line could not be read.
///
/// Typed so the CLI can report a wrong path under its own error category.
#[derive(Debug)]
pub struct InputUnreadable {
    role: &'static str,
    path: PathBuf,
    source: std::io::Error,
}

impl std::fmt::Display for InputUnreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "read {}: {}", self.role, self.path.display())
    }
}

impl std::error::Error for InputUnreadable {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// Read a file the operator named; `role` says which one it was in the error.
pub fn read_input(role: &'static str, path: &Path) -> Result<Vec<u8>, InputUnreadable> {
    fs::read(path).map_err(|source| InputUnreadable {
        role,
        path: path.to_path_buf(),
        source,
    })
}

/// A file that was read and holds nothing this tool can analyze.
#[derive(Debug)]
pub struct InputUnusable {
    input: String,
    pub problem: InputProblem,
}

#[derive(Debug)]
pub enum InputProblem {
    Malformed {
        format: &'static str,
        detail: String,
    },
    NoLibapp,
    UnsupportedArch(u16),
    NoSnapshot(String),
}

impl InputUnusable {
    fn new(input: impl std::fmt::Display, problem: InputProblem) -> Self {
        Self {
            input: input.to_string(),
            problem,
        }
    }
}

impl std::fmt::Display for InputUnusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: ", self.input)?;
        match &self.problem {
            InputProblem::Malformed { format, detail } => {
                write!(f, "not a valid {format} file: {detail}")
            }
            InputProblem::NoLibapp => f.write_str(
                "no libapp.so: this is a debug build, one part of a split APK, or not a Flutter app",
            ),
            InputProblem::UnsupportedArch(machine) => write!(
                f,
                "built for {}; only Android ARM64 is supported",
                machine_to_str(*machine)
            ),
            InputProblem::NoSnapshot(detail) => {
                write!(f, "no Dart AOT snapshot that can be read: {detail}")
            }
        }
    }
}

impl std::error::Error for InputUnusable {}

/// Parse an ELF the operator named; `input` says which one it was in the error.
pub fn parse_elf(input: impl std::fmt::Display, bytes: &[u8]) -> Result<Elf<'_>, InputUnusable> {
    Elf::parse(bytes).map_err(|err| {
        InputUnusable::new(
            input,
            InputProblem::Malformed {
                format: "ELF",
                detail: err.to_string(),
            },
        )
    })
}

pub fn require_arm64(input: impl std::fmt::Display, elf: &Elf<'_>) -> Result<(), InputUnusable> {
    match elf.header.e_machine {
        EM_AARCH64 => Ok(()),
        other => Err(InputUnusable::new(
            input,
            InputProblem::UnsupportedArch(other),
        )),
    }
}

/// The zip reader reports a corrupt entry as an I/O error too, so only a failure
/// the operating system raised counts as an unreadable file. `InvalidInput` is the
/// exception: it is what seeking to an impossible offset from the archive gives.
fn apk_error(path: &Path, error: ZipError) -> anyhow::Error {
    match error {
        ZipError::Io(source)
            if source.raw_os_error().is_some() && source.kind() != ErrorKind::InvalidInput =>
        {
            InputUnreadable {
                role: "apk",
                path: path.to_path_buf(),
                source,
            }
            .into()
        }
        other => InputUnusable::new(
            path.display(),
            InputProblem::Malformed {
                format: "APK",
                detail: other.to_string(),
            },
        )
        .into(),
    }
}

fn open_apk_zip(path: &Path) -> Result<ZipArchive<fs::File>> {
    let file = fs::File::open(path).map_err(|source| InputUnreadable {
        role: "apk",
        path: path.to_path_buf(),
        source,
    })?;
    ZipArchive::new(file).map_err(|err| apk_error(path, err))
}

pub fn list_apk_entries(path: &Path) -> Result<Vec<String>> {
    let session = ApkSession::open(path)?;
    Ok(session.entry_names().to_vec())
}

pub fn read_apk_entry(path: &Path, entry_name: &str) -> Result<Vec<u8>> {
    let session = ApkSession::open(path)?;
    session.read_entry(entry_name)
}

fn va_to_offset(elf: &Elf<'_>, va: u64) -> Option<usize> {
    for ph in &elf.program_headers {
        let start = ph.p_vaddr;
        let end = start.saturating_add(ph.p_memsz);
        if va >= start && va < end {
            let delta = va - start;
            let off = ph.p_offset.saturating_add(delta);
            return usize::try_from(off).ok();
        }
    }
    None
}

fn collect_symbols(elf: &Elf<'_>) -> HashMap<String, (u64, u64)> {
    let mut out = HashMap::new();

    for sym in &elf.dynsyms {
        if let Some(name) = elf.dynstrtab.get_at(sym.st_name) {
            out.insert(name.to_string(), (sym.st_value, sym.st_size));
        }
    }
    for sym in &elf.syms {
        if let Some(name) = elf.strtab.get_at(sym.st_name) {
            out.insert(name.to_string(), (sym.st_value, sym.st_size));
        }
    }

    out
}

fn read_symbol_span(
    elf: &Elf<'_>,
    bytes: &[u8],
    symbols: &HashMap<String, (u64, u64)>,
    name: &str,
) -> Result<SymbolSpan, InputProblem> {
    let (va, size) = symbols
        .get(name)
        .copied()
        .ok_or_else(|| InputProblem::NoSnapshot(format!("missing symbol {name}")))?;
    if size == 0 {
        return Err(InputProblem::NoSnapshot(format!("symbol {name} is empty")));
    }

    let outside_file = || InputProblem::Malformed {
        format: "ELF",
        detail: format!("symbol {name} points outside the file"),
    };
    let offset = va_to_offset(elf, va).ok_or_else(outside_file)?;
    let size = usize::try_from(size).map_err(|_| outside_file())?;
    if offset.checked_add(size).is_none_or(|end| end > bytes.len()) {
        return Err(outside_file());
    }

    Ok(SymbolSpan {
        va,
        file_offset: offset,
        size,
    })
}

/// Snapshot hash and features string, read from the header rather than scanned.
///
/// `runtime/vm/snapshot.h` fixes the layout: magic `0xdcdcf5f5`, then an `int64`
/// length and an `int64` kind, for a 20-byte header.
/// `WriteVersionAndFeatures` (`runtime/vm/app_snapshot.cc`) then writes
/// `Version::SnapshotString()`, which is the 32-character snapshot hash and
/// carries no separator, followed by the NUL-terminated features string.
pub fn parse_snapshot_header(
    bytes: &[u8],
    layout: SnapshotLayout,
) -> Option<(String, SnapshotKind, String)> {
    const MAGIC: [u8; 4] = [0xf5, 0xf5, 0xdc, 0xdc];
    const HEADER_SIZE: usize = 20;
    const HASH_LEN: usize = 32;

    let start = bytes.windows(MAGIC.len()).position(|w| w == MAGIC)?;
    // `length` counts the bytes after it, so a real header's payload fits inside
    // the span. Checking it rejects a run of bytes that merely contains the
    // magic, which would otherwise yield a fabricated hash.
    let length = i64::from_le_bytes(bytes.get(start + 4..start + 12)?.try_into().ok()?);
    let remaining = i64::try_from(bytes.len().checked_sub(start)?).ok()?;
    if length <= 0 || length > remaining {
        return None;
    }
    // The kind field decides which serializer wrote the payload. Reading it here
    // rather than assuming AOT is what lets the caller refuse a JIT or core
    // snapshot instead of parsing it under the wrong contract.
    let kind = SnapshotKind::from_header_value(
        i64::from_le_bytes(bytes.get(start + 12..start + 20)?.try_into().ok()?),
        layout,
    );
    let hash_at = start.checked_add(HEADER_SIZE)?;
    let features_at = hash_at.checked_add(HASH_LEN)?;
    let hash = bytes.get(hash_at..features_at)?;
    if !hash.iter().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    // The features string is bounded: a missing terminator means this is not a
    // header, not that the rest of the file is one string.
    let limit = features_at.saturating_add(1024).min(bytes.len());
    let end = bytes
        .get(features_at..limit)?
        .iter()
        .position(|b| *b == 0)?;
    let features = bytes.get(features_at..features_at + end)?;
    if !features.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        return None;
    }
    Some((
        String::from_utf8_lossy(hash).to_ascii_lowercase(),
        kind,
        String::from_utf8_lossy(features).to_string(),
    ))
}

/// Whether the features string says the snapshot uses compressed pointers.
///
/// `Dart::FeaturesString` appends one of the two spellings, so the negative form
/// has to be tested first: `compressed-pointers` is a substring of
/// `no-compressed-pointers`.
fn compressed_pointers_from_features(features: &str) -> Option<bool> {
    match identity::FeatureEvidence::parse(features).pointer_compression() {
        identity::PointerCompression::Compressed => Some(true),
        identity::PointerCompression::Uncompressed => Some(false),
        // Silence and contradiction are both "nothing may be assumed"; the typed
        // identity keeps them apart for the caller that needs the difference.
        identity::PointerCompression::Unavailable | identity::PointerCompression::Conflicting => {
            None
        }
    }
}

fn detect_snapshot_hash(vm_data: &[u8], isolate_data: &[u8]) -> Option<String> {
    let mut probe = Vec::new();
    probe.extend_from_slice(&vm_data[..vm_data.len().min(65536)]);
    probe.extend_from_slice(&isolate_data[..isolate_data.len().min(65536)]);

    let pattern = Regex::new(r"([0-9a-f]{32})product\s+no-code_comments").expect("valid regex");
    if let Some(caps) = pattern.captures(&probe) {
        if let Some(m) = caps.get(1) {
            return Some(String::from_utf8_lossy(m.as_bytes()).to_string());
        }
    }

    let fallback = Regex::new(r"\b([0-9a-f]{32})\b").expect("valid regex");
    if let Some(caps) = fallback.captures(&probe) {
        if let Some(m) = caps.get(1) {
            return Some(String::from_utf8_lossy(m.as_bytes()).to_string());
        }
    }

    None
}

/// The GNU build id of an ELF, in lowercase hex. A binary and the symbol file
/// split from it carry the same one.
pub fn gnu_build_id(elf: &Elf, bytes: &[u8]) -> Option<String> {
    for sh in &elf.section_headers {
        let name = elf.shdr_strtab.get_at(sh.sh_name).unwrap_or("");
        if !name.contains("note") {
            continue;
        }

        let Ok(off) = usize::try_from(sh.sh_offset) else {
            continue;
        };
        let Ok(size) = usize::try_from(sh.sh_size) else {
            continue;
        };
        if off.checked_add(size).is_none_or(|end| end > bytes.len()) {
            continue;
        }

        if let Some(id) = parse_build_id_note(&bytes[off..off + size]) {
            return Some(id);
        }
    }
    None
}

fn parse_build_id_note(note_blob: &[u8]) -> Option<String> {
    let mut i = 0usize;
    while i + 12 <= note_blob.len() {
        let namesz = u32::from_le_bytes(note_blob[i..i + 4].try_into().ok()?) as usize;
        let descsz = u32::from_le_bytes(note_blob[i + 4..i + 8].try_into().ok()?) as usize;
        let ntype = u32::from_le_bytes(note_blob[i + 8..i + 12].try_into().ok()?);
        i += 12;

        if i + namesz > note_blob.len() {
            return None;
        }
        let name = &note_blob[i..i + namesz];
        i = align4(i + namesz);

        if i + descsz > note_blob.len() {
            return None;
        }
        let desc = &note_blob[i..i + descsz];
        i = align4(i + descsz);

        let is_gnu = name.starts_with(b"GNU");
        if is_gnu && ntype == 3 && !desc.is_empty() {
            return Some(hex_lower(desc));
        }
    }

    None
}

fn align4(v: usize) -> usize {
    (v + 3) & !3
}

fn from_elf(
    path: &Path,
    libapp_display: PathBuf,
    libapp_entry: Option<String>,
    bytes: Vec<u8>,
) -> Result<SnapshotBundle> {
    let input = match libapp_entry {
        Some(_) => format!("libapp.so in {}", path.display()),
        None => path.display().to_string(),
    };
    let elf = parse_elf(&input, &bytes)?;
    require_arm64(&input, &elf)?;

    let symbols = collect_symbols(&elf);

    let region = |name: &str| -> Result<(u64, Vec<u8>)> {
        let span = read_symbol_span(&elf, &bytes, &symbols, name)
            .map_err(|problem| InputUnusable::new(&input, problem))?;
        let content = bytes[span.file_offset..span.file_offset + span.size].to_vec();
        Ok((span.va, content))
    };
    let layout = if symbols.contains_key("_kDartSnapshotData") {
        SnapshotLayout::Unified
    } else {
        SnapshotLayout::Split
    };
    let (
        (_, vm_data),
        (_, isolate_data),
        (vm_instr_va, vm_instr),
        (isolate_instr_va, isolate_instr),
    ) = match layout {
        SnapshotLayout::Split => (
            region("_kDartVmSnapshotData")?,
            region("_kDartIsolateSnapshotData")?,
            region("_kDartVmSnapshotInstructions")?,
            region("_kDartIsolateSnapshotInstructions")?,
        ),
        SnapshotLayout::Unified => (
            (0, Vec::new()),
            region("_kDartSnapshotData")?,
            (0, Vec::new()),
            region("_kDartSnapshotText")?,
        ),
    };

    // The header is exact where it is present and also yields the features
    // string. The byte scan stays as the fallback: it tolerates a snapshot that
    // does not begin at the start of the span, and narrowing what the loader
    // accepts would silently degrade profile and adapter resolution instead of
    // failing.
    let header = parse_snapshot_header(&vm_data, layout)
        .or_else(|| parse_snapshot_header(&isolate_data, layout));
    let identity = match &header {
        Some((hash, kind, features)) => {
            SnapshotIdentity::from_header(TargetArch::Arm64, hash, *kind, features)
        }
        None => SnapshotIdentity::without_header(
            TargetArch::Arm64,
            detect_snapshot_hash(&vm_data, &isolate_data),
        ),
    };
    let hash = identity
        .hash
        .clone()
        .unwrap_or_else(|| "unknown".to_string());
    let snapshot_features = identity.features.raw.clone();
    let compressed_pointers = snapshot_features
        .as_deref()
        .and_then(compressed_pointers_from_features);
    // Profile data is selected by the host registry after the identity gate.
    // The loader intentionally does not maintain a second hash inventory.

    Ok(SnapshotBundle {
        input_path: path.to_path_buf(),
        libapp_path: libapp_display,
        libapp_entry,
        arch: "arm64".to_string(),
        snapshot_hash: hash,
        vm_data,
        isolate_data,
        vm_instr,
        isolate_instr,
        vm_instr_va,
        isolate_instr_va,
        build_id: gnu_build_id(&elf, &bytes),
        dart_profile: None,
        snapshot_features,
        compressed_pointers,
        identity,
    })
}

pub fn load_snapshot_bundle_from_apk_session(
    path: &Path,
    apk: &ApkSession,
) -> Result<SnapshotBundle> {
    let (lib_path, lib_bytes) = find_libapp_in_apk_session(apk)?;
    let entry = lib_path.to_string_lossy().into_owned();
    from_elf(path, lib_path, Some(entry), lib_bytes)
}

pub fn load_snapshot_bundle(path: &Path) -> Result<SnapshotBundle> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if ext == "apk" {
        let apk = ApkSession::open(path)?;
        return load_snapshot_bundle_from_apk_session(path, &apk);
    }

    let bytes = read_input("input file", path)?;
    from_elf(path, path.to_path_buf(), None, bytes)
}

#[cfg(test)]
mod tests {
    use super::identity::{
        HashSource, IdentityRejection, PointerCompression, SnapshotIdentity, SnapshotKind,
        SnapshotLayout, TargetArch,
    };
    use super::{
        compressed_pointers_from_features, hex_lower, list_apk_entries,
        load_snapshot_bundle_from_apk_session, parse_build_id_note, parse_snapshot_header,
        read_apk_entry, read_symbol_span, ApkSession, InputProblem, InputUnusable,
    };
    use goblin::elf::Elf;
    use sha2::{Digest, Sha256};
    use std::collections::HashMap;
    use std::fs::File;
    use std::io::Write;
    use tempfile::tempdir;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn build_test_apk() -> std::path::PathBuf {
        let temp = tempdir().expect("tempdir");
        let apk_path = temp.path().join("sample.apk");
        let file = File::create(&apk_path).expect("create apk");
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default();
        zip.start_file("classes.dex", options)
            .expect("start classes.dex");
        zip.write_all(b"dex-bytes").expect("write classes.dex");
        zip.start_file("AndroidManifest.xml", options)
            .expect("start manifest");
        zip.write_all(b"<manifest />").expect("write manifest");
        zip.start_file("lib/arm64-v8a/libapp.so", options)
            .expect("start libapp");
        zip.write_all(b"not-an-elf").expect("write libapp");
        zip.finish().expect("finish zip");
        let persisted = temp.path().to_path_buf();
        std::mem::forget(temp);
        persisted.join("sample.apk")
    }

    #[test]
    fn parses_gnu_build_id_note_blob() {
        let name = b"GNU\0";
        let desc = [0x12u8, 0x34, 0xab, 0xcd];
        let mut blob = Vec::new();
        blob.extend_from_slice(&(name.len() as u32).to_le_bytes());
        blob.extend_from_slice(&(desc.len() as u32).to_le_bytes());
        blob.extend_from_slice(&3u32.to_le_bytes());
        blob.extend_from_slice(name);
        while blob.len() % 4 != 0 {
            blob.push(0);
        }
        blob.extend_from_slice(&desc);
        while blob.len() % 4 != 0 {
            blob.push(0);
        }

        assert_eq!(parse_build_id_note(&blob), Some("1234abcd".to_string()));
    }

    #[test]
    fn hex_lower_renders_digest_bytes() {
        assert_eq!(hex_lower(&[0x00, 0x0f, 0xab]), "000fab");

        let mut hasher = Sha256::new();
        hasher.update(b"abc");
        assert_eq!(
            hex_lower(&hasher.finalize()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn lists_apk_entries() {
        let apk = build_test_apk();
        let entries = list_apk_entries(&apk).expect("list entries");
        assert_eq!(
            entries,
            vec![
                "classes.dex",
                "AndroidManifest.xml",
                "lib/arm64-v8a/libapp.so"
            ]
        );
    }

    #[test]
    fn reads_apk_entry_bytes() {
        let apk = build_test_apk();
        let bytes = read_apk_entry(&apk, "classes.dex").expect("read entry");
        assert_eq!(bytes, b"dex-bytes");
    }

    /// zip 9 decodes an entry name on demand from its raw bytes: valid UTF-8 is
    /// read as UTF-8, and any other byte string through CP437. The session keys
    /// entries by that decoded name, so a CP437 name is still listed and
    /// readable rather than dropped.
    #[test]
    fn lists_cp437_apk_entry_name() {
        let dir = tempdir().expect("tempdir");
        let apk_path = dir.path().join("cp437.apk");
        let file = File::create(&apk_path).expect("create apk");
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default().name(b"Cura\x87ao.txt");
        zip.start_file_with_options(options).expect("start entry");
        zip.write_all(b"payload").expect("write entry");
        zip.finish().expect("finish zip");

        let session = ApkSession::open(&apk_path).expect("open session");
        assert_eq!(session.entry_names(), ["Cura\u{e7}ao.txt".to_string()]);
        assert_eq!(
            session
                .read_entry("Cura\u{e7}ao.txt")
                .expect("read cp437 entry"),
            b"payload"
        );
    }

    #[test]
    fn apk_session_lists_and_reads_entries() {
        let apk = build_test_apk();
        let session = ApkSession::open(&apk).expect("open session");
        assert_eq!(
            session.entry_names(),
            &[
                "classes.dex".to_string(),
                "AndroidManifest.xml".to_string(),
                "lib/arm64-v8a/libapp.so".to_string()
            ]
        );
        assert_eq!(
            session.read_entry("classes.dex").expect("read classes.dex"),
            b"dex-bytes"
        );
        assert_eq!(
            session
                .read_entry("AndroidManifest.xml")
                .expect("read manifest"),
            b"<manifest />"
        );
    }

    /// The offset does not fit in the signed one `lseek` takes, so the operating
    /// system is what refuses it, not the zip reader.
    #[test]
    fn an_apk_entry_at_an_impossible_offset_is_malformed() {
        let mut bytes = std::fs::read(build_test_apk()).expect("read apk");
        let find = |bytes: &[u8], magic: &[u8]| {
            bytes
                .windows(magic.len())
                .position(|window| window == magic)
                .expect("zip record")
        };
        let entry = find(&bytes, b"PK\x01\x02");
        let mut zip64_extra = vec![1, 0, 8, 0];
        zip64_extra.extend_from_slice(&(1u64 << 63).to_le_bytes());
        bytes[entry + 30] += zip64_extra.len() as u8;
        bytes[entry + 42..entry + 46].fill(0xff);
        let extra_at = entry + 46 + "classes.dex".len();
        bytes.splice(extra_at..extra_at, zip64_extra.iter().copied());
        let end = find(&bytes, b"PK\x05\x06");
        bytes[end + 12] += zip64_extra.len() as u8;

        let dir = tempdir().expect("tempdir");
        let apk = dir.path().join("offset.apk");
        std::fs::write(&apk, bytes).expect("write apk");
        let error = ApkSession::open(&apk).err().expect("corrupt apk");
        assert!(
            matches!(
                error.downcast_ref::<InputUnusable>(),
                Some(InputUnusable {
                    problem: InputProblem::Malformed { .. },
                    ..
                })
            ),
            "{error:?}"
        );
    }

    #[test]
    fn snapshot_bundle_from_apk_session_requires_real_elf() {
        let apk = build_test_apk();
        let session = ApkSession::open(&apk).expect("open session");
        let err = load_snapshot_bundle_from_apk_session(&apk, &session).expect_err("non-elf fails");
        assert!(err.to_string().starts_with("libapp.so in "), "{err}");
    }

    fn snapshot_blob(hash: &str, features: &str) -> Vec<u8> {
        snapshot_blob_of_kind(hash, features, 3)
    }

    fn snapshot_blob_of_kind(hash: &str, features: &str, kind: i64) -> Vec<u8> {
        // Eight bytes of padding before the header, so the parser has to find the
        // magic rather than assume offset zero.
        let lead = 8usize;
        let payload_len = 20 + hash.len() + features.len() + 1;
        let mut out = vec![0u8; lead];
        out.extend_from_slice(&[0xf5, 0xf5, 0xdc, 0xdc]);
        // `length` has to describe a payload that fits inside the span, which is
        // what makes the check able to reject a stray magic.
        out.extend_from_slice(&(payload_len as i64).to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(hash.as_bytes());
        out.extend_from_slice(features.as_bytes());
        out.push(0);
        out
    }

    /// A header whose length does not fit the span is not a header. This is the
    /// check that makes a stray magic in a run of data rejectable, so it needs
    /// its own case rather than resting on the hash and features checks.
    #[test]
    fn rejects_a_header_whose_length_exceeds_the_span() {
        let mut blob = snapshot_blob(
            "80a49c7111088100a233b2ae788e1f48",
            "product arm64 compressed-pointers",
        );
        assert!(
            parse_snapshot_header(&blob, SnapshotLayout::Split).is_some(),
            "baseline parses"
        );
        // Only the length field changes.
        blob[12..20].copy_from_slice(&i64::MAX.to_le_bytes());
        assert!(parse_snapshot_header(&blob, SnapshotLayout::Split).is_none());
    }

    /// The header fixes the layout, so the hash and features come from it rather
    /// than from a byte scan. `Version::SnapshotString()` is the 32-character
    /// hash with no separator before the features string.
    #[test]
    fn parses_hash_and_features_from_the_snapshot_header() {
        let blob = snapshot_blob(
            "80a49c7111088100a233b2ae788e1f48",
            "product no-code_comments arm64 android compressed-pointers",
        );
        let (hash, kind, features) =
            parse_snapshot_header(&blob, SnapshotLayout::Split).expect("header parses");
        assert_eq!(hash, "80a49c7111088100a233b2ae788e1f48");
        assert_eq!(kind, SnapshotKind::FullAot);
        assert!(features.ends_with("compressed-pointers"));
        assert_eq!(compressed_pointers_from_features(&features), Some(true));
    }

    /// `compressed-pointers` is a substring of `no-compressed-pointers`, so the
    /// negative spelling has to be tested first or every uncompressed snapshot
    /// reads as compressed.
    #[test]
    fn the_negative_pointer_mode_spelling_wins() {
        assert_eq!(
            compressed_pointers_from_features("product arm64 no-compressed-pointers"),
            Some(false)
        );
        assert_eq!(
            compressed_pointers_from_features("product arm64 compressed-pointers"),
            Some(true)
        );
        // Absent rather than false: nothing may be assumed from silence.
        assert_eq!(compressed_pointers_from_features("product arm64"), None);
    }

    /// A run of bytes that happens to contain the magic is not a header. Without
    /// the checks a stray match would yield a fabricated hash.
    #[test]
    fn rejects_a_stray_magic_that_is_not_a_header() {
        let mut blob = vec![0xf5, 0xf5, 0xdc, 0xdc];
        blob.extend_from_slice(&[0xffu8; 200]);
        assert!(parse_snapshot_header(&blob, SnapshotLayout::Split).is_none());
        // A valid hash but no terminated features string is also not a header.
        let mut truncated = vec![0u8; 20];
        truncated[0..4].copy_from_slice(&[0xf5, 0xf5, 0xdc, 0xdc]);
        truncated.extend_from_slice(b"80a49c7111088100a233b2ae788e1f48");
        truncated.extend_from_slice(&[b'x'; 2048]);
        assert!(parse_snapshot_header(&truncated, SnapshotLayout::Split).is_none());
    }

    const AOT_FEATURES: &str = "product no-code_comments arm64 android compressed-pointers";
    const AOT_HASH: &str = "80a49c7111088100a233b2ae788e1f48";

    /// Build the identity the loader would build for these header bytes, going
    /// through the real header parser rather than constructing it by hand.
    fn identity_from_blob(blob: &[u8]) -> SnapshotIdentity {
        match parse_snapshot_header(blob, SnapshotLayout::Split) {
            Some((hash, kind, features)) => {
                SnapshotIdentity::from_header(TargetArch::Arm64, &hash, kind, &features)
            }
            None => SnapshotIdentity::without_header(TargetArch::Arm64, None),
        }
    }

    /// The whole point of the type: a valid FullAOT header yields exact,
    /// header-sourced facts and a selection key that carries no kind and no
    /// semantic version.
    #[test]
    fn a_full_aot_header_yields_an_exact_identity_and_a_selection_key() {
        let identity = identity_from_blob(&snapshot_blob(AOT_HASH, AOT_FEATURES));

        assert_eq!(identity.hash.as_deref(), Some(AOT_HASH));
        assert_eq!(identity.hash_source, HashSource::Header);
        assert_eq!(identity.kind, Some(SnapshotKind::FullAot));
        assert_eq!(identity.target_arch, TargetArch::Arm64);
        assert_eq!(identity.pointer_compression, PointerCompression::Compressed);
        assert!(identity.is_exact());
        // Normalized evidence is sorted and deduplicated so it can be compared.
        assert_eq!(
            identity.features.normalized,
            vec![
                "android".to_string(),
                "arm64".to_string(),
                "compressed-pointers".to_string(),
                "no-code_comments".to_string(),
                "product".to_string(),
            ]
        );

        let key = identity.exact_selection_key().expect("gate passes");
        assert_eq!(key.hash, AOT_HASH);
        assert_eq!(key.target_arch, TargetArch::Arm64);
        assert_eq!(key.features, identity.features.normalized);
    }

    /// A hash written in uppercase is the same hash. Normalizing at the boundary
    /// is what keeps a registry lookup from missing on case alone.
    #[test]
    fn header_hashes_are_normalized_to_lowercase() {
        let blob = snapshot_blob("80A49C7111088100A233B2AE788E1F48", AOT_FEATURES);
        let identity = identity_from_blob(&blob);
        assert_eq!(identity.hash.as_deref(), Some(AOT_HASH));
    }

    /// FullAOT is a gate, so every other kind has to stop before selection even
    /// though its header is otherwise perfectly valid.
    #[test]
    fn non_full_aot_kinds_are_rejected_at_the_gate() {
        for (value, expected) in [
            (0i64, SnapshotKind::Full),
            (1, SnapshotKind::FullCore),
            (2, SnapshotKind::FullJit),
            (9, SnapshotKind::Unrecognized),
        ] {
            let blob = snapshot_blob_of_kind(AOT_HASH, AOT_FEATURES, value);
            let identity = identity_from_blob(&blob);
            assert_eq!(identity.kind, Some(expected), "kind {} decodes", value);
            // The hash is still exact; it is the kind that withholds authority.
            assert_eq!(identity.hash_source, HashSource::Header);
            assert_eq!(
                identity.exact_selection_key(),
                Err(IdentityRejection::NotFullAot(Some(expected))),
            );
        }
    }

    /// A malformed hash means the header did not parse at all, so the identity
    /// falls back rather than carrying a half-read hash.
    #[test]
    fn a_malformed_hash_leaves_no_header_identity() {
        let blob = snapshot_blob("80a49c7111088100a233b2ae788e1zzz", AOT_FEATURES);
        assert!(parse_snapshot_header(&blob, SnapshotLayout::Split).is_none());
        let identity = identity_from_blob(&blob);
        assert_eq!(identity.hash, None);
        assert_eq!(identity.hash_source, HashSource::Unavailable);
        assert_eq!(identity.kind, None);
        assert_eq!(
            identity.exact_selection_key(),
            Err(IdentityRejection::HashNotHeaderDerived(
                HashSource::Unavailable
            )),
        );
    }

    /// Both pointer spellings in one features string is not a snapshot the VM
    /// writes. Picking one would decide the word size of every reference field
    /// on a coin flip, so the conflict has to survive into the gate.
    #[test]
    fn conflicting_pointer_features_are_a_conflict_not_a_choice() {
        let blob = snapshot_blob(
            AOT_HASH,
            "product arm64 compressed-pointers no-compressed-pointers",
        );
        let identity = identity_from_blob(&blob);
        assert_eq!(
            identity.pointer_compression,
            PointerCompression::Conflicting
        );
        assert_eq!(
            identity.exact_selection_key(),
            Err(IdentityRejection::PointerCompressionUnavailable(
                PointerCompression::Conflicting
            )),
        );
    }

    /// Silence about pointer compression is also not a value.
    #[test]
    fn absent_pointer_features_stop_the_gate() {
        let blob = snapshot_blob(AOT_HASH, "product arm64 android");
        let identity = identity_from_blob(&blob);
        assert_eq!(
            identity.pointer_compression,
            PointerCompression::Unavailable
        );
        assert_eq!(
            identity.exact_selection_key(),
            Err(IdentityRejection::PointerCompressionUnavailable(
                PointerCompression::Unavailable
            )),
        );
    }

    /// A scanned hash is a 32-hex run that happened to be in a data section. It
    /// is evidence, not identity, and must not reach an exact parser.
    #[test]
    fn a_scan_only_hash_cannot_authorize_exact_selection() {
        let identity =
            SnapshotIdentity::without_header(TargetArch::Arm64, Some(AOT_HASH.to_string()));
        assert_eq!(identity.hash.as_deref(), Some(AOT_HASH));
        assert_eq!(identity.hash_source, HashSource::Scan);
        assert!(!identity.is_exact());
        assert_eq!(
            identity.exact_selection_key(),
            Err(IdentityRejection::HashNotHeaderDerived(HashSource::Scan)),
        );
    }

    /// The features string and the container have to agree about the target, or
    /// one of them is describing a different binary.
    #[test]
    fn a_features_target_conflicting_with_the_container_is_rejected() {
        let blob = snapshot_blob(AOT_HASH, "product x64 compressed-pointers");
        let identity = identity_from_blob(&blob);
        assert_eq!(
            identity.exact_selection_key(),
            Err(IdentityRejection::TargetArchConflict {
                declared: "x64".to_string(),
                container: "arm64".to_string(),
            }),
        );
    }

    /// Host architecture is not target architecture; an unsupported target stops
    /// before any lookup regardless of what the host happens to be.
    #[test]
    fn an_unsupported_target_stops_before_lookup() {
        let mut identity = identity_from_blob(&snapshot_blob(AOT_HASH, AOT_FEATURES));
        identity.target_arch = TargetArch::Unsupported("riscv64".to_string());
        assert_eq!(
            identity.exact_selection_key(),
            Err(IdentityRejection::UnsupportedTarget("riscv64".to_string())),
        );
    }

    /// Assemble a minimal ARM64 shared object exporting these symbols, so
    /// `load_snapshot_bundle` can be exercised on bytes rather than on the header
    /// parser alone.
    ///
    /// The single `PT_LOAD` maps at address zero with file offset zero, which
    /// makes a symbol's virtual address equal its file offset and keeps the
    /// fixture readable. Only the pieces `goblin` needs to find a symbol table
    /// are present: a program header, `.symtab`, `.strtab`, and `.shstrtab`.
    fn synthetic_libapp(symbols: &[(&str, &[u8])]) -> Vec<u8> {
        const EHDR: usize = 64;
        const PHDR: usize = 56;
        const SHDR: usize = 64;
        const SYM: usize = 24;

        let mut out = vec![0u8; 128];
        let mut strtab = vec![0u8];
        // Index 0 is the reserved null symbol.
        let mut symtab = vec![0u8; SYM];
        for (name, content) in symbols {
            symtab.extend_from_slice(&(strtab.len() as u32).to_le_bytes());
            symtab.push(0x11); // STB_GLOBAL | STT_OBJECT
            symtab.push(0);
            symtab.extend_from_slice(&1u16.to_le_bytes()); // any defined section
            symtab.extend_from_slice(&(out.len() as u64).to_le_bytes());
            symtab.extend_from_slice(&(content.len() as u64).to_le_bytes());
            strtab.extend_from_slice(name.as_bytes());
            strtab.push(0);
            out.extend_from_slice(content);
        }

        let mut shstrtab = vec![0u8];
        let section_name = |shstrtab: &mut Vec<u8>, name: &str| -> u32 {
            let at = shstrtab.len() as u32;
            shstrtab.extend_from_slice(name.as_bytes());
            shstrtab.push(0);
            at
        };
        let symtab_name = section_name(&mut shstrtab, ".symtab");
        let strtab_name = section_name(&mut shstrtab, ".strtab");
        let shstrtab_name = section_name(&mut shstrtab, ".shstrtab");

        let symtab_off = out.len() as u64;
        out.extend_from_slice(&symtab);
        let strtab_off = out.len() as u64;
        out.extend_from_slice(&strtab);
        let shstrtab_off = out.len() as u64;
        out.extend_from_slice(&shstrtab);
        let shoff = out.len() as u64;

        let mut section =
            |name: u32, kind: u32, offset: u64, size: u64, link: u32, entsize: u64| {
                let mut hdr = Vec::with_capacity(SHDR);
                hdr.extend_from_slice(&name.to_le_bytes());
                hdr.extend_from_slice(&kind.to_le_bytes());
                hdr.extend_from_slice(&0u64.to_le_bytes()); // flags
                hdr.extend_from_slice(&0u64.to_le_bytes()); // addr
                hdr.extend_from_slice(&offset.to_le_bytes());
                hdr.extend_from_slice(&size.to_le_bytes());
                hdr.extend_from_slice(&link.to_le_bytes());
                hdr.extend_from_slice(&0u32.to_le_bytes()); // info
                hdr.extend_from_slice(&1u64.to_le_bytes()); // addralign
                hdr.extend_from_slice(&entsize.to_le_bytes());
                out.extend_from_slice(&hdr);
            };
        section(0, 0, 0, 0, 0, 0); // SHT_NULL
        section(
            symtab_name,
            2,
            symtab_off,
            symtab.len() as u64,
            2,
            SYM as u64,
        ); // SHT_SYMTAB
        section(strtab_name, 3, strtab_off, strtab.len() as u64, 0, 0); // SHT_STRTAB
        section(shstrtab_name, 3, shstrtab_off, shstrtab.len() as u64, 0, 0);

        let total = out.len() as u64;

        let mut header = Vec::with_capacity(EHDR);
        header.extend_from_slice(&[0x7f, b'E', b'L', b'F', 2, 1, 1, 0]);
        header.extend_from_slice(&[0u8; 8]);
        header.extend_from_slice(&3u16.to_le_bytes()); // ET_DYN
        header.extend_from_slice(&183u16.to_le_bytes()); // EM_AARCH64
        header.extend_from_slice(&1u32.to_le_bytes()); // version
        header.extend_from_slice(&0u64.to_le_bytes()); // entry
        header.extend_from_slice(&(EHDR as u64).to_le_bytes()); // phoff
        header.extend_from_slice(&shoff.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes()); // flags
        header.extend_from_slice(&(EHDR as u16).to_le_bytes());
        header.extend_from_slice(&(PHDR as u16).to_le_bytes());
        header.extend_from_slice(&1u16.to_le_bytes()); // phnum
        header.extend_from_slice(&(SHDR as u16).to_le_bytes());
        header.extend_from_slice(&4u16.to_le_bytes()); // shnum
        header.extend_from_slice(&3u16.to_le_bytes()); // shstrndx
        out[..EHDR].copy_from_slice(&header);

        // One PT_LOAD covering the file at address zero.
        let mut phdr = Vec::with_capacity(PHDR);
        phdr.extend_from_slice(&1u32.to_le_bytes()); // PT_LOAD
        phdr.extend_from_slice(&5u32.to_le_bytes()); // R+X
        phdr.extend_from_slice(&0u64.to_le_bytes()); // offset
        phdr.extend_from_slice(&0u64.to_le_bytes()); // vaddr
        phdr.extend_from_slice(&0u64.to_le_bytes()); // paddr
        phdr.extend_from_slice(&total.to_le_bytes()); // filesz
        phdr.extend_from_slice(&total.to_le_bytes()); // memsz
        phdr.extend_from_slice(&0x1000u64.to_le_bytes()); // align
        out[EHDR..EHDR + PHDR].copy_from_slice(&phdr);

        out
    }

    fn try_load(symbols: &[(&str, &[u8])]) -> anyhow::Result<super::SnapshotBundle> {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("libapp.so");
        std::fs::write(&path, synthetic_libapp(symbols)).expect("write libapp");
        super::load_snapshot_bundle(&path)
    }

    fn load_synthetic(vm_data: &[u8]) -> super::SnapshotBundle {
        try_load(&[
            ("_kDartVmSnapshotData", vm_data),
            ("_kDartIsolateSnapshotData", &[0u8; 32]),
            ("_kDartVmSnapshotInstructions", &[0x1fu8; 16]),
            ("_kDartIsolateSnapshotInstructions", &[0x2fu8; 16]),
        ])
        .expect("load synthetic libapp")
    }

    #[test]
    fn a_unified_container_fills_only_the_isolate_regions() {
        let data = snapshot_blob_of_kind(AOT_HASH, AOT_FEATURES, 2);
        let bundle = try_load(&[
            ("_kDartSnapshotData", &data),
            ("_kDartSnapshotText", &[0x2fu8; 16]),
        ])
        .expect("load unified libapp");

        assert_eq!(bundle.isolate_data, data);
        assert_eq!(bundle.isolate_instr, [0x2fu8; 16]);
        assert_eq!(bundle.isolate_instr_va, 128 + data.len() as u64);
        assert!(bundle.vm_data.is_empty() && bundle.vm_instr.is_empty());
        assert_eq!(bundle.identity.kind, Some(SnapshotKind::FullAot));
        let key = bundle.identity.exact_selection_key().expect("gate passes");
        assert_eq!(key.hash, AOT_HASH);
    }

    #[test]
    fn a_unified_container_without_code_names_the_missing_symbol() {
        let data = snapshot_blob_of_kind(AOT_HASH, AOT_FEATURES, 2);
        let error = try_load(&[("_kDartSnapshotData", &data)]).expect_err("no code image");
        assert!(
            error
                .to_string()
                .ends_with("missing symbol _kDartSnapshotText"),
            "{error}"
        );
    }

    #[test]
    fn a_symbol_whose_end_overflows_is_refused() {
        let bytes = synthetic_libapp(&[("_kDartSnapshotData", &[0u8; 16])]);
        let elf = Elf::parse(&bytes).expect("synthetic libapp");
        let symbols = HashMap::from([("_kDartSnapshotData".to_string(), (128, u64::MAX))]);
        assert!(matches!(
            read_symbol_span(&elf, &bytes, &symbols, "_kDartSnapshotData"),
            Err(InputProblem::Malformed { .. })
        ));
    }

    /// `kFullCore` is gone from the unified numbering, so every later kind moved
    /// down by one and the old FullAOT value now names `kModule`.
    #[test]
    fn the_unified_layout_has_its_own_kind_numbering() {
        for (value, expected) in [
            (0, SnapshotKind::Full),
            (1, SnapshotKind::FullJit),
            (2, SnapshotKind::FullAot),
            (3, SnapshotKind::Unrecognized),
        ] {
            assert_eq!(
                SnapshotKind::from_header_value(value, SnapshotLayout::Unified),
                expected,
                "kind {value}"
            );
        }
    }

    /// The identity a real load produces, not just the one the header parser
    /// returns. This is the wiring that decides what every downstream
    /// compatibility check sees.
    #[test]
    fn loading_a_real_container_produces_the_header_identity() {
        let bundle = load_synthetic(&snapshot_blob(AOT_HASH, AOT_FEATURES));

        assert_eq!(bundle.identity.hash.as_deref(), Some(AOT_HASH));
        assert_eq!(bundle.identity.hash_source, HashSource::Header);
        assert_eq!(bundle.identity.kind, Some(SnapshotKind::FullAot));
        assert_eq!(bundle.identity.target_arch, TargetArch::Arm64);
        assert_eq!(
            bundle.identity.pointer_compression,
            PointerCompression::Compressed
        );
        assert!(bundle.identity.exact_selection_key().is_ok());

        // The flattened fields are views of the identity, so they cannot drift.
        assert_eq!(bundle.snapshot_hash, AOT_HASH);
        assert_eq!(bundle.arch, "arm64");
        assert_eq!(bundle.snapshot_features.as_deref(), Some(AOT_FEATURES));
        assert_eq!(bundle.compressed_pointers, Some(true));
    }

    /// A JIT snapshot loads fine and is refused at the gate rather than at the
    /// parser, which is what keeps the refusal explainable.
    #[test]
    fn loading_a_jit_container_stops_at_the_gate_not_the_loader() {
        let bundle = load_synthetic(&snapshot_blob_of_kind(AOT_HASH, AOT_FEATURES, 2));
        assert_eq!(bundle.identity.kind, Some(SnapshotKind::FullJit));
        assert_eq!(
            bundle.identity.exact_selection_key(),
            Err(IdentityRejection::NotFullAot(Some(SnapshotKind::FullJit)))
        );
    }

    /// With no parseable header, the loader falls back to a byte scan. The hash
    /// it finds is recorded as scanned, so it reaches the gate and is refused
    /// instead of quietly selecting a parser.
    #[test]
    fn a_container_without_a_header_falls_back_to_a_scan_that_cannot_select() {
        let mut data = vec![0u8; 16];
        data.extend_from_slice(AOT_HASH.as_bytes());
        data.extend_from_slice(b"product no-code_comments arm64\0");
        let bundle = load_synthetic(&data);

        assert_eq!(bundle.identity.hash.as_deref(), Some(AOT_HASH));
        assert_eq!(bundle.identity.hash_source, HashSource::Scan);
        assert_eq!(bundle.identity.kind, None);
        assert_eq!(bundle.snapshot_features, None);
        assert_eq!(bundle.compressed_pointers, None);
        assert_eq!(
            bundle.identity.exact_selection_key(),
            Err(IdentityRejection::HashNotHeaderDerived(HashSource::Scan))
        );
    }

    /// Nothing hash-shaped anywhere: the hash is unavailable rather than a
    /// string that later compares against a registry key.
    #[test]
    fn a_container_with_no_hash_at_all_reports_it_as_unavailable() {
        let bundle = load_synthetic(&[0x5au8; 256]);
        assert_eq!(bundle.identity.hash, None);
        assert_eq!(bundle.identity.hash_source, HashSource::Unavailable);
        assert_eq!(bundle.snapshot_hash, "unknown");
        assert_eq!(
            bundle.identity.exact_selection_key(),
            Err(IdentityRejection::HashNotHeaderDerived(
                HashSource::Unavailable
            ))
        );
    }
}
