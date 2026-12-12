//! Measuring an NTFS drive from its file table.
//!
//! NTFS keeps one record per file in a table of its own, with the file's
//! names, the folder each name is in and its sizes. Reading that table gives
//! the whole drive in one pass, where the walk in `scan.rs` opens every
//! folder.
//!
//! Windows hands the raw drive only to an administrator. When Estiba runs
//! without those rights it starts a second copy of itself that asks for them,
//! reads the table and sends what it found down a pipe. That copy sends names
//! and sizes and never the bytes of a file: small files live inside the table.

use std::{
    collections::VecDeque,
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    os::windows::ffi::OsStrExt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Instant, SystemTime},
};

use rayon::prelude::*;
use smallvec::SmallVec;
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_BROKEN_PIPE, ERROR_CANCELLED, ERROR_IO_PENDING,
            ERROR_PIPE_CONNECTED, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Storage::FileSystem::{
            FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_INBOUND, ReadFile,
        },
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            },
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId,
                PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
            },
            Threading::{CreateEventW, GetProcessId, WaitForMultipleObjects},
        },
        UI::{
            Shell::{
                SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
                ShellExecuteExW,
            },
            WindowsAndMessaging::SW_HIDE,
        },
    },
    core::{PCWSTR, w},
};

use crate::{
    lang::{t, tf},
    listing,
    scan::{self, Folder, Progress, RawFile, Scan},
};

/// The first argument of the copy that reads the table for another.
const READER: &str = "--file-table";
const PIPE_PREFIX: &str = r"\\.\pipe\estiba-file-table-";
/// What the copy sends first, ahead of the number of records.
const GREETING: &[u8; 8] = b"ESTIBA\x01\n";
/// The last byte the copy sends. Without it, the table was cut short.
const DONE: u8 = 0;

/// A file's number in the table is the low forty-eight bits of a reference
/// to it. The rest counts how often the number was given out.
const NUMBER: u64 = (1 << 48) - 1;
const ROOT_FOLDER: u32 = 5;
/// The table's first records are NTFS's own files, which no listing shows.
const FIRST_USER_FILE: u32 = 16;
/// Read at once. A whole number of clusters and of records, both of which
/// are powers of two.
const CHUNK: usize = 4 << 20;

const STANDARD_INFORMATION: u32 = 0x10;
const ATTRIBUTE_LIST: u32 = 0x20;
const FILE_NAME: u32 = 0x30;
const DATA: u32 = 0x80;
const REPARSE_POINT: u32 = 0xC0;
const END: u32 = 0xFFFF_FFFF;
/// The name with eight letters and three that DOS programs see: a second
/// name for the same place, not a hard link.
const DOS_NAME: u8 = 2;
const COMPRESSED_OR_SPARSE: u16 = 0x8001;
/// Where Windows keeps a file it compressed itself, as it does with its own
/// programs. The file's plain data then takes no room at all.
const WINDOWS_COMPRESSED: &str = "WofCompressedData";

pub enum Failed {
    /// The user did not give administrator rights.
    Declined,
    Unreadable(io::Error),
}

impl From<io::Error> for Failed {
    fn from(error: io::Error) -> Self {
        Failed::Unreadable(error)
    }
}

fn bad(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

/// A name has at most 255 letters as NTFS stores them, and none of them
/// takes more than three bytes the way Rust does.
const NAME_BYTES: usize = 255 * 3;

/// A name from its letters, in one piece of memory: a drive has millions.
fn name_of(letters: impl Iterator<Item = u16>) -> Arc<str> {
    let mut bytes = [0u8; NAME_BYTES];
    let mut length = 0;
    for letter in char::decode_utf16(letters) {
        let letter = letter.unwrap_or(char::REPLACEMENT_CHARACTER);
        if length + letter.len_utf8() > bytes.len() {
            break;
        }
        length += letter.encode_utf8(&mut bytes[length..]).len();
    }
    std::str::from_utf8(&bytes[..length])
        .unwrap_or_default()
        .into()
}

/// The letters of a name as NTFS stores them.
fn utf16(bytes: &[u8]) -> impl Iterator<Item = u16> {
    let (units, _) = bytes.as_chunks::<2>();
    units.iter().map(|&unit| u16::from_le_bytes(unit))
}

/// The sizes everything else on the drive is counted in.
#[derive(Debug, PartialEq)]
struct Geometry {
    cluster: u64,
    record: usize,
    /// The cluster the file table starts at.
    table: u64,
}

fn geometry(boot: &[u8]) -> Option<Geometry> {
    if boot.get(3..11)? != b"NTFS    " {
        return None;
    }
    let sector = u64::from(u16_at(boot, 0x0B)?);
    // Above 128 the byte is the negative of a power of two.
    let sectors = match *boot.get(0x0D)? {
        count @ 1..=128 => u64::from(count),
        power @ 225..=255 => 1u64 << (256 - u32::from(power)),
        _ => return None,
    };
    let cluster = sector.checked_mul(sectors)?;
    // The same goes for the size of a record, which is often smaller than
    // a cluster.
    let record = match *boot.get(0x40)? as i8 {
        clusters @ 1.. => cluster.checked_mul(clusters as u64)?,
        power @ -31..=-9 => 1u64 << power.unsigned_abs(),
        _ => return None,
    };
    let sane = sector.is_power_of_two()
        && (512..=4096).contains(&sector)
        && cluster.is_power_of_two()
        && cluster <= CHUNK as u64
        && record.is_power_of_two()
        && record <= CHUNK as u64;
    sane.then_some(Geometry {
        cluster,
        record: record as usize,
        table: u64_at(boot, 0x30)?,
    })
}

/// A stretch of clusters that holds part of a file.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    /// `None` for a stretch that was never written and takes no room.
    start: Option<u64>,
    clusters: u64,
}

/// Reads where a file's data is from the list NTFS keeps in its record.
fn runs(mut bytes: &[u8]) -> Option<Vec<Run>> {
    let mut found = Vec::new();
    let mut at = 0i64;
    while let Some(&header) = bytes.first() {
        if header == 0 {
            break;
        }
        let length_bytes = usize::from(header & 0x0F);
        let start_bytes = usize::from(header >> 4);
        if length_bytes == 0 || length_bytes > 8 || start_bytes > 8 {
            return None;
        }
        let length = bytes.get(1..1 + length_bytes)?;
        let start = bytes.get(1 + length_bytes..1 + length_bytes + start_bytes)?;
        let mut clusters = [0u8; 8];
        clusters[..length_bytes].copy_from_slice(length);
        // Each start is counted from the one before, and may go backwards.
        let start = if start.is_empty() {
            None
        } else {
            let negative = start[start_bytes - 1] & 0x80 != 0;
            let mut step = [if negative { 0xFF } else { 0 }; 8];
            step[..start_bytes].copy_from_slice(start);
            at = at.checked_add(i64::from_le_bytes(step))?;
            Some(u64::try_from(at).ok()?)
        };
        found.push(Run {
            start,
            clusters: u64::from_le_bytes(clusters),
        });
        bytes = &bytes[1 + length_bytes + start_bytes..];
    }
    Some(found)
}

