// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The `.vault` archive format -- Kerosene's answer to Source's VPK.
//!
//! One file holding a whole content tree, so a mod ships as a handful of
//! archives instead of tens of thousands of loose files. Layout:
//!
//! ```text
//! [ header 40 bytes ]
//! [ directory: entry_count records, sorted by path ]
//! [ data blob ]
//! ```
//!
//! Each directory record is `path_len:u16, path, crc32:u32, offset:u64, size:u64`
//! with `offset` relative to the start of the data blob. Paths are stored
//! already normalised, so a lookup is a binary search with no per-query
//! allocation.
//!
//! Reads are checked against the stored CRC32. A corrupt archive is a
//! genuinely common failure -- a truncated download, a bad copy -- and it is
//! far better caught here than as a garbled texture three subsystems later.

use crate::path::key;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use thiserror::Error;

const MAGIC: [u8; 4] = *b"KVLT";
const VERSION: u32 = 1;
const HEADER_SIZE: u64 = 40;

/// Why an archive could not be read or written.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ArchiveError {
    /// The operating system refused.
    #[error("io error on {path}: {source}")]
    Io {
        /// The archive, or the file being added to one.
        path: String,
        /// What the operating system said.
        #[source]
        source: std::io::Error,
    },
    /// The file does not start with `KVLT`: not an archive at all.
    #[error("{path} is not a .vault archive (bad magic)")]
    BadMagic {
        /// The file.
        path: String,
    },
    /// An archive of a format version this build does not read.
    #[error("{path} is a version {found} archive; this build reads version {expected}")]
    BadVersion {
        /// The archive.
        path: String,
        /// The version it is.
        found: u32,
        /// The version this build reads.
        expected: u32,
    },
    /// The directory or a file's extent does not fit the file: cut short, or
    /// written wrong.
    #[error("{path} is truncated or malformed: {detail}")]
    Malformed {
        /// The archive.
        path: String,
        /// What did not fit.
        detail: String,
    },
    /// A file's contents do not match the checksum stored for it.
    #[error("{archive}: entry {entry:?} failed its checksum (archive is corrupt)")]
    ChecksumMismatch {
        /// The archive.
        archive: String,
        /// The file in it whose contents are wrong.
        entry: String,
    },
    /// A path the archive cannot hold: see [`crate::VfsError::BadPath`].
    #[error("{0:?} is not a usable virtual path")]
    BadPath(String),
}

type Result<T> = std::result::Result<T, ArchiveError>;

/// One file in an archive's directory.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Its virtual path, lower-cased.
    pub path: String,
    /// CRC-32 of its contents, checked when it is read.
    pub crc: u32,
    /// Where its contents start, after the directory.
    pub offset: u64,
    /// How many bytes it is.
    pub size: u64,
}

/// A mounted archive. The directory is held in memory; file data is read on
/// demand, so mounting a multi-gigabyte archive costs only its directory.
pub struct Archive {
    source: String,
    data: Data,
    data_offset: u64,
    entries: Vec<Entry>,
}

