use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use lopdf::content::{Content, Operation};
use lopdf::{dictionary, Document, Object, Stream};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::error::{Error, Result};
use crate::models::Session;
use crate::safety::ordinary;
use crate::state::Shared;
use crate::{db, util};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeliveredFile {
    name: String,
    bytes: u64,
    modified_at_ms: i64,
    blake3: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    schema: String,
    session_id: i64,
    session_name: String,
    brand: String,
    #[serde(default)]
    template: ReportTemplate,
    started_at_ms: i64,
    ended_at_ms: i64,
    generated_at_ms: i64,
    estimated_active_ms: i64,
    pdf_blake3: String,
    files: Vec<DeliveredFile>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReportTemplate {
    #[default]
    Midnight,
    Forest,
    Graphite,
}

impl ReportTemplate {
    fn header_color(self) -> Vec<Object> {
        let color = match self {
            Self::Midnight => [0.09, 0.15, 0.26],
            Self::Forest => [0.05, 0.24, 0.19],
            Self::Graphite => [0.19, 0.19, 0.21],
        };
        color.into_iter().map(Object::from).collect()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignedManifest {
    public_key: String,
    signature: String,
    manifest: String,
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn decode<const N: usize>(text: &str) -> Result<[u8; N]> {
    if text.len() != N * 2 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::msg("Invalid manifest signature encoding"));
    }
    let mut result = [0; N];
    for (index, byte) in result.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)
            .map_err(|_| Error::msg("Invalid manifest signature encoding"))?;
    }
    Ok(result)
}

pub(crate) fn signing_key(directory: &Path) -> Result<SigningKey> {
    let path = directory.join("report-ed25519.key");
    if !path.exists() {
        let mut key = [0; 32];
        getrandom::fill(&mut key).map_err(|error| Error::msg(error.to_string()))?;
        create_file(&path, &key)?;
    }
    let key = fs::read(path)?
        .try_into()
        .map_err(|_| Error::msg("Invalid local signing key"))?;
    Ok(SigningKey::from_bytes(&key))
}

fn create_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| parent.is_dir())
        .ok_or_else(|| Error::msg("Choose an existing output folder"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist_noclobber(path)
        .map_err(|error| error.error)?;
    Ok(())
}

fn delivered_files(paths: Vec<PathBuf>) -> Result<Vec<DeliveredFile>> {
    if paths.is_empty() || paths.len() > 500 {
        return Err(Error::msg("Select between 1 and 500 delivered files"));
    }
    let mut names = HashSet::new();
    let mut files = Vec::new();
    for path in paths {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| Error::msg("Invalid delivered filename"))?;
        if !names.insert(name.to_lowercase()) {
            return Err(Error::msg(format!(
                "Choose unique delivery filenames: {name}"
            )));
        }
        let metadata = fs::symlink_metadata(&path)?;
        if !ordinary(&metadata) || !metadata.is_file() {
            return Err(Error::msg(format!(
                "Choose a regular file: {}",
                path.display()
            )));
        }
        let blake3 = util::hash_file(&path.to_string_lossy())?;
        let after = fs::symlink_metadata(&path)?;
        if after.len() != metadata.len() || after.modified()? != metadata.modified()? {
            return Err(Error::msg(format!("File changed while hashing: {name}")));
        }
        files.push(DeliveredFile {
            name: name.into(),
            bytes: metadata.len(),
            modified_at_ms: util::times(&metadata).0,
            blake3,
        });
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(files)
}

fn activity(conn: &rusqlite::Connection, session: &Session, end: i64) -> Result<i64> {
    let mut stmt = conn.prepare(
        "SELECT occurred_at FROM file_events WHERE session_id = ?1 ORDER BY occurred_at",
    )?;
    let mut previous = session.started_at;
    let mut active = 0;
    for time in stmt.query_map([session.id], |row| row.get::<_, i64>(0))? {
        let time = time?.clamp(session.started_at, end);
        let gap = time - previous;
        if gap <= 300_000 {
            active += gap;
        }
        previous = time;
    }
    Ok(active)
}

fn utc(millis: i64) -> String {
    chrono::DateTime::from_timestamp_millis(millis).map_or_else(
        || millis.to_string(),
        |date| date.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
    )
}

fn printable(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            ' '..='~' => c.to_string(),
            c => format!("\\u{{{:X}}}", u32::from(c)),
        })
        .collect()
}

fn short_label(text: &str, max: usize) -> String {
    let safe = printable(text);
    if safe.len() <= max {
        safe
    } else {
        format!("{}...", &safe[..max - 3])
    }
}

fn draw_text(ops: &mut Vec<Operation>, x: i64, y: i64, size: i64, font: &str, label: &str) {
    ops.extend([
        Operation::new("BT", vec![]),
        Operation::new(
            "Tf",
            vec![Object::Name(font.as_bytes().to_vec()), size.into()],
        ),
        Operation::new("Td", vec![x.into(), y.into()]),
        Operation::new("Tj", vec![Object::string_literal(label)]),
        Operation::new("ET", vec![]),
    ]);
}