/// NTFS swaps the last two bytes of every 512 of a record for a check number
/// when it writes it, to tell when only part of it reached the disk. Puts
/// the bytes back. False for what is not a whole record.
fn mend(record: &mut [u8]) -> bool {
    if record.get(..4) != Some(b"FILE") {
        return false;
    }
    let (Some(at), Some(count)) = (u16_at(record, 4), u16_at(record, 6)) else {
        return false;
    };
    let (at, count) = (usize::from(at), usize::from(count));
    if count == 0 || (count - 1) * 512 > record.len() || at + count * 2 > record.len() {
        return false;
    }
    let check = [record[at], record[at + 1]];
    for part in 1..count {
        let end = part * 512;
        if record[end - 2..end] != check {
            return false;
        }
        let kept = [record[at + part * 2], record[at + part * 2 + 1]];
        record[end - 2..end].copy_from_slice(&kept);
    }
    true
}

/// One of the things a record says about its file.
struct Attribute<'a> {
    kind: u32,
    bytes: &'a [u8],
}

impl<'a> Attribute<'a> {
    fn is_named(&self, name: &str) -> bool {
        let (Some(&units), Some(at)) = (self.bytes.get(9), u16_at(self.bytes, 0x0A)) else {
            return false;
        };
        let at = usize::from(at);
        let Some(stored) = self.bytes.get(at..at + usize::from(units) * 2) else {
            return false;
        };
        utf16(stored).eq(name.encode_utf16())
    }

    /// What it holds, when that is kept inside the record.
    fn inside(&self) -> Option<&'a [u8]> {
        if *self.bytes.get(8)? != 0 {
            return None;
        }
        let length = u32_at(self.bytes, 0x10)? as usize;
        let at = usize::from(u16_at(self.bytes, 0x14)?);
        self.bytes.get(at..at.checked_add(length)?)
    }

    /// Where what it holds is, when that is kept outside the record: the
    /// cluster of the file this part starts at, and the stretches.
    fn outside(&self) -> Option<(u64, Vec<Run>)> {
        if *self.bytes.get(8)? == 0 {
            return None;
        }
        let first = u64_at(self.bytes, 0x10)?;
        let at = usize::from(u16_at(self.bytes, 0x20)?);
        Some((first, runs(self.bytes.get(at..)?)?))
    }

    /// The size of what it holds and the room that takes on disk, as a
    /// listing of the folder gives them. `None` for a later part of data
    /// that is spread over several records: the first part has the sizes.
    fn sizes(&self) -> Option<(u64, u64)> {
        if let Some(inside) = self.inside() {
            let size = inside.len() as u64;
            return Some((size, size.next_multiple_of(8)));
        }
        if u64_at(self.bytes, 0x10)? != 0 {
            return None;
        }
        let size = u64_at(self.bytes, 0x30)?;
        let squeezed = u16_at(self.bytes, 0x0C)? & COMPRESSED_OR_SPARSE != 0
            && u16_at(self.bytes, 0x20)? >= 0x48;
        let taken = u64_at(self.bytes, if squeezed { 0x40 } else { 0x28 })?;
        Some((size, taken))
    }
}

fn attributes(record: &[u8]) -> impl Iterator<Item = Attribute<'_>> {
    let used = u32_at(record, 0x18).map_or(0, |used| (used as usize).min(record.len()));
    let mut at = u16_at(record, 0x14).map_or(used, usize::from);
    std::iter::from_fn(move || {
        let kind = u32_at(record, at)?;
        let length = u32_at(record, at + 4)? as usize;
        if kind == END || length < 0x18 || at.checked_add(length)? > used {
            return None;
        }
        let bytes = &record[at..at + length];
        at += length;
        Some(Attribute { kind, bytes })
    })
}

/// What one record of the table says about a file.
#[derive(Debug, Default, PartialEq)]
struct Seen {
    /// A reference to the file it is about.
    file: u64,
    /// False for a record that carries on from the file's first, which a
    /// file with many names or many pieces needs.
    first: bool,
    is_dir: bool,
    /// A symlink, a junction or a mounted volume. What it points at is
    /// counted where it really is.
    stands_for_another: bool,
    /// In the units Windows counts time in.
    modified: Option<i64>,
    /// The size of the file and the room it takes on disk.
    data: Option<(u64, u64)>,
    /// Room on disk on top of that.
    more: u64,
    /// The folder each of its names is in, and the name.
    names: SmallVec<[(u64, Arc<str>); 1]>,
}

/// Reads a record that [`mend`] put right. `None` when it is free or has
/// nothing to say.
fn read_record(record: &[u8], number: u64) -> Option<Seen> {
    let flags = u16_at(record, 0x16)?;
    if flags & 1 == 0 {
        return None;
    }
    let belongs_to = u64_at(record, 0x20)?;
    let first = belongs_to & NUMBER == 0;
    let mut seen = Seen {
        file: if first {
            number | u64::from(u16_at(record, 0x10)?) << 48
        } else {
            belongs_to
        },
        first,
        is_dir: first && flags & 2 != 0,
        ..Seen::default()
    };
    for attribute in attributes(record) {
        match attribute.kind {
            STANDARD_INFORMATION => {
                let ticks = attribute.inside().and_then(|inside| u64_at(inside, 8));
                seen.modified = ticks.map(|ticks| ticks as i64);
            }
            FILE_NAME => {
                let Some(inside) = attribute.inside() else {
                    continue;
                };
                let (Some(folder), Some(&units), Some(&kind)) =
                    (u64_at(inside, 0), inside.get(0x40), inside.get(0x41))
                else {
                    continue;
                };
                let Some(name) = inside.get(0x42..0x42 + usize::from(units) * 2) else {
                    continue;
                };
                if kind != DOS_NAME {
                    seen.names.push((folder, name_of(utf16(name))));
                }
            }
            DATA if attribute.is_named("") => {
                if let Some(sizes) = attribute.sizes() {
                    seen.data = Some(sizes);
                }
            }
            DATA if attribute.is_named(WINDOWS_COMPRESSED) => {
                seen.more += attribute.sizes().map_or(0, |(_, taken)| taken);
            }
            REPARSE_POINT => {
                // A tag too long to sit in the record is not one Windows
                // sets, so it is taken for a link.
                let tag = attribute.inside().and_then(|inside| u32_at(inside, 0));
                seen.stands_for_another =
                    tag.is_none_or(|tag| tag & listing::NAME_SURROGATE != 0 || tag == 0);
            }
            _ => {}
        }
    }
    let says_something = first
        || seen.stands_for_another
        || seen.data.is_some()
        || seen.more > 0
        || !seen.names.is_empty();
    says_something.then_some(seen)
}

/// Fills `into` from `at` bytes into a file whose data is at `pieces`. Both
/// the place and the length are whole clusters.
fn read_pieces<S: Read + Seek>(
    drive: &mut S,
    pieces: &[Run],
    cluster: u64,
    mut at: u64,
    mut into: &mut [u8],
) -> io::Result<()> {
    let mut before = 0u64;
    for piece in pieces {
        if into.is_empty() {
            break;
        }
        let length = piece
            .clusters
            .checked_mul(cluster)
            .ok_or(bad("a piece of the file table is too long"))?;
        let end = before.saturating_add(length);
        if at < end {
            let skip = at - before;
            let take = (length - skip).min(into.len() as u64) as usize;
            let (now, later) = into.split_at_mut(take);
            match piece.start {
                Some(start) => {
                    let place = start
                        .checked_mul(cluster)
                        .and_then(|place| place.checked_add(skip))
                        .ok_or(bad("a piece of the file table is out of reach"))?;
                    drive.seek(SeekFrom::Start(place))?;
                    drive.read_exact(now)?;
                }
                None => now.fill(0),
            }
            into = later;
            at += take as u64;
        }
        before = end;
    }
    if into.is_empty() {
        Ok(())
    } else {
        Err(bad("the file table ends early"))
    }
}