/// Where an archive's bytes are: a file read on demand, or bytes compiled
/// into the program.
enum Data {
    File(std::sync::Mutex<File>),
    Static(&'static [u8]),
}

/// Read and check an archive's header and directory from `reader`, whose
/// whole length is `file_len`. Returns where the data starts and the sorted
/// entries.
fn read_directory<R: Read>(reader: &mut R, file_len: u64, name: &str) -> Result<(u64, Vec<Entry>)> {
    let mut header = [0u8; HEADER_SIZE as usize];
    reader
        .read_exact(&mut header)
        .map_err(|_| ArchiveError::Malformed {
            path: name.to_string(),
            detail: "file is shorter than a header".into(),
        })?;

    if header[0..4] != MAGIC {
        return Err(ArchiveError::BadMagic {
            path: name.to_string(),
        });
    }
    let version = u32::from_le_bytes(header[4..8].try_into().unwrap());
    if version != VERSION {
        return Err(ArchiveError::BadVersion {
            path: name.to_string(),
            found: version,
            expected: VERSION,
        });
    }
    let entry_count = u32::from_le_bytes(header[12..16].try_into().unwrap()) as usize;
    let tree_size = u32::from_le_bytes(header[16..20].try_into().unwrap()) as usize;
    let data_offset = u64::from_le_bytes(header[20..28].try_into().unwrap());
    let data_size = u64::from_le_bytes(header[28..36].try_into().unwrap());

    // Checked before the tree is allocated: the size is the file's own
    // claim, and a 40-byte file may claim four gigabytes.
    if HEADER_SIZE.saturating_add(tree_size as u64) > file_len {
        return Err(ArchiveError::Malformed {
            path: name.to_string(),
            detail: format!(
                "directory claims {tree_size} bytes of tree but the file holds {file_len}"
            ),
        });
    }
    if data_offset.saturating_add(data_size) > file_len {
        return Err(ArchiveError::Malformed {
            path: name.to_string(),
            detail: format!(
                "directory claims {} bytes of data but the file holds {file_len}",
                data_offset + data_size
            ),
        });
    }

    let mut tree = vec![0u8; tree_size];
    reader
        .read_exact(&mut tree)
        .map_err(|_| ArchiveError::Malformed {
            path: name.to_string(),
            detail: "directory is truncated".into(),
        })?;

    // Every record is at least its fixed fields long, so the tree bounds how
    // many there can be -- and a count past that is sizing an allocation on
    // nothing but the file's say-so.
    const MIN_RECORD: usize = 2 + 4 + 8 + 8;
    if entry_count > tree_size / MIN_RECORD {
        return Err(ArchiveError::Malformed {
            path: name.to_string(),
            detail: format!("directory claims {entry_count} entries in {tree_size} bytes of tree"),
        });
    }
    let mut entries = Vec::with_capacity(entry_count);
    let mut cur = 0usize;
    let need = |cur: usize, n: usize, len: usize| -> Result<()> {
        if cur + n > len {
            Err(ArchiveError::Malformed {
                path: String::new(),
                detail: "directory record runs past the end of the tree".into(),
            })
        } else {
            Ok(())
        }
    };
    for _ in 0..entry_count {
        need(cur, 2, tree.len()).map_err(|_| ArchiveError::Malformed {
            path: name.to_string(),
            detail: "directory record runs past the end of the tree".into(),
        })?;
        let plen = u16::from_le_bytes(tree[cur..cur + 2].try_into().unwrap()) as usize;
        cur += 2;
        if cur + plen + 20 > tree.len() {
            return Err(ArchiveError::Malformed {
                path: name.to_string(),
                detail: "directory record runs past the end of the tree".into(),
            });
        }
        let epath = String::from_utf8_lossy(&tree[cur..cur + plen]).into_owned();
        cur += plen;
        let crc = u32::from_le_bytes(tree[cur..cur + 4].try_into().unwrap());
        let offset = u64::from_le_bytes(tree[cur + 4..cur + 12].try_into().unwrap());
        let size = u64::from_le_bytes(tree[cur + 12..cur + 20].try_into().unwrap());
        cur += 20;

        if offset.saturating_add(size) > data_size {
            return Err(ArchiveError::Malformed {
                path: name.to_string(),
                detail: format!("entry {epath:?} points outside the data blob"),
            });
        }
        // The writer folds and normalises every name, so an entry that is
        // not already in that form was not written by it. Refusing it here
        // is what lets `unpack` join an entry onto a directory: a name that
        // climbs, or is absolute, never gets that far.
        if key(&epath).as_deref() != Some(epath.as_str()) {
            return Err(ArchiveError::Malformed {
                path: name.to_string(),
                detail: format!("entry {epath:?} is not a normalised virtual path"),
            });
        }
        entries.push(Entry {
            path: epath,
            crc,
            offset,
            size,
        });
    }

    // The writer sorts, but a hand-made archive might not; a binary search
    // over an unsorted directory would miss files at random.
    entries.sort_by(|a, b| a.path.cmp(&b.path));

    Ok((data_offset, entries))
}

impl Archive {
    /// Read an archive's directory and keep its file handle open.
    pub fn open(path: &Path) -> Result<Archive> {
        let name = path.display().to_string();
        let io = |source| ArchiveError::Io {
            path: name.clone(),
            source,
        };
        let mut file = File::open(path).map_err(io)?;
        let file_len = file.metadata().map_err(io)?.len();
        let (data_offset, entries) = read_directory(&mut file, file_len, &name)?;
        Ok(Archive {
            source: name,
            data: Data::File(std::sync::Mutex::new(file)),
            data_offset,
            entries,
        })
    }

