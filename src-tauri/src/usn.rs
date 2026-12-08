//! NTFS USN change journal reader.
//!
//! The journal is read with `FSCTL_READ_UNPRIVILEGED_USN_JOURNAL`, which works for standard
//! users and may omit file names. The reader maps file reference numbers (FRNs) to paths
//! inside the watched roots, which lets it skip unrelated volume activity and identify
//! files after they have been deleted.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use std::{io, mem, ptr};

use walkdir::WalkDir;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, GetFinalPathNameByHandleW, GetVolumeInformationW, OpenFileById,
    BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

use crate::db;
use crate::models::{ChangeKind, FsChange, Source};
use crate::state::Shared;
use crate::util;

const FSCTL_QUERY_USN_JOURNAL: u32 = 0x0009_00f4;
const FSCTL_READ_USN_JOURNAL: u32 = 0x0009_00bb;
const FSCTL_READ_UNPRIVILEGED_USN_JOURNAL: u32 = 0x0009_03ab;

const FILE_TRAVERSE: u32 = 0x20;
const FILE_READ_ATTRIBUTES: u32 = 0x80;
const SYNCHRONIZE: u32 = 0x0010_0000;
const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

const REASON_DATA_CHANGE: u32 = 0x0000_0007;
const REASON_FILE_CREATE: u32 = 0x0000_0100;
const REASON_FILE_DELETE: u32 = 0x0000_0200;
const REASON_RENAME_OLD_NAME: u32 = 0x0000_1000;
const REASON_RENAME_NEW_NAME: u32 = 0x0000_2000;
const REASON_CLOSE: u32 = 0x8000_0000;

const ERROR_JOURNAL_NOT_ACTIVE: i32 = 1179;
const ERROR_JOURNAL_ENTRY_DELETED: i32 = 1181;

const POLL: Duration = Duration::from_millis(300);
const RECORD_HEADER: usize = 60;

struct Handle(HANDLE);

// A kernel handle may be used from any thread; each one here has a single owner.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn open(path: &str, access: u32, flags: u32) -> io::Result<Handle> {
    let name = wide(path);
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            access,
            SHARE_ALL,
            ptr::null(),
            OPEN_EXISTING,
            flags,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(Handle(handle))
    }
}

/// Drive designator (`C:`) of a path on a local NTFS volume, the only kind with a usable journal.
pub fn volume_of(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return None;
    }
    let volume = path[..2].to_uppercase();
    let root = wide(&format!("{volume}\\"));
    let mut fs_name = [0u16; 32];
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            fs_name.as_mut_ptr(),
            fs_name.len() as u32,
        )
    };
    let len = fs_name.iter().position(|&c| c == 0).unwrap_or(0);
    (ok != 0 && String::from_utf16_lossy(&fs_name[..len]) == "NTFS").then_some(volume)
}

#[repr(C)]
#[derive(Default)]
struct JournalData {
    journal_id: u64,
    first_usn: i64,
    next_usn: i64,
    lowest_valid_usn: i64,
    max_usn: i64,
    maximum_size: u64,
    allocation_delta: u64,
    versions: u64,
    reserved: [u64; 2],
}

#[repr(C)]
struct ReadJournalData {
    start_usn: i64,
    reason_mask: u32,
    return_only_on_close: u32,
    timeout: u64,
    bytes_to_wait_for: u64,
    journal_id: u64,
}

#[repr(C)]
struct FileIdDescriptor {
    size: u32,
    id_type: u32,
    id: [u64; 2],
}

fn query_journal(volume: &Handle) -> io::Result<JournalData> {
    let mut data = JournalData::default();
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            volume.0,
            FSCTL_QUERY_USN_JOURNAL,
            ptr::null(),
            0,
            &mut data as *mut _ as *mut c_void,
            mem::size_of::<JournalData>() as u32,
            &mut returned,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(data)
    }
}