/// Where a drive's file table is.
struct Table {
    geometry: Geometry,
    pieces: Vec<Run>,
    /// How much of it NTFS has written.
    bytes: u64,
}

impl Table {
    fn open<S: Read + Seek>(drive: &mut S) -> io::Result<Table> {
        // Windows reads a drive in whole sectors only, and one is 512 bytes
        // or 4096.
        let mut boot = [0u8; 4096];
        drive.seek(SeekFrom::Start(0))?;
        drive.read_exact(&mut boot)?;
        let geometry = geometry(&boot).ok_or(bad("not an NTFS drive"))?;

        // The table's first record is about the table itself.
        let start = geometry
            .table
            .checked_mul(geometry.cluster)
            .ok_or(bad("the file table is out of reach"))?;
        let whole = geometry.record.next_multiple_of(geometry.cluster as usize);
        let mut own = vec![0u8; whole];
        drive.seek(SeekFrom::Start(start))?;
        drive.read_exact(&mut own)?;
        own.truncate(geometry.record);
        if !mend(&mut own) {
            return Err(bad("the file table does not start with itself"));
        }

        let mut table = Table {
            geometry,
            pieces: Vec::new(),
            bytes: 0,
        };
        let mut elsewhere = None;
        for attribute in attributes(&own) {
            match attribute.kind {
                DATA if attribute.is_named("") => {
                    let (first, pieces) = attribute
                        .outside()
                        .ok_or(bad("the file table has no place"))?;
                    if first != 0 || !table.pieces.is_empty() {
                        return Err(bad("the file table starts twice"));
                    }
                    let written = u64_at(attribute.bytes, 0x30).zip(u64_at(attribute.bytes, 0x38));
                    let (size, valid) = written.ok_or(bad("the file table has no size"))?;
                    table.pieces = pieces;
                    table.bytes = size.min(valid);
                }
                ATTRIBUTE_LIST => elsewhere = Some(attribute),
                _ => {}
            }
        }
        if table.pieces.is_empty() {
            return Err(bad("the file table has no place"));
        }
        // A table in very many pieces lists the later ones in further
        // records. NTFS keeps those inside the pieces that came before.
        if let Some(list) = elsewhere {
            let list = match list.inside() {
                Some(inside) => inside.to_vec(),
                None => {
                    let (_, pieces) = list.outside().ok_or(bad("an unreadable list"))?;
                    let size = u64_at(list.bytes, 0x30).ok_or(bad("an unreadable list"))?;
                    if size > CHUNK as u64 {
                        return Err(bad("an unreadable list"));
                    }
                    let whole = size.next_multiple_of(table.geometry.cluster);
                    let mut bytes = vec![0u8; whole as usize];
                    read_pieces(drive, &pieces, table.geometry.cluster, 0, &mut bytes)?;
                    bytes.truncate(size as usize);
                    bytes
                }
            };
            for (first, record) in later_parts(&list) {
                table.add_part(drive, first, record)?;
            }
        }
        let room: u64 = table.pieces.iter().map(|piece| piece.clusters).sum();
        if table.bytes > room.saturating_mul(table.geometry.cluster) {
            return Err(bad("the file table is longer than its room"));
        }
        Ok(table)
    }

    fn records(&self) -> u64 {
        self.bytes / self.geometry.record as u64
    }

    /// Adds the pieces that the record numbered `record` lists, which start
    /// `first` clusters into the table.
    fn add_part<S: Read + Seek>(
        &mut self,
        drive: &mut S,
        first: u64,
        record: u64,
    ) -> io::Result<()> {
        let have: u64 = self.pieces.iter().map(|piece| piece.clusters).sum();
        if first != have {
            return Err(bad("the file table has a gap"));
        }
        let cluster = self.geometry.cluster;
        let at = record
            .checked_mul(self.geometry.record as u64)
            .ok_or(bad("the file table is out of reach"))?;
        let from = at - at % cluster;
        let whole = (at - from + self.geometry.record as u64).next_multiple_of(cluster);
        let mut bytes = vec![0u8; whole as usize];
        read_pieces(drive, &self.pieces, cluster, from, &mut bytes)?;
        let part = &mut bytes[(at - from) as usize..][..self.geometry.record];
        if !mend(part) {
            return Err(bad("a part of the file table is torn"));
        }
        let more = attributes(part)
            .filter(|attribute| attribute.kind == DATA && attribute.is_named(""))
            .filter_map(|attribute| attribute.outside())
            .find(|&(starts, _)| starts == first)
            .ok_or(bad("a part of the file table is missing"))?;
        self.pieces.extend(more.1);
        Ok(())
    }

    /// Calls `each` with what every record in use says, in the order of the
    /// table. False when `cancel` stopped it.
    fn each<S: Read + Seek>(
        &self,
        drive: &mut S,
        cancel: &AtomicBool,
        mut each: impl FnMut(Seen),
    ) -> io::Result<bool> {
        let record = self.geometry.record;
        let mut buffer = vec![0u8; CHUNK];
        let mut at = 0u64;
        while at < self.bytes {
            if cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }
            let wanted = (self.bytes - at).min(CHUNK as u64) as usize;
            let whole = wanted.next_multiple_of(self.geometry.cluster as usize);
            let buffer = &mut buffer[..whole];
            read_pieces(drive, &self.pieces, self.geometry.cluster, at, buffer)?;
            let first = at / record as u64;
            let seen: Vec<Option<Seen>> = buffer[..wanted]
                .par_chunks_exact_mut(record)
                .enumerate()
                .map(|(index, bytes)| {
                    mend(bytes)
                        .then(|| read_record(bytes, first + index as u64))
                        .flatten()
                })
                .collect();
            seen.into_iter().flatten().for_each(&mut each);
            at += wanted as u64;
        }
        Ok(true)
    }
}

/// The parts of the table's own data that its list says are in other
/// records: the cluster of the table each starts at and the record it is
/// in, in the order of the table.
fn later_parts(mut list: &[u8]) -> Vec<(u64, u64)> {
    let mut parts = Vec::new();
    while let (Some(kind), Some(length)) = (u32_at(list, 0), u16_at(list, 4)) {
        let length = usize::from(length);
        if length < 0x1A || length > list.len() {
            break;
        }
        let unnamed = list[6] == 0;
        if let (DATA, true, Some(first), Some(record)) =
            (kind, unnamed, u64_at(list, 8), u64_at(list, 0x10))
            && first > 0
        {
            parts.push((first, record & NUMBER));
        }
        list = &list[length..];
    }
    parts.sort_unstable();
    parts
}

const FIRST: u8 = 1;
const IS_DIR: u8 = 2;
const STANDS_FOR_ANOTHER: u8 = 4;
const HAS_MODIFIED: u8 = 8;
const HAS_DATA: u8 = 16;
const HAS_MORE: u8 = 32;
/// Set in the first byte of everything but [`DONE`].
const RECORD: u8 = 128;