    /// An archive compiled into the program with `include_bytes!`, named
    /// `name` for messages. How the engine carries its base content: a game
    /// with no content tree of its own still has textures, sounds and UI.
    pub fn from_static(bytes: &'static [u8], name: &str) -> Result<Archive> {
        let mut cursor = std::io::Cursor::new(bytes);
        let (data_offset, entries) = read_directory(&mut cursor, bytes.len() as u64, name)?;
        Ok(Archive {
            source: name.to_string(),
            data: Data::Static(bytes),
            data_offset,
            entries,
        })
    }

    /// Where the archive came from: a file's path, or a name given to one
    /// compiled in.
    pub fn source(&self) -> &str {
        &self.source
    }
    /// Every file in it, sorted by path.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
    /// How many files it holds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn find(&self, vpath: &str) -> Option<&Entry> {
        // Entries are stored folded, so the lookup folds too: the module
        // promises `Maps/X` and `maps/x` are the same file whichever way in.
        let folded = key(vpath)?;
        let i = self
            .entries
            .binary_search_by(|e| e.path.as_str().cmp(&folded))
            .ok()?;
        Some(&self.entries[i])
    }

    /// Whether it has a file at `vpath`, however that is capitalised.
    pub fn contains(&self, vpath: &str) -> bool {
        self.find(vpath).is_some()
    }

    /// Read one file out of the archive, verifying its checksum.
    pub fn read(&self, vpath: &str) -> Result<Option<Vec<u8>>> {
        let Some(entry) = self.find(vpath) else {
            return Ok(None);
        };
        let buf = match &self.data {
            Data::File(file) => {
                // A panic on another thread mid-read leaves the handle
                // usable; the next seek puts it right.
                let mut file = file.lock().unwrap_or_else(|e| e.into_inner());
                let io = |source| ArchiveError::Io {
                    path: self.source.clone(),
                    source,
                };
                file.seek(SeekFrom::Start(self.data_offset + entry.offset))
                    .map_err(io)?;
                let mut buf = vec![0u8; entry.size as usize];
                file.read_exact(&mut buf).map_err(io)?;
                buf
            }
            Data::Static(bytes) => {
                // The directory was checked against the length when it was
                // read, so the range is inside the bytes.
                let at = (self.data_offset + entry.offset) as usize;
                bytes[at..at + entry.size as usize].to_vec()
            }
        };
        if crc32(&buf) != entry.crc {
            return Err(ArchiveError::ChecksumMismatch {
                archive: self.source.clone(),
                entry: vpath.to_string(),
            });
        }
        Ok(Some(buf))
    }

    /// Entries under `dir`, optionally filtered by extension.
    ///
    /// Entries are stored folded, so `dir` and `ext` are folded to match:
    /// `list("Materials", Some("KMAT"))` finds what `read` would.
    pub fn list(&self, dir: &str, ext: Option<&str>) -> Vec<String> {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{}/", dir.to_lowercase())
        };
        let ext = ext.map(str::to_lowercase);
        let ext = ext.as_deref();
        self.entries
            .iter()
            .filter(|e| e.path.starts_with(&prefix))
            .filter(|e| match ext {
                Some(ext) => e.path.rsplit('.').next() == Some(ext),
                None => true,
            })
            .map(|e| e.path.clone())
            .collect()
    }
}

/// Builds a `.vault` archive.
///
/// Contents are staged in memory keyed by normalised path, which gets
/// deduplication and deterministic ordering for free: two calls with the same
/// path collapse, and the output byte-for-byte reproduces across runs.
#[derive(Default)]
pub struct ArchiveBuilder {
    files: BTreeMap<String, Vec<u8>>,
}

impl ArchiveBuilder {
    /// A builder with nothing staged.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stage a file. A repeated path replaces the earlier content.
    pub fn add(&mut self, vpath: &str, data: Vec<u8>) -> Result<()> {
        let key = key(vpath).ok_or_else(|| ArchiveError::BadPath(vpath.to_string()))?;
        // The directory records a path's length in two bytes.
        if key.len() > u16::MAX as usize {
            return Err(ArchiveError::BadPath(vpath.to_string()));
        }
        self.files.insert(key, data);
        Ok(())
    }