fn pdf(manifest: &Manifest, fingerprint: &str) -> Result<Vec<u8>> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let body = doc.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let bold = doc.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica-Bold" },
    );
    let mono = doc.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier" },
    );
    let mut pages = Vec::new();
    for (page, files) in manifest.files.chunks(7).enumerate() {
        let mut ops = vec![
            Operation::new("rg", manifest.template.header_color()),
            Operation::new("re", vec![0.into(), 665.into(), 595.into(), 177.into()]),
            Operation::new("f", vec![]),
            Operation::new("rg", vec![1.into(), 1.into(), 1.into()]),
        ];
        draw_text(
            &mut ops,
            44,
            795,
            10,
            "Bold",
            &short_label(&manifest.brand, 50),
        );
        draw_text(&mut ops, 44, 757, 29, "Bold", "Delivery report");
        draw_text(
            &mut ops,
            44,
            722,
            11,
            "Body",
            &short_label(&manifest.session_name, 46),
        );
        draw_text(
            &mut ops,
            44,
            692,
            9,
            "Body",
            &format!("Prepared {}", utc(manifest.generated_at_ms)),
        );
        ops.push(Operation::new(
            "rg",
            vec![0.09.into(), 0.15.into(), 0.26.into()],
        ));
        draw_text(
            &mut ops,
            44,
            638,
            9,
            "Body",
            &format!(
                "Session   {}  to  {}",
                utc(manifest.started_at_ms),
                utc(manifest.ended_at_ms)
            ),
        );
        draw_text(
            &mut ops,
            44,
            620,
            9,
            "Body",
            &format!(
                "Elapsed {} min  |  Estimated file activity {} min",
                (manifest.ended_at_ms - manifest.started_at_ms) / 60_000,
                manifest.estimated_active_ms / 60_000
            ),
        );
        draw_text(
            &mut ops,
            44,
            588,
            12,
            "Bold",
            &format!("Delivered files ({})", manifest.files.len()),
        );
        for (index, file) in files.iter().enumerate() {
            let y = 560 - index as i64 * 68;
            let brief = short_label(&file.name, 50);
            draw_text(&mut ops, 44, y, 10, "Bold", &brief);
            draw_text(
                &mut ops,
                44,
                y - 16,
                9,
                "Body",
                &format!(
                    "{} bytes  |  Modified {}",
                    file.bytes,
                    utc(file.modified_at_ms)
                ),
            );
            draw_text(
                &mut ops,
                44,
                y - 32,
                8,
                "Mono",
                &format!("BLAKE3  {}", file.blake3),
            );
        }
        draw_text(
            &mut ops,
            44,
            73,
            8,
            "Mono",
            &format!("Signer fingerprint  {fingerprint}"),
        );
        draw_text(
            &mut ops,
            44,
            55,
            8,
            "Body",
            "Verify this PDF with the companion Ed25519-signed manifest.",
        );
        draw_text(
            &mut ops,
            470,
            55,
            8,
            "Body",
            &format!("Page {} of {}", page + 1, manifest.files.len().div_ceil(7)),
        );
        let bytes = Content { operations: ops }
            .encode()
            .map_err(|error| Error::msg(error.to_string()))?;
        let contents = doc.add_object(Stream::new(dictionary! {}, bytes));
        pages.push(doc.add_object(
            dictionary! { "Type" => "Page", "Parent" => pages_id, "Contents" => contents },
        ));
    }
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
        "Type" => "Pages", "Count" => pages.len() as i64,
        "Kids" => pages.into_iter().map(Object::Reference).collect::<Vec<_>>(),
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "Body" => body, "Bold" => bold, "Mono" => mono } },
    }));
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", root);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes)
        .map_err(|error| Error::msg(error.to_string()))?;
    Ok(bytes)
}