impl Seen {
    fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let mut flags = RECORD;
        for (flag, set) in [
            (FIRST, self.first),
            (IS_DIR, self.is_dir),
            (STANDS_FOR_ANOTHER, self.stands_for_another),
            (HAS_MODIFIED, self.modified.is_some()),
            (HAS_DATA, self.data.is_some()),
            (HAS_MORE, self.more > 0),
        ] {
            if set {
                flags |= flag;
            }
        }
        out.write_all(&[flags])?;
        out.write_all(&self.file.to_le_bytes())?;
        if let Some(modified) = self.modified {
            out.write_all(&modified.to_le_bytes())?;
        }
        if let Some((size, taken)) = self.data {
            out.write_all(&size.to_le_bytes())?;
            out.write_all(&taken.to_le_bytes())?;
        }
        if self.more > 0 {
            out.write_all(&self.more.to_le_bytes())?;
        }
        let names = &self.names[..self.names.len().min(255)];
        out.write_all(&[names.len() as u8])?;
        for (folder, name) in names {
            out.write_all(&folder.to_le_bytes())?;
            out.write_all(&(name.len() as u16).to_le_bytes())?;
            out.write_all(name.as_bytes())?;
        }
        Ok(())
    }

    /// `None` at the mark that ends what was sent.
    fn read(input: &mut impl Read) -> io::Result<Option<Seen>> {
        fn number<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
            let mut bytes = [0u8; N];
            input.read_exact(&mut bytes)?;
            Ok(bytes)
        }
        let [flags] = number(input)?;
        if flags == DONE {
            return Ok(None);
        }
        if flags & RECORD == 0 {
            return Err(bad("not what the reader of the file table sends"));
        }
        let mut seen = Seen {
            file: u64::from_le_bytes(number(input)?),
            first: flags & FIRST != 0,
            is_dir: flags & IS_DIR != 0,
            stands_for_another: flags & STANDS_FOR_ANOTHER != 0,
            ..Seen::default()
        };
        if flags & HAS_MODIFIED != 0 {
            seen.modified = Some(i64::from_le_bytes(number(input)?));
        }
        if flags & HAS_DATA != 0 {
            let size = u64::from_le_bytes(number(input)?);
            seen.data = Some((size, u64::from_le_bytes(number(input)?)));
        }
        if flags & HAS_MORE != 0 {
            seen.more = u64::from_le_bytes(number(input)?);
        }
        let [names] = number(input)?;
        for _ in 0..names {
            let folder = u64::from_le_bytes(number(input)?);
            let mut name = [0u8; NAME_BYTES];
            let length = usize::from(u16::from_le_bytes(number(input)?));
            let name = name.get_mut(..length).ok_or(bad("a name too long"))?;
            input.read_exact(name)?;
            seen.names
                .push((folder, String::from_utf8_lossy(name).as_ref().into()));
        }
        Ok(Some(seen))
    }
}

const KNOWN: u8 = 1;
const PLACED: u8 = 8;

#[derive(Clone, Default)]
struct Entry {
    modified: i64,
    size: u64,
    taken: u64,
    /// How often its number was given out, which a name's reference to its
    /// folder has to match.
    uses: u16,
    /// [`KNOWN`], [`IS_DIR`], [`STANDS_FOR_ANOTHER`] and [`PLACED`].
    flags: u8,
    names: u8,
}

struct Name {
    file: u32,
    folder: u32,
    folder_uses: u16,
    name: Arc<str>,
}

/// Everything the table said, by file.
struct Files {
    /// By number in the table.
    entries: Vec<Entry>,
    names: Vec<Name>,
}

impl Files {
    fn new(records: u64) -> io::Result<Files> {
        if records > u64::from(u32::MAX) {
            return Err(bad("more files than a scan can hold"));
        }
        Ok(Files {
            entries: vec![Entry::default(); records as usize],
            names: Vec::new(),
        })
    }

    fn add(&mut self, seen: Seen, progress: &Progress) {
        let number = seen.file & NUMBER;
        let Some(entry) = self.entries.get_mut(number as usize) else {
            return;
        };
        if seen.first {
            entry.uses = (seen.file >> 48) as u16;
            entry.flags |= KNOWN | if seen.is_dir { IS_DIR } else { 0 };
            if !seen.is_dir {
                progress.files.fetch_add(1, Ordering::Relaxed);
            }
        }
        if seen.stands_for_another {
            entry.flags |= STANDS_FOR_ANOTHER;
        }
        if let Some(modified) = seen.modified {
            entry.modified = modified;
        }
        if let Some((size, taken)) = seen.data {
            entry.size = size;
            entry.taken = entry.taken.saturating_add(taken);
            progress.bytes.fetch_add(size, Ordering::Relaxed);
        }
        entry.taken = entry.taken.saturating_add(seen.more);
        entry.names = entry.names.saturating_add(seen.names.len() as u8);
        for (folder, name) in seen.names {
            if folder & NUMBER <= u64::from(u32::MAX) {
                self.names.push(Name {
                    file: number as u32,
                    folder: (folder & NUMBER) as u32,
                    folder_uses: (folder >> 48) as u16,
                    name,
                });
            }
        }
    }

    /// The tree of what is in use, from the top folder down.
    fn scan(mut self, root: &Path, started: Instant) -> Option<Scan> {
        let top = self.entries.get(ROOT_FOLDER as usize)?;
        if top.flags & (KNOWN | IS_DIR) != KNOWN | IS_DIR {
            return None;
        }
        let top_modified = listing::time(top.modified);

        // The names by folder, each folder's in the order Windows lists it.
        // The first of a file's names in that order is the one its bytes are
        // counted under.
        self.names.par_sort_unstable_by(|a, b| {
            let by_folder = a.folder.cmp(&b.folder);
            let by_name = by_folder.then_with(|| listed_before(&a.name, &b.name));
            by_name.then_with(|| a.file.cmp(&b.file))
        });
        let mut starts = vec![0u32; self.entries.len() + 1];
        for name in &self.names {
            if let Some(count) = starts.get_mut(name.folder as usize + 1) {
                *count += 1;
            }
        }
        for folder in 1..starts.len() {
            starts[folder] += starts[folder - 1];
        }

        let mut folders: Vec<Folder> = Vec::new();
        let mut waiting = VecDeque::new();
        waiting.push_back((ROOT_FOLDER, scan::NO_PARENT, None));
        self.entries[ROOT_FOLDER as usize].flags |= PLACED;
        while let Some((folder, parent, name)) = waiting.pop_front() {
            let place = folders.len() as u32;
            let uses = self.entries[folder as usize].uses;
            let (from, to) = (starts[folder as usize], starts[folder as usize + 1]);
            let mut files = Vec::new();
            for name in &self.names[from as usize..to as usize] {
                let entry = &mut self.entries[name.file as usize];
                if name.file < FIRST_USER_FILE
                    || name.folder_uses != uses
                    || entry.flags & KNOWN == 0
                    || entry.flags & STANDS_FOR_ANOTHER != 0
                {
                    continue;
                }
                if entry.flags & IS_DIR != 0 {
                    if entry.flags & PLACED == 0 {
                        entry.flags |= PLACED;
                        waiting.push_back((name.file, place, Some(name)));
                    }
                    continue;
                }
                files.push(RawFile {
                    name: name.name.clone(),
                    size: entry.size,
                    allocated: entry.taken,
                    modified: listing::time(entry.modified),
                    id: if entry.names > 1 {
                        u64::from(name.file) | u64::from(entry.uses) << 48
                    } else {
                        0
                    },
                    linked: false,
                });
            }
            folders.push(match name {
                Some(name) => Folder {
                    parent,
                    name: name.name.clone(),
                    modified: listing::time(self.entries[folder as usize].modified),
                    files,
                },
                None => Folder {
                    parent,
                    name: root.to_string_lossy().into(),
                    modified: top_modified,
                    files,
                },
            });
        }
        scan::from_folders(root.to_path_buf(), folders, started)
    }
}