    /// Stage a file from disk under the given virtual path.
    pub fn add_file(&mut self, vpath: &str, disk: &Path) -> Result<()> {
        let data = std::fs::read(disk).map_err(|source| ArchiveError::Io {
            path: disk.display().to_string(),
            source,
        })?;
        self.add(vpath, data)
    }

    /// How many files are staged.
    pub fn len(&self) -> usize {
        self.files.len()
    }
    /// Whether none are.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
    /// The staged paths, sorted.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(|s| s.as_str())
    }

    /// Write the archive out.
    ///
    /// To a scratch file beside it first, renamed over it only once it is
    /// whole: a pack cancelled half way would otherwise leave a truncated
    /// archive newer than everything in it, which a build would take for up
    /// to date.
    pub fn write(&self, out: &Path) -> Result<u64> {
        let file_name = out
            .file_name()
            .map_or_else(|| "archive".into(), |n| n.to_string_lossy().into_owned());
        let tmp = out.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));
        let written = self.write_to(&tmp, out);
        match written {
            Ok(size) => std::fs::rename(&tmp, out)
                .map(|()| size)
                .map_err(|source| ArchiveError::Io {
                    path: out.display().to_string(),
                    source,
                })
                .inspect_err(|_| {
                    let _ = std::fs::remove_file(&tmp);
                }),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e)
            }
        }
    }

    fn write_to(&self, path: &Path, out: &Path) -> Result<u64> {
        let name = out.display().to_string();
        let io = |source| ArchiveError::Io {
            path: name.clone(),
            source,
        };
        let file = File::create(path).map_err(io)?;
        let mut w = BufWriter::new(file);

        // Lay out the data blob first so the directory can record real offsets.
        let mut tree = Vec::new();
        let mut offset = 0u64;
        for (path, data) in &self.files {
            tree.extend_from_slice(&(path.len() as u16).to_le_bytes());
            tree.extend_from_slice(path.as_bytes());
            tree.extend_from_slice(&crc32(data).to_le_bytes());
            tree.extend_from_slice(&offset.to_le_bytes());
            tree.extend_from_slice(&(data.len() as u64).to_le_bytes());
            offset += data.len() as u64;
        }
        let data_size = offset;
        let data_offset = HEADER_SIZE + tree.len() as u64;
        if tree.len() > u32::MAX as usize {
            return Err(ArchiveError::Malformed {
                path: name,
                detail: format!("directory of {} bytes does not fit the format", tree.len()),
            });
        }

        let mut header = Vec::with_capacity(HEADER_SIZE as usize);
        header.extend_from_slice(&MAGIC);
        header.extend_from_slice(&VERSION.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes()); // flags, reserved
        header.extend_from_slice(&(self.files.len() as u32).to_le_bytes());
        header.extend_from_slice(&(tree.len() as u32).to_le_bytes());
        header.extend_from_slice(&data_offset.to_le_bytes());
        header.extend_from_slice(&data_size.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes()); // pad to 40
        debug_assert_eq!(header.len() as u64, HEADER_SIZE);

        w.write_all(&header).map_err(io)?;
        w.write_all(&tree).map_err(io)?;
        for data in self.files.values() {
            w.write_all(data).map_err(io)?;
        }
        w.flush().map_err(io)?;
        w.get_ref().sync_all().map_err(io)?;
        Ok(data_offset + data_size)
    }
}