/// Reads journal records starting at `start`; returns the number of bytes placed in `buffer`.
fn read_journal(volume: &Handle, code: u32, journal_id: u64, start: i64, buffer: &mut [u8]) -> io::Result<usize> {
    let input = ReadJournalData {
        start_usn: start,
        reason_mask: u32::MAX,
        return_only_on_close: 0,
        timeout: 0,
        bytes_to_wait_for: 0,
        journal_id,
    };
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            volume.0,
            code,
            &input as *const _ as *const c_void,
            mem::size_of::<ReadJournalData>() as u32,
            buffer.as_mut_ptr() as *mut c_void,
            buffer.len() as u32,
            &mut returned,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(returned as usize)
    }
}

fn frn_of(path: &str) -> Option<u64> {
    let handle = open(path, FILE_READ_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS).ok()?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(handle.0, &mut info) };
    (ok != 0).then(|| ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64)
}

/// Current path of the file with this reference number, if it still exists and is accessible.
fn path_of(volume_root: &Handle, frn: u64) -> Option<String> {
    let descriptor = FileIdDescriptor {
        size: mem::size_of::<FileIdDescriptor>() as u32,
        id_type: 0,
        id: [frn, 0],
    };
    let handle = unsafe {
        OpenFileById(
            volume_root.0,
            &descriptor as *const _ as *const _,
            FILE_READ_ATTRIBUTES,
            SHARE_ALL,
            ptr::null(),
            FILE_FLAG_BACKUP_SEMANTICS,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let handle = Handle(handle);
    let mut buffer = vec![0u16; 1024];
    loop {
        let len = unsafe { GetFinalPathNameByHandleW(handle.0, buffer.as_mut_ptr(), buffer.len() as u32, 0) } as usize;
        if len == 0 {
            return None;
        }
        if len < buffer.len() {
            return Some(util::norm_str(&String::from_utf16_lossy(&buffer[..len])));
        }
        buffer.resize(len + 1, 0);
    }
}

struct Record {
    frn: u64,
    parent: u64,
    timestamp: i64,
    reason: u32,
    attributes: u32,
    name: Option<String>,
}

/// Parses the `USN_RECORD_V2` entries that follow the 8-byte next-USN header.
fn parse_records(data: &[u8]) -> Vec<Record> {
    let u32_at = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
    let u64_at = |i: usize| u64::from_le_bytes(data[i..i + 8].try_into().unwrap());
    let mut records = Vec::new();
    let mut offset = 8;
    while offset + RECORD_HEADER <= data.len() {
        let length = u32_at(offset) as usize;
        if length < RECORD_HEADER || offset + length > data.len() {
            break;
        }
        let major = u16::from_le_bytes(data[offset + 4..offset + 6].try_into().unwrap());
        if major == 2 {
            let record = &data[offset..offset + length];
            let name_len = u16::from_le_bytes(record[56..58].try_into().unwrap()) as usize;
            let name_offset = u16::from_le_bytes(record[58..60].try_into().unwrap()) as usize;
            let name = (name_len > 0 && name_len % 2 == 0 && name_offset >= RECORD_HEADER)
                .then(|| record.get(name_offset..name_offset + name_len))
                .flatten()
                .and_then(|bytes| {
                    let units: Vec<_> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
                    String::from_utf16(&units).ok()
                })
                .filter(|name| name != "." && name != ".." && !name.contains(['\\', '/', ':', '\0']));
            records.push(Record {
                frn: u64_at(offset + 8),
                parent: u64_at(offset + 16),
                timestamp: filetime_to_ms(u64_at(offset + 32) as i64),
                reason: u32_at(offset + 40),
                attributes: u32_at(offset + 52),
                name,
            });
        }
        offset += length;
    }
    records
}

fn filetime_to_ms(filetime: i64) -> i64 {
    filetime / 10_000 - 11_644_473_600_000
}

/// FRN -> (path, is_dir) for every file and directory inside the watched roots.
struct Tracker {
    volume_root: Handle,
    roots: Vec<String>,
    known: HashMap<u64, (String, bool)>,
}

impl Tracker {
    fn inside_roots(&self, path: &str) -> bool {
        let lower = path.to_lowercase();
        self.roots.iter().any(|root| util::is_under(&lower, root))
    }

    fn seed(&mut self, dir: &str) {
        for entry in WalkDir::new(dir).into_iter().flatten() {
            let path = util::norm(entry.path());
            if let Some(frn) = frn_of(&path) {
                self.known.insert(frn, (path, entry.file_type().is_dir()));
            }
        }
    }

    fn forget_children(&mut self, dir: &str) {
        let prefix = format!("{}\\", dir.to_lowercase());
        self.known.retain(|_, (path, _)| !path.to_lowercase().starts_with(&prefix));
    }

    fn add(&mut self, frn: u64, path: &str, is_dir: bool) {
        self.known.insert(frn, (path.to_string(), is_dir));
        if is_dir {
            self.seed(path);
        }
    }

    /// Turns one journal record into zero or more normalised changes.
    fn apply(&mut self, record: &Record, out: &mut Vec<FsChange>) {
        let is_dir = record.attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
        let mut emit = |kind: ChangeKind, path: String, old_path: Option<String>, is_dir: bool| {
            out.push(FsChange {
                kind,
                path,
                old_path,
                is_dir: Some(is_dir),
                at: record.timestamp,
                source: Source::Usn,
            });
        };
        let known = self.known.get(&record.frn).cloned();
        let parent = self.known.get(&record.parent).filter(|(_, is_dir)| *is_dir);
        let parent_known = parent.is_some();
        let recorded_path = record.name.as_deref().zip(parent).map(|(name, (parent, _))| {
            util::norm(std::path::Path::new(parent).join(name).as_path())
        });

        if record.reason & REASON_RENAME_NEW_NAME != 0 && (known.is_some() || parent_known) {
            match (known, recorded_path.or_else(|| path_of(&self.volume_root, record.frn))) {
                (Some((old, was_dir)), Some(new)) if old != new => {
                    if was_dir {
                        self.forget_children(&old);
                    }
                    if self.inside_roots(&new) {
                        self.add(record.frn, &new, was_dir);
                    } else {
                        self.known.remove(&record.frn);
                    }
                    let kind = if util::eq_path(util::parent(&old), util::parent(&new)) {
                        ChangeKind::Renamed
                    } else {
                        ChangeKind::Moved
                    };
                    emit(kind, new, Some(old), was_dir);
                }
                // Same path: this is the closing record of a rename already handled.
                (Some(_), Some(_)) => {}
                (None, Some(new)) => {
                    if self.inside_roots(&new) {
                        self.add(record.frn, &new, is_dir);
                        emit(ChangeKind::Created, new, None, is_dir);
                    }
                }
                (Some((old, was_dir)), None) => {
                    self.known.remove(&record.frn);
                    if was_dir {
                        self.forget_children(&old);
                    }
                    emit(ChangeKind::Deleted, old, None, was_dir);
                }
                (None, None) => {}
            }
            return;
        }

        if record.reason & REASON_RENAME_OLD_NAME != 0 {
            if let Some(path) = recorded_path {
                self.known.insert(record.frn, (path, is_dir));
            }
            return;
        }

        if record.reason & REASON_CLOSE == 0 {
            return;
        }
        if record.reason & REASON_FILE_DELETE != 0 {
            if let Some((path, was_dir)) = self.known.remove(&record.frn) {
                if was_dir {
                    self.forget_children(&path);
                }
                emit(ChangeKind::Deleted, path, None, was_dir);
            }
        } else if record.reason & REASON_FILE_CREATE != 0 {
            if known.is_none() && parent_known {
                if let Some(path) = recorded_path
                    .or_else(|| path_of(&self.volume_root, record.frn))
                    .filter(|p| self.inside_roots(p))
                {
                    self.add(record.frn, &path, is_dir);
                    emit(ChangeKind::Created, path, None, is_dir);
                }
            }
        } else if record.reason & REASON_DATA_CHANGE != 0 && !is_dir {
            if let Some((path, _)) = known {
                emit(ChangeKind::Modified, path, None, false);
            }
        }
    }
}

pub struct JournalReader {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl JournalReader {
    /// Opens the volume's journal and starts a reader thread for the given watched roots.
    /// Fails with a short reason when the journal cannot be used, so the caller can fall back.
    pub fn start(volume: &str, roots: Vec<String>, state: Shared) -> Result<Self, String> {
        let handle = open(&format!(r"\\.\{volume}"), FILE_TRAVERSE | SYNCHRONIZE, 0)
            .map_err(|e| format!("cannot open volume: {e}"))?;
        let journal = query_journal(&handle).map_err(|e| match e.raw_os_error() {
            Some(ERROR_JOURNAL_NOT_ACTIVE) => "no change journal on this volume".to_string(),
            _ => format!("cannot query journal: {e}"),
        })?;
        let mut probe = [0u8; 64];
        let code = [FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, FSCTL_READ_USN_JOURNAL]
            .into_iter()
            .find(|&code| read_journal(&handle, code, journal.journal_id, journal.next_usn, &mut probe).is_ok())
            .ok_or_else(|| "access to journal records denied".to_string())?;
        let volume_root = open(&format!("{volume}\\"), FILE_READ_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS)
            .map_err(|e| format!("cannot open volume root: {e}"))?;

        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let volume = volume.to_string();
        let thread = thread::Builder::new()
            .name(format!("usn-{volume}"))
            .spawn(move || {
                let tracker = Tracker {
                    volume_root,
                    roots: roots.iter().map(|r| r.to_lowercase()).collect(),
                    known: HashMap::new(),
                };
                run(&volume, handle, code, journal, tracker, roots, state, flag);
            })
            .map_err(|e| e.to_string())?;
        Ok(JournalReader {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for JournalReader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run(
    volume: &str,
    handle: Handle,
    code: u32,
    journal: JournalData,
    mut tracker: Tracker,
    roots: Vec<String>,
    state: Shared,
    stop: Arc<AtomicBool>,
) {
    let key = format!("usn_cursor:{volume}");
    let mut journal_id = journal.journal_id;
    // Resume where the previous run stopped so changes made while the app was closed are
    // replayed, provided the journal still holds them.
    let saved = db::get_setting(&state.db(), &key).ok().flatten().and_then(|value| {
        let (id, usn) = value.split_once(':')?;
        Some((id.parse::<u64>().ok()?, usn.parse::<i64>().ok()?))
    });
    let mut cursor = match saved {
        Some((id, usn)) if id == journal_id && usn >= journal.first_usn && usn <= journal.next_usn => usn,
        _ => journal.next_usn,
    };
    let mut saved_cursor = cursor;
    let mut last_save = Instant::now();

    for root in &roots {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        if let Some(frn) = frn_of(root) {
            tracker.known.insert(frn, (root.clone(), true));
        }
        tracker.seed(root);
    }

    let save = |cursor: i64, journal_id: u64| {
        let _ = db::set_setting(&state.db(), &key, &format!("{journal_id}:{cursor}"));
    };
    let mut buffer = vec![0u8; 64 * 1024];
    let mut changes = Vec::new();
    while !stop.load(Ordering::SeqCst) {
        let read = match read_journal(&handle, code, journal_id, cursor, &mut buffer) {
            Ok(read) => read,
            Err(err) => {
                // The cursor fell off the journal (or the journal was recreated): start afresh.
                match query_journal(&handle) {
                    Ok(current) if err.raw_os_error() == Some(ERROR_JOURNAL_ENTRY_DELETED) || current.journal_id != journal_id => {
                        journal_id = current.journal_id;
                        cursor = current.next_usn;
                    }
                    _ => eprintln!("USN journal read failed on {volume}: {err}"),
                }
                thread::sleep(Duration::from_secs(2));
                continue;
            }
        };
        if read >= 8 {
            cursor = i64::from_le_bytes(buffer[..8].try_into().unwrap());
        }
        for record in parse_records(&buffer[..read]) {
            tracker.apply(&record, &mut changes);
        }
        for change in changes.drain(..) {
            if state.tx.send(change).is_err() {
                return;
            }
        }
        if cursor != saved_cursor && last_save.elapsed() > Duration::from_secs(1) {
            save(cursor, journal_id);
            saved_cursor = cursor;
            last_save = Instant::now();
        }
        if read <= 8 {
            thread::sleep(POLL);
        }
    }
    save(cursor, journal_id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_present_name_and_ignores_out_of_bounds_name_data() {
        let mut data = 0i64.to_le_bytes().to_vec();
        let mut named = record(72, 2, 11, 5, REASON_RENAME_OLD_NAME, 0);
        named[56..58].copy_from_slice(&10u16.to_le_bytes());
        named[58..60].copy_from_slice(&60u16.to_le_bytes());
        for (index, unit) in "a.txt".encode_utf16().enumerate() {
            named[60 + index * 2..62 + index * 2].copy_from_slice(&unit.to_le_bytes());
        }
        data.extend_from_slice(&named);
        named[58..60].copy_from_slice(&70u16.to_le_bytes());
        data.extend_from_slice(&named);
        let records = parse_records(&data);
        assert_eq!(records[0].name.as_deref(), Some("a.txt"));
        assert_eq!(records[1].name, None);
    }

    fn record(length: u32, major: u16, frn: u64, parent: u64, reason: u32, attributes: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; length as usize];
        bytes[0..4].copy_from_slice(&length.to_le_bytes());
        bytes[4..6].copy_from_slice(&major.to_le_bytes());
        bytes[8..16].copy_from_slice(&frn.to_le_bytes());
        bytes[16..24].copy_from_slice(&parent.to_le_bytes());
        // 2020-01-01T00:00:00Z as a FILETIME.
        bytes[32..40].copy_from_slice(&132_223_104_000_000_000i64.to_le_bytes());
        bytes[40..44].copy_from_slice(&reason.to_le_bytes());
        bytes[52..56].copy_from_slice(&attributes.to_le_bytes());
        bytes
    }

    #[test]
    fn parses_consecutive_v2_records_and_skips_other_versions() {
        let mut data = 99i64.to_le_bytes().to_vec();
        data.extend(record(64, 2, 11, 5, REASON_FILE_CREATE | REASON_CLOSE, 0x20));
        data.extend(record(80, 3, 12, 5, REASON_CLOSE, 0));
        data.extend(record(72, 2, 13, 6, REASON_FILE_DELETE | REASON_CLOSE, FILE_ATTRIBUTE_DIRECTORY));

        let records = parse_records(&data);
        assert_eq!(records.len(), 2);
        assert_eq!((records[0].frn, records[0].parent), (11, 5));
        assert_eq!(records[0].timestamp, 1_577_836_800_000);
        assert_eq!(records[1].frn, 13);
        assert_eq!(records[1].attributes & FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_DIRECTORY);
    }

    #[test]
    fn truncated_or_corrupt_buffers_do_not_panic() {
        let mut data = 0i64.to_le_bytes().to_vec();
        data.extend(record(64, 2, 1, 1, 0, 0));
        data.truncate(40);
        assert!(parse_records(&data).is_empty());

        let mut zero_length = 0i64.to_le_bytes().to_vec();
        zero_length.extend(vec![0u8; 64]);
        assert!(parse_records(&zero_length).is_empty());
        assert!(parse_records(&[]).is_empty());
    }
}