/// Close to the order NTFS keeps names in: by their letters, large and small
/// alike.
fn listed_before(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        let upper = |letter: u8| letter.to_ascii_uppercase();
        return a.bytes().map(upper).cmp(b.bytes().map(upper));
    }
    fn upper(letter: char) -> char {
        let mut upper = letter.to_uppercase();
        match (upper.next(), upper.next()) {
            (Some(one), None) => one,
            _ => letter,
        }
    }
    a.chars().map(upper).cmp(b.chars().map(upper))
}

/// Everything the table of `drive` says. `None` when it was cancelled.
fn gather<S: Read + Seek>(drive: &mut S, progress: &Progress) -> io::Result<Option<Files>> {
    let table = Table::open(drive)?;
    let mut files = Files::new(table.records())?;
    let whole = table.each(drive, &progress.cancel, |seen| files.add(seen, progress))?;
    Ok(whole.then_some(files))
}

/// Reads the table of `drive` and writes what it says to `out`.
fn send<S: Read + Seek>(drive: &mut S, mut out: impl Write) -> io::Result<()> {
    let table = Table::open(drive)?;
    out.write_all(GREETING)?;
    out.write_all(&table.records().to_le_bytes())?;
    // Stops the reading as soon as nobody listens.
    let stop = AtomicBool::new(false);
    let mut failed = None;
    table.each(drive, &stop, |seen| {
        if failed.is_none()
            && let Err(error) = seen.write(&mut out)
        {
            failed = Some(error);
            stop.store(true, Ordering::Relaxed);
        }
    })?;
    if let Some(error) = failed {
        return Err(error);
    }
    out.write_all(&[DONE])?;
    out.flush()
}

/// Takes in what [`send`] wrote. `None` when it was cancelled.
fn receive(input: &mut impl Read, progress: &Progress) -> io::Result<Option<Files>> {
    let mut greeting = [0u8; 16];
    input.read_exact(&mut greeting)?;
    if &greeting[..8] != GREETING {
        return Err(bad("not what the reader of the file table sends"));
    }
    let records = u64_at(&greeting, 8).unwrap_or_default();
    let mut files = Files::new(records)?;
    while let Some(seen) = Seen::read(input)? {
        if progress.cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        files.add(seen, progress);
    }
    Ok(Some(files))
}

fn now_reading(progress: &Progress, what: String) {
    if let Ok(mut current) = progress.current.lock() {
        *current = what;
    }
}

/// Measures the NTFS drive at `root` from its file table, asking for
/// administrator rights when Estiba has none. `Ok(None)` when it was
/// cancelled.
pub fn scan(root: &Path, progress: &Progress) -> Result<Option<Scan>, Failed> {
    let started = Instant::now();
    let letter = drive_letter(&root.as_os_str().to_string_lossy())
        .ok_or(bad("the file table is read for a whole drive"))?;
    let reading = tf!("The file table of {}:", letter);
    now_reading(progress, reading.clone());
    let files = match File::open(format!(r"\\.\{letter}:")) {
        Ok(mut drive) => gather(&mut drive, progress)?,
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            let name = format!(
                "{PIPE_PREFIX}{}-{:x}",
                std::process::id(),
                SystemTime::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos())
            );
            let pipe = Pipe::create(&name)?;
            now_reading(progress, t("Waiting for administrator rights").into());
            let reader = elevated(&format!("{READER} {letter}: {name}"))?;
            if !pipe.accept(&reader, &progress.cancel)? {
                return Ok(None);
            }
            now_reading(progress, reading);
            receive(&mut BufReader::with_capacity(1 << 20, pipe), progress)?
        }
        Err(error) => return Err(error.into()),
    };
    let Some(files) = files else {
        return Ok(None);
    };
    let mut scan = files
        .scan(root, started)
        .ok_or(bad("the file table has no top folder"))?;
    scan.from_table = true;
    Ok(Some(scan))
}

/// The letter of a drive written as `C:` or `C:\`.
fn drive_letter(drive: &str) -> Option<char> {
    let mut letters = drive.chars();
    let letter = letters.next().filter(char::is_ascii_alphabetic)?;
    matches!(letters.as_str(), ":" | r":\").then_some(letter.to_ascii_uppercase())
}

/// What the copy started with administrator rights does in place of opening
/// a window: its exit code. `None` when Estiba was started the usual way.
pub fn serve(mut arguments: impl Iterator<Item = OsString>) -> Option<i32> {
    if arguments.nth(1)? != READER {
        return None;
    }
    let sent = (|| {
        let drive = arguments.next()?.into_string().ok()?;
        let pipe = arguments.next()?.into_string().ok()?;
        // Started with rights the user gave for one thing: it opens nothing
        // but a drive and the pipe Estiba waits at.
        let letter = drive_letter(&drive)?;
        if !pipe.starts_with(PIPE_PREFIX) {
            return None;
        }
        let out = OpenOptions::new().write(true).open(&pipe).ok()?;
        let mut drive = File::open(format!(r"\\.\{letter}:")).ok()?;
        send(&mut drive, BufWriter::with_capacity(1 << 20, out)).ok()
    })();
    Some(if sent.is_some() { 0 } else { 1 })
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Starts another copy of Estiba with administrator rights, which makes
/// Windows ask the user for them.
fn elevated(arguments: &str) -> Result<Handle, Failed> {
    let program: Vec<u16> = std::env::current_exe()?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let arguments = wide(arguments);
    // On a thread of its own, since the shell wants COM set up its way.
    let start = || unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let mut start = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(program.as_ptr()),
            lpParameters: PCWSTR(arguments.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        let started = ShellExecuteExW(&mut start).map(|()| start.hProcess.0 as usize);
        if com.is_ok() {
            CoUninitialize();
        }
        started
    };
    let started = std::thread::scope(|scope| scope.spawn(start).join());
    match started {
        Ok(Ok(process)) if process != 0 => Ok(Handle(HANDLE(process as _))),
        Ok(Err(error)) if error.code() == ERROR_CANCELLED.to_hresult() => Err(Failed::Declined),
        Ok(Err(error)) => Err(Failed::Unreadable(error.into())),
        _ => Err(bad("the reader of the file table did not start").into()),
    }
}

/// The end of a pipe that the reader of the file table writes into.
struct Pipe {
    pipe: Handle,
    /// Set by Windows when what the pipe was asked for is done.
    done: Handle,
}

impl Pipe {
    fn create(name: &str) -> io::Result<Pipe> {
        let name = wide(name);
        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                1 << 20,
                0,
                None,
            )
        };
        if pipe.is_invalid() {
            return Err(io::Error::last_os_error());
        }
        let pipe = Handle(pipe);
        let done = Handle(unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?);
        Ok(Pipe { pipe, done })
    }

    fn waiting(&self) -> OVERLAPPED {
        OVERLAPPED {
            hEvent: self.done.0,
            ..Default::default()
        }
    }

    /// Waits for `reader` to open its end. False when `cancel` came first,
    /// and an error when the reader ended without opening it.
    fn accept(&self, reader: &Handle, cancel: &AtomicBool) -> io::Result<bool> {
        let mut waiting = self.waiting();
        let asked = unsafe { ConnectNamedPipe(self.pipe.0, Some(&mut waiting)) };
        let pending = match asked {
            Ok(()) => false,
            Err(error) if error.code() == ERROR_PIPE_CONNECTED.to_hresult() => false,
            Err(error) if error.code() == ERROR_IO_PENDING.to_hresult() => true,
            Err(error) => return Err(error.into()),
        };
        let woke = loop {
            if !pending {
                break WAIT_OBJECT_0;
            }
            let woke = unsafe { WaitForMultipleObjects(&[self.done.0, reader.0], false, 200) };
            if woke != WAIT_TIMEOUT || cancel.load(Ordering::Relaxed) {
                break woke;
            }
        };
        if woke != WAIT_OBJECT_0 {
            // Windows writes to `waiting` until the wait is called off.
            let mut moved = 0;
            unsafe {
                let _ = CancelIoEx(self.pipe.0, Some(&waiting));
                let _ = GetOverlappedResult(self.pipe.0, &waiting, &mut moved, true);
            }
            return if woke == WAIT_TIMEOUT {
                Ok(false)
            } else {
                Err(bad("the reader of the file table ended early"))
            };
        }
        let mut client = 0;
        unsafe { GetNamedPipeClientProcessId(self.pipe.0, &mut client) }?;
        // Zero when Windows will not say which process the reader is.
        let expected = unsafe { GetProcessId(reader.0) };
        if expected != 0 && client != expected {
            return Err(bad("something else opened the pipe"));
        }
        Ok(true)
    }
}

