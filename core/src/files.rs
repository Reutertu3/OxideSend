//! Turning untrusted names into safe paths, and folders into file lists.
use std::path::{Path, PathBuf};
use std::{fs, io, sync::Mutex};

/// Something the user wants to send. `source` is a path, or a content:// URI on Android.
#[derive(Clone, Debug)]
pub struct Item {
    pub source: Source,
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub enum Source {
    File(String),
    Text(String),
}

fn safe_component(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim_end_matches(['.', ' ']);
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if e.len() <= 16 => (s, format!(".{e}")),
        _ => (clean, String::new()),
    };
    // File systems cap names at 255 bytes; leave room for " (n)" and the partial-file suffix.
    let mut end = stem.len().min(200);
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    let base = clean
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && base.ends_with(|c: char| c.is_ascii_digit()));
    format!("{}{}{ext}", if device { "_" } else { "" }, &stem[..end])
}

/// Relative path that cannot leave the save folder, whatever the sender claims.
pub fn safe_relative(name: &str) -> PathBuf {
    let path: PathBuf = name
        .split(['/', '\\'])
        .filter(|c| !matches!(c.trim_end_matches(' '), "" | "." | ".."))
        .map(safe_component)
        .filter(|c| !c.is_empty())
        .collect();
    if path.as_os_str().is_empty() {
        "file".into()
    } else {
        path
    }
}

/// Moves a finished file into place without overwriting: "a.txt", "a (1).txt", ...
pub fn place(part: &Path, target: &Path) -> io::Result<PathBuf> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap();
    let stem = target.file_stem().unwrap_or_default().to_string_lossy();
    let ext = target
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut to = target.to_path_buf();
    let mut n = 0;
    while to.symlink_metadata().is_ok() {
        n += 1;
        to = target.with_file_name(format!("{stem} ({n}){ext}"));
    }
    fs::rename(part, &to)?;
    Ok(to)
}

/// Lists a file, or every file below a folder with names like "folder/sub/file". Symlinks inside folders are skipped.
pub fn expand(path: &Path) -> io::Result<Vec<Item>> {
    fn walk(path: &Path, name: String, out: &mut Vec<Item>) -> io::Result<()> {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let name = format!("{name}/{}", entry.file_name().to_string_lossy());
            if kind.is_dir() {
                walk(&entry.path(), name, out)?;
            } else if kind.is_file() {
                out.push(item(&entry.path(), name, entry.metadata()?.len()));
            }
        }
        Ok(())
    }
    fn item(path: &Path, name: String, size: u64) -> Item {
        Item {
            source: Source::File(path.to_string_lossy().into_owned()),
            name,
            size,
        }
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "folder".into());
    let meta = fs::metadata(path)?;
    let mut out = vec![];
    if meta.is_dir() {
        walk(path, name, &mut out)?;
    } else {
        out.push(item(path, name, meta.len()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_inside_the_save_folder() {
        for (raw, want) in [
            ("../../etc/passwd", "etc/passwd"),
            ("C:\\Windows\\x.dll", "C_/Windows/x.dll"),
            ("/abs/file", "abs/file"),
            (".. /x", "x"),
            ("a/./b.txt", "a/b.txt"),
            ("con.txt", "_con.txt"),
            ("a:b?.txt", "a_b_.txt"),
            ("...", "file"),
            ("", "file"),
        ] {
            assert_eq!(
                safe_relative(raw),
                want.split('/').collect::<PathBuf>(),
                "{raw}"
            );
        }
        let long = safe_relative(&format!("{}.jpeg", "ü".repeat(300)));
        assert!(long.to_str().unwrap().len() < 220 && long.extension().unwrap() == "jpeg");
    }
}
