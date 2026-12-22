//! Design files on disk: loading, saving, one backup per file, and the trash.
use crate::{
    doc,
    server::{data_dir, list_files},
};
use serde_json::{Value, json};
use std::{io::ErrorKind, path::PathBuf, time::SystemTime};

/// How old a file's backup gets before the next save replaces it.
const BACKUP_EVERY: u64 = 10 * 60;

pub fn path(file_id: &str) -> PathBuf {
    data_dir().join(format!("{file_id}.json"))
}

fn backup_path(file_id: &str) -> PathBuf {
    data_dir().join("backups").join(format!("{file_id}.json"))
}

fn trash_path(file_id: &str) -> PathBuf {
    data_dir().join("trash").join(format!("{file_id}.json"))
}

fn parse(bytes: &[u8]) -> Option<Value> {
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .filter(|d| d["pages"].is_array() && d["nodes"].is_object())
}

fn read(path: PathBuf) -> Option<Value> {
    parse(&std::fs::read(path).ok()?)
}

/// The file's doc, and why it can't be opened if it can't: then the doc is only for show (its backup, if
/// there is one) and must never be saved over what's on disk. A file that doesn't exist yet is a new one.
pub fn load(file_id: &str) -> (Value, Option<String>) {
    let why = match std::fs::read(path(file_id)) {
        Ok(bytes) => match parse(&bytes) {
            Some(doc) => return (doc, None),
            None => "This file is damaged".to_string(),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let trashed = trash_path(file_id).exists();
            return (
                doc::new_file(file_id),
                trashed.then(|| "This file is in the trash".into()),
            );
        }
        Err(e) => format!("This file can't be read ({e})"),
    };
    let doc = read(backup_path(file_id)).unwrap_or_else(|| {
        let mut d = doc::new_file(file_id);
        d["name"] = json!("Damaged file");
        d
    });
    (doc, Some(why))
}

/// Writes `bytes` beside `to`, then moves them over it, so a crash never leaves half a file.
fn write(to: &PathBuf, bytes: &[u8], sync: bool) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(to.parent().unwrap())?;
    let tmp = to.with_extension("json.tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    if sync {
        f.sync_all()?;
    }
    std::fs::rename(tmp, to)
}

// ponytail: rewrites the whole file on every edit; debounce/append-log if files get large.
pub fn save(file_id: &str, doc: &Value) -> Result<(), String> {
    back_up(file_id);
    write(&path(file_id), doc.to_string().as_bytes(), false).map_err(|e| e.to_string())
}

/// Keeps a copy of the file as it is before a save, unless the last copy is recent.
fn back_up(file_id: &str) {
    let to = backup_path(file_id);
    let recent = std::fs::metadata(&to)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|a| a.as_secs() < BACKUP_EVERY));
    if recent {
        return;
    }
    // Never replace a good backup with a damaged file.
    if let Some(bytes) = std::fs::read(path(file_id))
        .ok()
        .filter(|b| parse(b).is_some())
        && let Err(e) = write(&to, &bytes, true)
    {
        eprintln!("marker: couldn't back up {file_id}: {e}");
    }
}

/// When the file's backup was made, if there's a usable one.
pub fn backup_time(file_id: &str) -> Option<SystemTime> {
    read(backup_path(file_id))?;
    std::fs::metadata(backup_path(file_id))
        .ok()?
        .modified()
        .ok()
}