impl Read for Pipe {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let mut waiting = self.waiting();
        let length = into.len().min(u32::MAX as usize);
        let asked = unsafe {
            ReadFile(
                self.pipe.0,
                Some(&mut into[..length]),
                None,
                Some(&mut waiting),
            )
        };
        let mut moved = 0u32;
        let read = match asked {
            Err(error) if error.code() != ERROR_IO_PENDING.to_hresult() => Err(error),
            _ => unsafe { GetOverlappedResult(self.pipe.0, &waiting, &mut moved, true) },
        };
        match read {
            Ok(()) => Ok(moved as usize),
            // The other end was closed: there is no more.
            Err(error) if error.code() == ERROR_BROKEN_PIPE.to_hresult() => Ok(0),
            Err(error) => Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };

    const RECORD: usize = 1024;
    const IN_USE: u16 = 1;
    const FOLDER: u16 = 3;
    const WIN32: u8 = 1;

    fn reference(number: u64, uses: u16) -> u64 {
        number | u64::from(uses) << 48
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn padded(mut bytes: Vec<u8>) -> Vec<u8> {
        bytes.resize(bytes.len().next_multiple_of(8), 0);
        bytes
    }

    /// An attribute whose value is kept in the record.
    fn inside(kind: u32, name: &str, value: &[u8]) -> Vec<u8> {
        let name_bytes = utf16(name);
        let value_at = (0x18 + name_bytes.len()).next_multiple_of(8);
        let mut bytes = vec![0u8; value_at];
        bytes[8] = 0;
        bytes[9] = name.encode_utf16().count() as u8;
        bytes[0x0A..0x0C].copy_from_slice(&0x18u16.to_le_bytes());
        bytes[0x10..0x14].copy_from_slice(&(value.len() as u32).to_le_bytes());
        bytes[0x14..0x16].copy_from_slice(&(value_at as u16).to_le_bytes());
        bytes[0x18..0x18 + name_bytes.len()].copy_from_slice(&name_bytes);
        bytes.extend_from_slice(value);
        let mut bytes = padded(bytes);
        let length = bytes.len() as u32;
        bytes[0..4].copy_from_slice(&kind.to_le_bytes());
        bytes[4..8].copy_from_slice(&length.to_le_bytes());
        bytes
    }

    /// Where the data of an attribute kept outside the record is.
    struct Outside<'a> {
        name: &'a str,
        flags: u16,
        first: u64,
        /// Each stretch: how far its start is from the one before, and its
        /// length in clusters. No start for a hole.
        stretches: &'a [(Option<i64>, u64)],
        size: u64,
        room: u64,
        /// The room really taken, which a compressed or sparse file has.
        taken: Option<u64>,
    }

    fn outside(kind: u32, data: Outside) -> Vec<u8> {
        let name_bytes = utf16(data.name);
        let name_at = if data.taken.is_some() { 0x48 } else { 0x40 };
        let runs_at = (name_at + name_bytes.len()).next_multiple_of(8);
        let mut bytes = vec![0u8; runs_at];
        bytes[8] = 1;
        bytes[9] = data.name.encode_utf16().count() as u8;
        bytes[0x0A..0x0C].copy_from_slice(&(name_at as u16).to_le_bytes());
        bytes[0x0C..0x0E].copy_from_slice(&data.flags.to_le_bytes());
        bytes[0x10..0x18].copy_from_slice(&data.first.to_le_bytes());
        bytes[0x20..0x22].copy_from_slice(&(runs_at as u16).to_le_bytes());
        bytes[0x28..0x30].copy_from_slice(&data.room.to_le_bytes());
        bytes[0x30..0x38].copy_from_slice(&data.size.to_le_bytes());
        bytes[0x38..0x40].copy_from_slice(&data.size.to_le_bytes());
        if let Some(taken) = data.taken {
            bytes[0x40..0x48].copy_from_slice(&taken.to_le_bytes());
        }
        bytes[name_at..name_at + name_bytes.len()].copy_from_slice(&name_bytes);
        for &(step, clusters) in data.stretches {
            let step_bytes = if step.is_some() { 4 } else { 0 };
            bytes.push(step_bytes << 4 | 4);
            bytes.extend_from_slice(&(clusters as u32).to_le_bytes());
            if let Some(step) = step {
                bytes.extend_from_slice(&(step as i32).to_le_bytes());
            }
        }
        bytes.push(0);
        let mut bytes = padded(bytes);
        let length = bytes.len() as u32;
        bytes[0..4].copy_from_slice(&kind.to_le_bytes());
        bytes[4..8].copy_from_slice(&length.to_le_bytes());
        bytes
    }

    /// Plain data of `size` bytes kept outside the record.
    fn data(size: u64, room: u64) -> Vec<u8> {
        outside(
            DATA,
            Outside {
                name: "",
                flags: 0,
                first: 0,
                stretches: &[(Some(900), room / 4096)],
                size,
                room,
                taken: None,
            },
        )
    }

    fn name(folder: u64, name: &str, kind: u8) -> Vec<u8> {
        let mut value = vec![0u8; 0x42];
        value[0..8].copy_from_slice(&folder.to_le_bytes());
        value[0x40] = name.encode_utf16().count() as u8;
        value[0x41] = kind;
        value.extend(utf16(name));
        inside(FILE_NAME, "", &value)
    }

    fn modified(ticks: i64) -> Vec<u8> {
        let mut value = vec![0u8; 48];
        value[8..16].copy_from_slice(&ticks.to_le_bytes());
        inside(STANDARD_INFORMATION, "", &value)
    }