/// CRC-32 (IEEE), computed with a lazily built table.
pub fn crc32(data: &[u8]) -> u32 {
    use std::sync::OnceLock;
    static TABLE: OnceLock<[u32; 256]> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *slot = c;
        }
        t
    });
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = table[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("kerosenevault-{}-{name}", std::process::id()));
        p
    }

    #[test]
    fn crc32_matches_known_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn an_archive_in_memory_reads_the_same_as_one_on_disk() {
        let out = tmp("static.vault");
        let mut b = ArchiveBuilder::new();
        b.add("materials/dev/grid.kmat", b"shader { }".to_vec())
            .unwrap();
        b.add("sound/a.kaud", vec![3u8; 999]).unwrap();
        b.write(&out).unwrap();
        let bytes: &'static [u8] = Box::leak(std::fs::read(&out).unwrap().into_boxed_slice());

        let a = Archive::from_static(bytes, "base").unwrap();
        assert_eq!(a.source(), "base");
        assert_eq!(a.len(), 2);
        assert_eq!(
            a.read("Materials/Dev/Grid.kmat").unwrap().unwrap(),
            b"shader { }"
        );
        assert_eq!(a.read("sound/a.kaud").unwrap().unwrap(), vec![3u8; 999]);
        assert!(a.read("nope").unwrap().is_none());
        assert!(Archive::from_static(&bytes[..20], "cut").is_err());
        let _ = std::fs::remove_file(out);
    }

    #[test]
    fn round_trips_content() {
        let out = tmp("roundtrip.vault");
        let mut b = ArchiveBuilder::new();
        b.add("materials/dev/grid.kmat", b"shader { }".to_vec())
            .unwrap();
        b.add(r"Maps\Kerosene_Room.kscene_c", vec![7u8; 5000])
            .unwrap();
        b.write(&out).unwrap();

        let a = Archive::open(&out).unwrap();
        assert_eq!(a.len(), 2);
        assert_eq!(
            a.read("materials/dev/grid.kmat").unwrap().unwrap(),
            b"shader { }"
        );
        // Path was normalised on the way in, so it reads back lowercase.
        assert_eq!(
            a.read("maps/kerosene_room.kscene_c")
                .unwrap()
                .unwrap()
                .len(),
            5000
        );
        assert!(a.read("nothing/here").unwrap().is_none());
        // And however the name is capitalised on the way out.
        assert!(a.read("Maps/Kerosene_Room.kscene_c").unwrap().is_some());
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn output_is_byte_for_byte_reproducible() {
        // Insertion order must not leak into the file; reproducible builds of
        // content archives matter for patching and for diffing releases.
        let (p1, p2) = (tmp("repro-a.vault"), tmp("repro-b.vault"));
        let mut a = ArchiveBuilder::new();
        a.add("b.txt", b"bbb".to_vec()).unwrap();
        a.add("a.txt", b"aaa".to_vec()).unwrap();
        a.write(&p1).unwrap();
        let mut b = ArchiveBuilder::new();
        b.add("a.txt", b"aaa".to_vec()).unwrap();
        b.add("b.txt", b"bbb".to_vec()).unwrap();
        b.write(&p2).unwrap();
        assert_eq!(std::fs::read(&p1).unwrap(), std::fs::read(&p2).unwrap());
        let _ = std::fs::remove_file(&p1);
        let _ = std::fs::remove_file(&p2);
    }

    #[test]
    fn corruption_is_caught_on_read() {
        let out = tmp("corrupt.vault");
        let mut b = ArchiveBuilder::new();
        b.add("a.txt", b"the original bytes".to_vec()).unwrap();
        b.write(&out).unwrap();

        // Flip a byte in the data blob.
        let mut bytes = std::fs::read(&out).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        std::fs::write(&out, &bytes).unwrap();

        let a = Archive::open(&out).unwrap();
        assert!(matches!(
            a.read("a.txt"),
            Err(ArchiveError::ChecksumMismatch { .. })
        ));
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn garbage_is_rejected_rather_than_read() {
        let out = tmp("garbage.vault");
        std::fs::write(&out, b"this is definitely not an archive at all!!").unwrap();
        assert!(matches!(
            Archive::open(&out),
            Err(ArchiveError::BadMagic { .. })
        ));
        std::fs::write(&out, b"tiny").unwrap();
        assert!(matches!(
            Archive::open(&out),
            Err(ArchiveError::Malformed { .. })
        ));
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn truncated_archive_is_rejected() {
        let out = tmp("trunc.vault");
        let mut b = ArchiveBuilder::new();
        b.add("a.txt", vec![1u8; 4096]).unwrap();
        b.write(&out).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        std::fs::write(&out, &bytes[..bytes.len() / 2]).unwrap();
        assert!(Archive::open(&out).is_err());
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn listing_filters_by_directory_and_extension() {
        let out = tmp("list.vault");
        let mut b = ArchiveBuilder::new();
        b.add("materials/a.kmat", b"1".to_vec()).unwrap();
        b.add("materials/b.ktex", b"2".to_vec()).unwrap();
        b.add("maps/c.kscene_c", b"3".to_vec()).unwrap();
        b.write(&out).unwrap();
        let a = Archive::open(&out).unwrap();
        assert_eq!(a.list("materials", None).len(), 2);
        assert_eq!(a.list("materials", Some("kmat")), vec!["materials/a.kmat"]);
        assert_eq!(a.list("", None).len(), 3);
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn traversal_paths_are_refused_at_build_time() {
        let mut b = ArchiveBuilder::new();
        assert!(matches!(
            b.add("../escape.txt", vec![]),
            Err(ArchiveError::BadPath(_))
        ));
    }

    #[test]
    fn empty_archive_is_valid() {
        let out = tmp("empty.vault");
        ArchiveBuilder::new().write(&out).unwrap();
        let a = Archive::open(&out).unwrap();
        assert!(a.is_empty());
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn a_header_claiming_a_huge_tree_is_rejected_before_allocation() {
        let out = tmp("hugetree.vault");
        let mut b = ArchiveBuilder::new();
        b.add("a.txt", b"x".to_vec()).unwrap();
        b.write(&out).unwrap();
        let mut bytes = std::fs::read(&out).unwrap();
        bytes[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(&out, &bytes).unwrap();
        assert!(matches!(
            Archive::open(&out),
            Err(ArchiveError::Malformed { .. })
        ));
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn an_entry_that_climbs_out_of_the_tree_is_rejected() {
        // Hand-build a directory whose one entry is `../evil`: the writer
        // would never produce it, and the reader must not believe it.
        let out = tmp("climb.vault");
        let epath = b"../evil";
        let data = b"boo";
        let mut tree = Vec::new();
        tree.extend_from_slice(&(epath.len() as u16).to_le_bytes());
        tree.extend_from_slice(epath);
        tree.extend_from_slice(&crc32(data).to_le_bytes());
        tree.extend_from_slice(&0u64.to_le_bytes());
        tree.extend_from_slice(&(data.len() as u64).to_le_bytes());
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&MAGIC);
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&(tree.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(HEADER_SIZE + tree.len() as u64).to_le_bytes());
        bytes.extend_from_slice(&(data.len() as u64).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&tree);
        bytes.extend_from_slice(data);
        std::fs::write(&out, &bytes).unwrap();
        assert!(matches!(
            Archive::open(&out),
            Err(ArchiveError::Malformed { .. })
        ));
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn a_header_claiming_more_entries_than_its_tree_holds_is_refused() {
        let out = tmp("count.vault");
        let mut b = ArchiveBuilder::new();
        b.add("a.kmat", b"x".to_vec()).unwrap();
        b.write(&out).unwrap();
        let mut bytes = std::fs::read(&out).unwrap();
        // entry_count: after magic, version and flags.
        bytes[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        let bytes: &'static [u8] = Box::leak(bytes.into_boxed_slice());
        let Err(err) = Archive::from_static(bytes, "count") else {
            panic!("an impossible entry count was accepted");
        };
        assert!(err.to_string().contains("entries"), "{err}");
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn writing_leaves_no_scratch_file_behind() {
        let out = tmp("atomic.vault");
        let mut b = ArchiveBuilder::new();
        b.add("a.kmat", b"x".to_vec()).unwrap();
        b.write(&out).unwrap();
        b.write(&out).unwrap();
        let dir = out.parent().unwrap();
        let name = out.file_name().unwrap().to_string_lossy().into_owned();
        let leftovers = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(&format!(".{name}"))
            })
            .count();
        assert_eq!(leftovers, 0);
        assert_eq!(Archive::open(&out).unwrap().len(), 1);
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn listing_ignores_case_like_reading_does() {
        let out = tmp("case.vault");
        let mut b = ArchiveBuilder::new();
        b.add("materials/dev/grid.kmat", b"x".to_vec()).unwrap();
        b.write(&out).unwrap();
        let a = Archive::open(&out).unwrap();
        assert_eq!(
            a.list("Materials", Some("KMAT")),
            vec!["materials/dev/grid.kmat"]
        );
        let _ = std::fs::remove_file(&out);
    }
}