/// Puts the backup in place of a damaged file, after copying that to the trash.
pub fn restore_backup(file_id: &str) -> Result<(), String> {
    let bytes = std::fs::read(backup_path(file_id)).map_err(|e| e.to_string())?;
    let damaged = trash_path(&format!("{file_id}-damaged"));
    std::fs::create_dir_all(damaged.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::copy(path(file_id), damaged).map_err(|e| e.to_string())?;
    write(&path(file_id), &bytes, true).map_err(|e| e.to_string())
}

pub fn trash(file_id: &str) -> Result<(), String> {
    let to = trash_path(file_id);
    std::fs::create_dir_all(to.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::rename(path(file_id), to).map_err(|e| e.to_string())
}

pub fn untrash(file_id: &str) -> Result<(), String> {
    if path(file_id).exists() {
        return Err("A file with the same id is already open".into());
    }
    std::fs::rename(trash_path(file_id), path(file_id)).map_err(|e| e.to_string())
}

/// Files in the trash as (id, name, last edited), latest edit first.
// ponytail: never emptied, files are small; add "Empty trash" if it grows.
pub fn trashed() -> Vec<(String, String, SystemTime)> {
    let mut out: Vec<_> = std::fs::read_dir(data_dir().join("trash"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().to_str()?.strip_suffix(".json")?.to_string();
            let name = read(e.path())
                .and_then(|d| d["name"].as_str().map(String::from))
                .unwrap_or("Damaged file".into());
            Some((id, name, e.metadata().ok()?.modified().ok()?))
        })
        .collect();
    out.sort_by_key(|f| std::cmp::Reverse(f.2));
    out
}

/// An id for a new file. Nothing is on disk until its first edit.
pub fn new_id() -> String {
    let ms = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    format!("file-{ms:x}")
}

/// Saves `doc` as a new file named "… copy", without its comments: those are about the original.
pub fn duplicate(doc: &Value) -> Result<(), String> {
    let (id, mut doc) = (new_id(), doc.clone());
    let name = doc["name"].as_str().unwrap_or("Untitled").to_string();
    let taken: Vec<String> = list_files()
        .iter()
        .filter_map(|f| Some(read(path(f))?["name"].as_str()?.to_string()))
        .collect();
    doc["name"] = json!(
        (1..)
            .map(|n| match n {
                1 => format!("{name} copy"),
                n => format!("{name} copy {n}"),
            })
            .find(|n| !taken.contains(n))
    );
    doc["id"] = json!(id);
    if let Some(d) = doc.as_object_mut() {
        d.remove("comments");
    }
    save(&id, &doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{App, test_data};

    fn rename(app: &App, name: &str) -> usize {
        let edit = json!({ "type": "add", "path": "/name", "value": name });
        app.apply("a", 0, &[edit])
    }

    #[test]
    fn a_damaged_file_is_never_overwritten_and_its_backup_comes_back() {
        let _guard = test_data("damaged");
        let app = App::default();
        rename(&app, "One");
        rename(&app, "Two");
        std::fs::write(path("a"), "{\"name\":\"Tw").unwrap();
        let app = App::default();
        assert!(app.problem("a").is_some());
        assert_eq!(app.doc("a")["name"], "One", "shows the backup");
        assert_eq!(rename(&app, "Three"), 0);
        assert_eq!(std::fs::read(path("a")).unwrap(), b"{\"name\":\"Tw");
        restore_backup("a").unwrap();
        assert_eq!(app.problem("a"), None);
        assert_eq!(app.doc("a")["name"], "One");
        assert_eq!(rename(&app, "Three"), 1);
    }

    #[test]
    fn a_deleted_file_stays_deleted_until_restored() {
        let _guard = test_data("trash");
        let app = App::default();
        rename(&app, "One");
        app.delete_file("a").unwrap();
        // A late edit (an agent, a viewer's comment) can't bring back a blank file under its id.
        assert_eq!(rename(&app, "Late"), 0);
        assert!(!path("a").exists());
        assert_eq!(trashed()[0].1, "One");
        untrash("a").unwrap();
        assert_eq!(app.doc("a")["name"], "One");
    }

    #[test]
    fn a_failed_save_is_reported_and_retried() {
        let _guard = test_data("unsaved");
        let app = App::default();
        rename(&app, "One");
        // A folder where the temporary file goes makes the write fail.
        let block = path("a").with_extension("json.tmp");
        std::fs::create_dir(&block).unwrap();
        rename(&app, "Two");
        assert_eq!(app.unsaved().unwrap().0, "Two");
        assert!(app.delete_file("a").is_err(), "would lose the unsaved name");
        assert!(path("a").exists());
        std::fs::remove_dir(block).unwrap();
        app.retry_saves();
        assert!(app.unsaved().is_none());
        assert_eq!(read(path("a")).unwrap()["name"], "Two");
    }
}