    /// A record as NTFS writes it, with the last bytes of each half swapped
    /// for the check number.
    fn record(flags: u16, uses: u16, belongs_to: u64, attributes: &[Vec<u8>]) -> Vec<u8> {
        let mut bytes = vec![0u8; RECORD];
        bytes[0..4].copy_from_slice(b"FILE");
        bytes[4..6].copy_from_slice(&0x30u16.to_le_bytes());
        bytes[6..8].copy_from_slice(&3u16.to_le_bytes());
        bytes[0x10..0x12].copy_from_slice(&uses.to_le_bytes());
        bytes[0x14..0x16].copy_from_slice(&0x38u16.to_le_bytes());
        bytes[0x16..0x18].copy_from_slice(&flags.to_le_bytes());
        bytes[0x20..0x28].copy_from_slice(&belongs_to.to_le_bytes());
        let mut at = 0x38;
        for attribute in attributes {
            bytes[at..at + attribute.len()].copy_from_slice(attribute);
            at += attribute.len();
        }
        bytes[at..at + 4].copy_from_slice(&END.to_le_bytes());
        bytes[0x18..0x1C].copy_from_slice(&(at as u32 + 8).to_le_bytes());
        bytes[0x30..0x32].copy_from_slice(&[0xAB, 0xCD]);
        for part in 1..3 {
            let end = part * 512;
            let kept = [bytes[end - 2], bytes[end - 1]];
            bytes[0x30 + part * 2..0x32 + part * 2].copy_from_slice(&kept);
            bytes[end - 2..end].copy_from_slice(&[0xAB, 0xCD]);
        }
        bytes
    }

    fn boot(sectors_per_cluster: u8, table: u64, record: i8) -> Vec<u8> {
        let mut boot = vec![0u8; 4096];
        boot[3..11].copy_from_slice(b"NTFS    ");
        boot[0x0B..0x0D].copy_from_slice(&512u16.to_le_bytes());
        boot[0x0D] = sectors_per_cluster;
        boot[0x30..0x38].copy_from_slice(&table.to_le_bytes());
        boot[0x40] = record as u8;
        boot
    }

    const ROOT: u64 = 5 | 5 << 48;
    const DOCS: u64 = 24 | 1 << 48;
    /// 2024-01-01 00:00 UTC, in the units Windows counts time in.
    const NEW_YEAR: i64 = 133_485_408_000_000_000;

    /// A drive with clusters of 4096 bytes whose file table starts at
    /// cluster 4 and has a little of everything in it.
    fn drive() -> Vec<u8> {
        let mut records: Vec<Vec<u8>> = vec![Vec::new(); 40];
        let file = |attributes: &[Vec<u8>]| record(IN_USE, 1, 0, attributes);
        records[0] = file(&[
            name(ROOT, "$MFT", WIN32 | DOS_NAME),
            outside(
                DATA,
                Outside {
                    name: "",
                    flags: 0,
                    first: 0,
                    stretches: &[(Some(4), 10)],
                    size: 40 * RECORD as u64,
                    room: 40960,
                    taken: None,
                },
            ),
        ]);
        records[5] = record(FOLDER, 5, 0, &[modified(NEW_YEAR), name(ROOT, ".", WIN32)]);
        records[11] = record(FOLDER, 1, 0, &[name(ROOT, "$Extend", WIN32)]);
        records[24] = record(FOLDER, 1, 0, &[name(ROOT, "Docs", WIN32)]);
        records[25] = file(&[
            modified(NEW_YEAR),
            name(DOCS, "notes.txt", WIN32),
            inside(DATA, "", b"ten bytes!"),
        ]);
        records[26] = file(&[
            name(ROOT, "FILM~1.MKV", DOS_NAME),
            name(ROOT, "film of the year.mkv", WIN32),
            data(5000, 8192),
            inside(DATA, "Zone.Identifier", b"a note that is not the file"),
        ]);
        records[27] = file(&[
            name(DOCS, "packed.log", WIN32),
            outside(
                DATA,
                Outside {
                    name: "",
                    flags: 1,
                    first: 0,
                    stretches: &[(Some(700), 5), (None, 11)],
                    size: 300_000,
                    room: 303_104,
                    taken: Some(20_480),
                },
            ),
        ]);
        records[28] = file(&[
            name(DOCS, "again.bin", WIN32),
            name(ROOT, "one.bin", WIN32),
            data(9000, 12_288),
        ]);
        // Deleted: the record is still there and no longer in use.
        records[29] = record(0, 1, 0, &[name(ROOT, "gone.txt", WIN32), data(77, 4096)]);
        let junction = 0xA000_0003u32.to_le_bytes();
        records[30] = record(
            FOLDER,
            1,
            0,
            &[
                name(ROOT, "Link", WIN32),
                inside(REPARSE_POINT, "", &junction),
            ],
        );
        // In so many pieces that its data is listed in a second record.
        records[31] = file(&[name(ROOT, "spread.dat", WIN32)]);
        records[32] = record(IN_USE, 1, reference(31, 1), &[data(70_000, 73_728)]);
        records[33] = file(&[
            name(DOCS, "tool.exe", WIN32),
            outside(
                DATA,
                Outside {
                    name: "",
                    flags: 0x8000,
                    first: 0,
                    stretches: &[(None, 25)],
                    size: 100_000,
                    room: 102_400,
                    taken: Some(0),
                },
            ),
            outside(
                DATA,
                Outside {
                    name: WINDOWS_COMPRESSED,
                    flags: 0,
                    first: 0,
                    stretches: &[(Some(800), 10)],
                    size: 40_000,
                    room: 40_960,
                    taken: None,
                },
            ),
        ]);
        records[34] = file(&[name(reference(11, 1), "$UsnJrnl", WIN32), data(500, 4096)]);
        // In a folder whose number has since been given to another.
        records[35] = file(&[name(reference(24, 9), "stale.txt", WIN32), data(500, 4096)]);
        records[36] = file(&[name(ROOT, "torn.txt", WIN32), data(500, 4096)]);
        records[36][510] ^= 0xFF;
        let cloud = 0x9000_001Au32.to_le_bytes();
        records[37] = file(&[
            name(DOCS, "cloud.docx", WIN32),
            data(1234, 0),
            inside(REPARSE_POINT, "", &cloud),
        ]);

        let mut drive = boot(8, 4, -10);
        drive.resize(4 * 4096, 0);
        for mut record in records {
            record.resize(RECORD, 0);
            drive.extend(record);
        }
        drive
    }