#[tauri::command(async)]
pub fn export_delivery_report(
    state: State<'_, Shared>,
    id: i64,
    path: PathBuf,
    files: Vec<PathBuf>,
    brand: String,
    template: ReportTemplate,
) -> Result<String> {
    let _lock = state.lock_safety();
    if !brand.trim().is_empty() || template != ReportTemplate::Midnight {
        crate::pro::require(&state)?;
    }
    if !path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
    {
        return Err(Error::msg("Choose a .pdf output filename"));
    }
    let mut manifest = {
        let conn = state.db();
        let session =
            db::get_session(&conn, id)?.ok_or_else(|| Error::msg("Session unavailable"))?;
        let end = session
            .ended_at
            .ok_or_else(|| Error::msg("Finish the session before exporting a delivery report"))?;
        let brand: String = brand.trim().chars().take(80).collect();
        Manifest {
            schema: "folderpal-delivery-v1".into(),
            session_id: id,
            session_name: session.name.clone(),
            started_at_ms: session.started_at,
            ended_at_ms: end,
            brand: if brand.is_empty() {
                "FolderPal".into()
            } else {
                brand
            },
            template,
            generated_at_ms: util::now_ms(),
            estimated_active_ms: activity(&conn, &session, end)?,
            pdf_blake3: String::new(),
            files: Vec::new(),
        }
    };
    manifest.files = delivered_files(files)?;
    let key = signing_key(&state.data_dir)?;
    let public = key.verifying_key().to_bytes();
    let fingerprint = blake3::hash(&public).to_hex().to_string();
    let bytes = pdf(&manifest, &fingerprint)?;
    manifest.pdf_blake3 = blake3::hash(&bytes).to_hex().to_string();
    let serialized = serde_json::to_string_pretty(&manifest)?;
    let signed = SignedManifest {
        public_key: hex(&public),
        signature: hex(&key.sign(serialized.as_bytes()).to_bytes()),
        manifest: serialized,
    };
    let sidecar = path.with_extension("manifest.json");
    if sidecar.try_exists()? || path.try_exists()? {
        return Err(Error::msg(
            "Choose a new filename for the PDF and its signed manifest",
        ));
    }
    create_file(&path, &bytes)?;
    if let Err(error) = create_file(&sidecar, &serde_json::to_vec_pretty(&signed)?) {
        return Err(Error::msg(format!(
            "PDF saved, but its signed manifest could not be written: {error}"
        )));
    }
    Ok(fingerprint)
}

#[tauri::command(async)]
pub fn verify_delivery_report(manifest_path: PathBuf, pdf_path: PathBuf) -> Result<String> {
    let signed: SignedManifest = serde_json::from_slice(&fs::read(manifest_path)?)?;
    let public = decode(&signed.public_key)?;
    let key = VerifyingKey::from_bytes(&public).map_err(|error| Error::msg(error.to_string()))?;
    let signature = Signature::from_bytes(&decode(&signed.signature)?);
    key.verify_strict(signed.manifest.as_bytes(), &signature)
        .map_err(|_| Error::msg("Manifest signature is invalid"))?;
    let manifest: Manifest = serde_json::from_str(&signed.manifest)?;
    if manifest.schema != "folderpal-delivery-v1"
        || util::hash_file(&pdf_path.to_string_lossy())? != manifest.pdf_blake3
    {
        return Err(Error::msg("The PDF does not match the signed manifest"));
    }
    Ok(blake3::hash(&public).to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_signature_detects_pdf_and_manifest_tampering() {
        let temp = tempfile::tempdir().unwrap();
        let mut manifest = Manifest {
            schema: "folderpal-delivery-v1".into(),
            session_id: 42,
            session_name: "Catalog delivery".into(),
            brand: "Northwind Design".into(),
            template: ReportTemplate::Forest,
            started_at_ms: 1_780_000_000_000,
            ended_at_ms: 1_780_002_400_000,
            generated_at_ms: 1_780_002_460_000,
            estimated_active_ms: 1_500_000,
            pdf_blake3: String::new(),
            files: (1..=8)
                .map(|index| DeliveredFile {
                    name: format!("Catalog_{index:02}.pdf"),
                    bytes: index * 2056,
                    modified_at_ms: 1_780_001_800_000,
                    blake3: blake3::hash(&index.to_le_bytes()).to_hex().to_string(),
                })
                .collect(),
        };
        let key = SigningKey::from_bytes(&[37; 32]);
        let public = key.verifying_key().to_bytes();
        let fingerprint = blake3::hash(&public).to_hex().to_string();
        let bytes = pdf(&manifest, &fingerprint).unwrap();
        assert_eq!(Document::load_mem(&bytes).unwrap().get_pages().len(), 2);
        if let Some(path) = std::env::var_os("FOLDERPAL_SAMPLE_REPORT") {
            fs::write(path, &bytes).unwrap();
        }
        manifest.pdf_blake3 = blake3::hash(&bytes).to_hex().to_string();
        let text = serde_json::to_string(&manifest).unwrap();
        let mut signed = SignedManifest {
            public_key: hex(&public),
            signature: hex(&key.sign(text.as_bytes()).to_bytes()),
            manifest: text,
        };
        let pdf_path = temp.path().join("report.pdf");
        let manifest_path = temp.path().join("report.manifest.json");
        fs::write(&pdf_path, &bytes).unwrap();
        fs::write(&manifest_path, serde_json::to_vec(&signed).unwrap()).unwrap();
        assert_eq!(
            verify_delivery_report(manifest_path.clone(), pdf_path.clone()).unwrap(),
            fingerprint
        );
        fs::write(&pdf_path, b"modified").unwrap();
        assert!(verify_delivery_report(manifest_path.clone(), pdf_path.clone()).is_err());
        fs::write(&pdf_path, bytes).unwrap();
        signed.manifest = signed
            .manifest
            .replace("Northwind Design", "Different signer");
        fs::write(&manifest_path, serde_json::to_vec(&signed).unwrap()).unwrap();
        assert!(verify_delivery_report(manifest_path, pdf_path).is_err());
    }
}
