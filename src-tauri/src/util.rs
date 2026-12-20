use std::fs::{File, Metadata};
use std::io::{self, Read};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> i64 {
    to_ms(SystemTime::now())
}

fn to_ms(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Canonical string form used everywhere: backslashes, no `\\?\` prefix, no trailing separator.
pub fn norm(path: &Path) -> String {
    norm_str(&path.to_string_lossy())
}

pub fn norm_str(path: &str) -> String {
    let stripped = path.strip_prefix(r"\\?\").unwrap_or(path);
    let mut out = stripped.replace('/', "\\");
    while out.len() > 3 && out.ends_with('\\') {
        out.pop();
    }
    out
}

pub fn file_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

pub fn parent(path: &str) -> &str {
    if path.as_bytes().get(2) == Some(&92) && !path[3..].contains(char::from(92)) {
        return &path[..3];
    }
    path.rfind('\\').map(|i| &path[..i]).unwrap_or("")
}

pub fn extension(name: &str) -> Option<String> {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => Some(name[i + 1..].to_lowercase()),
        _ => None,
    }
}

pub fn eq_path(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// True when `path` is strictly inside `root` (both already lowercased).
pub fn is_under(path_lower: &str, root_lower: &str) -> bool {
    relative(path_lower, root_lower).is_some()
}

/// The part of `path` below `root`, or `None` when it is not inside it.
pub fn relative<'a>(path_lower: &'a str, root_lower: &str) -> Option<&'a str> {
    let rest = path_lower.strip_prefix(root_lower)?;
    if root_lower.ends_with('\\') {
        (!rest.is_empty()).then_some(rest)
    } else {
        rest.strip_prefix('\\').filter(|r| !r.is_empty())
    }
}

pub fn hash_file(path: &str) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; 128 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// (modified, created) in Unix milliseconds.
pub fn times(meta: &Metadata) -> (i64, i64) {
    let modified = meta.modified().map(to_ms).unwrap_or(0);
    let created = meta.created().map(to_ms).unwrap_or(modified);
    (modified, created)
}

/// Browsers and mail clients tag fetched files with a `Zone.Identifier` alternate data stream.
pub fn has_zone_identifier(path: &str) -> bool {
    cfg!(windows) && std::fs::metadata(format!("{path}:Zone.Identifier")).is_ok()
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