    fn measured(drive: Vec<u8>) -> Scan {
        let files = gather(&mut Cursor::new(drive), &Progress::default());
        let files = files.unwrap().unwrap();
        files.scan(Path::new(r"X:\"), Instant::now()).unwrap()
    }

    fn sizes(scan: &Scan, path: &str) -> Option<(u64, u64)> {
        let node = scan.node(scan.find(Path::new(path))?);
        Some((node.size, node.allocated))
    }

    fn check(scan: &Scan) {
        assert_eq!(sizes(scan, r"X:\Docs\notes.txt"), Some((10, 16)));
        assert_eq!(sizes(scan, r"X:\film of the year.mkv"), Some((5000, 8192)));
        assert_eq!(sizes(scan, r"X:\FILM~1.MKV"), None);
        assert_eq!(sizes(scan, r"X:\Docs\packed.log"), Some((300_000, 20_480)));
        assert_eq!(sizes(scan, r"X:\spread.dat"), Some((70_000, 73_728)));
        assert_eq!(sizes(scan, r"X:\Docs\tool.exe"), Some((100_000, 40_960)));
        assert_eq!(sizes(scan, r"X:\Docs\cloud.docx"), Some((1234, 0)));

        // Counted under the name a listing of the drive comes to first.
        assert_eq!(sizes(scan, r"X:\one.bin"), Some((9000, 12_288)));
        assert_eq!(sizes(scan, r"X:\Docs\again.bin"), Some((0, 0)));
        let again = scan.find(Path::new(r"X:\Docs\again.bin")).unwrap();
        assert!(scan.node(again).linked);

        for absent in ["gone.txt", "Link", "$MFT", "$Extend", "torn.txt"] {
            assert_eq!(sizes(scan, &format!(r"X:\{absent}")), None, "{absent}");
        }
        assert_eq!(sizes(scan, r"X:\Docs\stale.txt"), None);

        let top = scan.node(scan::ROOT);
        assert_eq!(&*top.name, r"X:\");
        assert_eq!(top.files, 8);
        assert_eq!(
            top.size,
            10 + 5000 + 300_000 + 9000 + 70_000 + 100_000 + 1234
        );
        let notes = scan.find(Path::new(r"X:\Docs\notes.txt")).unwrap();
        let written = scan.node(notes).modified.unwrap();
        let since = written.duration_since(SystemTime::UNIX_EPOCH).unwrap();
        assert_eq!(since.as_secs(), 1_704_067_200);
    }

    #[test]
    fn a_drive_is_measured_from_its_file_table() {
        check(&measured(drive()));
    }

    #[test]
    fn what_the_reader_sends_arrives_through_a_pipe() {
        let name = format!("{PIPE_PREFIX}test-{}", std::process::id());
        let pipe = Pipe::create(&name).unwrap();
        let reader = std::thread::spawn(move || {
            let out = OpenOptions::new().write(true).open(&name).unwrap();
            send(&mut Cursor::new(drive()), BufWriter::new(out)).unwrap();
        });
        let progress = Progress::default();
        // The reader is a thread here, so the process it is in is this one.
        let rights = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        let this = Handle(unsafe { OpenProcess(rights, false, std::process::id()) }.unwrap());
        assert!(pipe.accept(&this, &progress.cancel).unwrap());
        let files = receive(&mut BufReader::new(pipe), &progress);
        let files = files.unwrap().unwrap();
        reader.join().unwrap();
        check(&files.scan(Path::new(r"X:\"), Instant::now()).unwrap());
        assert_eq!(progress.files.load(Ordering::Relaxed), 10);
    }

    #[test]
    fn a_reader_that_stops_early_is_an_error() {
        let mut sent = Vec::new();
        send(&mut Cursor::new(drive()), &mut sent).unwrap();
        assert_eq!(sent.pop(), Some(DONE));
        assert!(receive(&mut &sent[..], &Progress::default()).is_err());
        assert!(receive(&mut &sent[..100], &Progress::default()).is_err());
        assert!(receive(&mut &b"something else"[..], &Progress::default()).is_err());
    }

    #[test]
    fn a_file_table_in_several_pieces_is_followed() {
        // Clusters of 512 bytes, so a record takes two. The table has its
        // first sixteen records at cluster 40 and eight more before them, at
        // cluster 20, which a second record of its own lists.
        let mut first: Vec<Vec<u8>> = vec![Vec::new(); 16];
        let mut list = Vec::new();
        for (starts, record) in [(0u64, reference(0, 1)), (32, reference(6, 1))] {
            let mut entry = vec![0u8; 0x20];
            entry[0..4].copy_from_slice(&DATA.to_le_bytes());
            entry[4..6].copy_from_slice(&0x20u16.to_le_bytes());
            entry[8..16].copy_from_slice(&starts.to_le_bytes());
            entry[0x10..0x18].copy_from_slice(&record.to_le_bytes());
            list.extend(entry);
        }
        let own = |first: u64, stretches: &[(Option<i64>, u64)]| {
            outside(
                DATA,
                Outside {
                    name: "",
                    flags: 0,
                    first,
                    stretches,
                    size: 24 * RECORD as u64,
                    room: 24 * RECORD as u64,
                    taken: None,
                },
            )
        };
        first[0] = record(
            IN_USE,
            1,
            0,
            &[inside(ATTRIBUTE_LIST, "", &list), own(0, &[(Some(40), 32)])],
        );
        first[5] = record(FOLDER, 5, 0, &[name(ROOT, ".", WIN32)]);
        first[6] = record(IN_USE, 1, reference(0, 1), &[own(32, &[(Some(20), 16)])]);
        let mut later: Vec<Vec<u8>> = vec![Vec::new(); 8];
        later[1] = record(
            IN_USE,
            1,
            0,
            &[name(ROOT, "far.bin", WIN32), inside(DATA, "", b"12345")],
        );

        let mut drive = boot(1, 40, 2);
        drive.resize(72 * 512, 0);
        for (at, records) in [(40 * 512, first), (20 * 512, later)] {
            for (index, record) in records.into_iter().enumerate() {
                let from = at + index * RECORD;
                drive[from..from + record.len()].copy_from_slice(&record);
            }
        }
        let scan = measured(drive);
        assert_eq!(sizes(&scan, r"X:\far.bin"), Some((5, 8)));
        assert_eq!(scan.node(scan::ROOT).files, 1);
    }

    #[test]
    fn stretches_are_read_forwards_backwards_and_as_holes() {
        let stretch = |start, clusters| Run { start, clusters };
        assert_eq!(
            runs(&[0x21, 0x18, 0x34, 0x56, 0x01, 0x10, 0x11, 0x08, 0xF0, 0x00]),
            Some(vec![
                stretch(Some(0x5634), 0x18),
                stretch(None, 0x10),
                stretch(Some(0x5624), 8),
            ])
        );
        // One that would start before the drive does.
        assert_eq!(runs(&[0x11, 0x08, 0xF0, 0x00]), None);
        assert_eq!(runs(&[0x21, 0x18, 0x34]), None);
    }

    #[test]
    fn only_a_drive_letter_names_a_drive() {
        assert_eq!(drive_letter("c:"), Some('C'));
        assert_eq!(drive_letter(r"D:\"), Some('D'));
        assert_eq!(drive_letter(r"C:\Users"), None);
        assert_eq!(drive_letter(r"\\.\PhysicalDrive0"), None);
        assert_eq!(drive_letter(""), None);
    }

    #[test]
    fn started_the_usual_way_estiba_reads_no_file_table() {
        let arguments = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(serve(arguments(&["estiba.exe"]).into_iter()), None);
        assert_eq!(
            serve(arguments(&["estiba.exe", r"C:\Users"]).into_iter()),
            None
        );
        // Asked to write somewhere that is not Estiba's pipe.
        let elsewhere = arguments(&["estiba.exe", READER, "C:", r"C:\Users\out.bin"]);
        assert_eq!(serve(elsewhere.into_iter()), Some(1));
        assert_eq!(
            serve(arguments(&["estiba.exe", READER]).into_iter()),
            Some(1)
        );
    }
}
