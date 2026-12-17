//! "Open with" on Linux, the freedesktop way: the MIME type of the extension from the shared
//! mime database (`/usr/share/mime/globs2`), the programs that type lists from the `.desktop`
//! entries' `MimeType=` keys, ordered the way mimeapps.list does (the default first). Starting
//! one is its `Exec=` line with the files in place of the field codes, as the spec says.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::ctxmenu::ShellIcon;

#[derive(Debug, Clone)]
pub struct App {
    pub name: String,
    pub icon_location: String,
    pub icon_index: i32,
    pub icon: Option<ShellIcon>,
}

/// One `.desktop` entry, as much of it as listing and starting it take.
#[derive(Debug, Clone)]
struct Entry {
    id: String,
    name: String,
    exec: String,
    icon: String,
    mimes: Vec<String>,
}

fn data_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = dirs::data_dir() {
        v.push(d);
    }
    let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    v.extend(sys.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
    v
}

/// The entry a `.desktop` file's text holds (the same rules the application list uses), with its
/// MIME types; programs that handle nothing are no use here.
fn entry_of(id: &str, text: &str) -> Option<Entry> {
    let mut section = false;
    let (mut name, mut exec, mut icon, mut kind, mut mimes) = (String::new(), String::new(), String::new(), String::new(), Vec::new());
    let (mut try_exec, mut hidden, mut no_display) = (None, false, false);
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            section = line == "[Desktop Entry]";
            continue;
        }
        if !section || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim();
        match k.trim() {
            "Name" => name = v.to_string(),
            "Exec" => exec = v.to_string(),
            "Icon" => icon = v.to_string(),
            "TryExec" => try_exec = Some(v.to_string()),
            "Type" => kind = v.to_string(),
            "MimeType" => mimes = v.split(';').filter(|m| !m.is_empty()).map(str::to_string).collect(),
            "NoDisplay" => no_display = v.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = v.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }
    if kind != "Application" || hidden || no_display || name.is_empty() || exec.is_empty() {
        return None;
    }
    if let Some(t) = try_exec.filter(|t| !t.is_empty()) {
        let there = if t.contains('/') { Path::new(&t).is_file() } else { crate::on_path(&t) };
        if !there {
            return None;
        }
    }
    Some(Entry { id: id.to_string(), name, exec, icon, mimes })
}

/// Every MIME-handling entry of the desktop, each `.desktop` id once (first data folder wins).
fn entries() -> &'static Vec<Entry> {
    static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        let mut by_id: std::collections::BTreeMap<String, Entry> = std::collections::BTreeMap::new();
        for d in data_dirs() {
            let Ok(rd) = std::fs::read_dir(d.join("applications")) else { continue };
            for e in rd.flatten() {
                let path = e.path();
                if path.extension().and_then(|x| x.to_str()) != Some("desktop") {
                    continue;
                }
                let Some(id) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
                if by_id.contains_key(&id) {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                if let Some(entry) = entry_of(&id, &text) {
                    by_id.insert(id, entry);
                }
            }
        }
        by_id.into_values().collect()
    })
}

/// The extension (with or without the dot) as a MIME type, from the shared mime database's globs
/// (`/usr/share/mime/globs2`, written by update-mime-database): lines of `weight:mime:type:*.ext`.
fn mime_of_ext(ext: &str) -> Option<String> {
    static GLOBS: OnceLock<Vec<(String, String)>> = OnceLock::new();
    let globs = GLOBS.get_or_init(|| {
        let mut out = Vec::new();
        for base in ["/usr/share/mime/globs2", "/usr/local/share/mime/globs2"] {
            let Ok(text) = std::fs::read_to_string(base) else { continue };
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                // weight:mime-type:glob(:flags): the weight is numeric, the type holds the one
                // slash, the glob may carry flags after a further colon
                let Some((_weight, rest)) = line.split_once(':') else { continue };
                let Some((mime, glob)) = rest.split_once(':') else { continue };
                if let Some(e) = glob.strip_prefix("*.").filter(|e| !e.contains(['*', '?', '['])) {
                    out.push((e.to_lowercase(), mime.to_string()));
                }
            }
            if !out.is_empty() {
                break;
            }
        }
        out
    });
    let ext = ext.trim_start_matches('.').to_lowercase();
    if ext.is_empty() {
        return None;
    }
    globs.iter().find(|(e, _)| *e == ext).map(|(_, m)| m.clone())
}

/// The desktop ids mimeapps.list gives for `mime`, in order: `[Default Applications]` first, then
/// `[Added Associations]`, from the user's file first (the system's mimeapps.list adds nothing over
/// the desktop entries' own order).
fn mimeapps_order(mime: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // the user's file comes first and wins: once a default is read from it the system's files add nothing
    let mut have_default = false;
    let mut paths = Vec::new();
    if let Some(d) = dirs::config_dir() {
        paths.push(d.join("mimeapps.list"));
    }
    if let Some(d) = dirs::data_dir() {
        paths.push(d.join("applications").join("mimeapps.list"));
    }
    for path in paths {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let mut section = "";
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                section = if line == "[Default Applications]" {
                    "default"
                } else if line == "[Added Associations]" {
                    "added"
                } else {
                    ""
                };
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            if k.trim() != mime {
                continue;
            }
            let ids: Vec<String> = v.split(';').filter(|s| !s.is_empty()).map(str::to_string).collect();
            if section == "default" && !have_default {
                for id in ids.into_iter().rev() {
                    if !out.iter().any(|o| *o == id) {
                        out.insert(0, id);
                    }
                }
                have_default = true;
            } else if section == "added" {
                let new_ids: Vec<String> = ids.into_iter().filter(|id| !out.iter().any(|o| *o == *id)).collect();
                out.extend(new_ids);
            }
        }
    }
    out
}


// ---------------------------------------------------------------- icons

/// The folders icon files are looked up in, in the Icon Theme spec's order: the user's first
/// (a locally installed app's icon, as PdfCraft's), then the system's.
fn icon_roots() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(h) = dirs::home_dir() {
        v.push(h.join(".icons"));
    }
    if let Some(d) = dirs::data_dir() {
        v.push(d.join("icons"));
    }
    let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for base in sys.split(':').filter(|s| !s.is_empty()) {
        v.push(PathBuf::from(base).join("icons"));
    }
    v.push(PathBuf::from("/usr/share/pixmaps"));
    v
}

/// The file of the themed icon `name` at about `size` pixels, the spec's lookup: the exact size
/// in a fixed-size folder first, then the nearest bigger one, then any size, `hicolor` before the
/// other themes (the theme of the desktop inherits it, and reading the theme's index chain is the
/// widget toolkit's work, not ours). An absolute path is used as it is.
fn icon_file(name: &str, size: u32) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    if name.starts_with('/') {
        return Some(PathBuf::from(name)).filter(|p| p.is_file());
    }
    let stem = name.strip_suffix(".png").or_else(|| name.strip_suffix(".svg")).or_else(|| name.strip_suffix(".xpm")).unwrap_or(name);
    let mut best_any: Option<(u32, PathBuf)> = None;
    let mut best_exact = None;
    for root in icon_roots() {
        // hicolor holds the apps; the other themes repeat them. Both are searched under <size>x<size>/apps
        // (the pixmaps folder is flat).
        let mut candidates = Vec::new();
        if root.ends_with("pixmaps") {
            candidates.push(root.clone());
        } else {
            for theme in ["hicolor", "Adwaita", "gnome", "Yaru", "ubuntu-mono-dark", "ubuntu-mono-light", "Humanity", "Papirus"] {
                candidates.push(root.join(theme));
            }
        }
        for themedir in candidates {
            let png = |dir: &Path| dir.join(format!("{stem}.png"));
            for size_dir in [size, 48, 32, 128, 64, 256, 24, 16, 96] {
                // (some vendors drop their icons under mimetypes instead of apps — WPS Office does)
                for layout in [
                    themedir.join(format!("{size_dir}x{size_dir}")).join("apps"),
                    themedir.join(format!("{size_dir}x{size_dir}")).join("mimetypes"),
                    themedir.join(format!("{size_dir}x{size_dir}")),
                    themedir.clone(),
                ] {
                    let f = png(&layout);
                    if f.is_file() {
                        if size_dir == size && best_exact.is_none() {
                            best_exact = Some(f.clone());
                        }
                        let dist = (size_dir as i64 - size as i64).unsigned_abs() as u32;
                        if best_any.as_ref().is_none_or(|(d, _)| dist < *d) {
                            best_any = Some((dist, f));
                        }
                    }
                }
            }
        }
    }
    best_exact.or(best_any.map(|(_, p)| p))
}

/// The pixels of `file` (a PNG) as a ShellIcon, sized down to `size` when bigger (the menu draws
/// 16-32 px; a 1024 px source would be megabytes of memory for nothing).
fn shell_icon_of(file: &Path, size: u32) -> Option<ShellIcon> {
    let img = image::open(file).ok()?.into_rgba8();
    let (mut w, mut h) = (img.width(), img.height());
    let mut img = img;
    if w > size * 2 {
        img = image::DynamicImage::ImageRgba8(img).resize(size, size, image::imageops::FilterType::Triangle).into_rgba8();
        w = img.width();
        h = img.height();
    }
    // the menu takes BGRA; a PNG decodes RGBA
    let mut bgra = img.into_raw();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    Some(ShellIcon { width: w, height: h, bgra, monochrome: false })
}

/// The file of a desktop entry's themed icon, for the chooser dialog's image column.
pub fn icon_file_of(icon_name: &str) -> Option<PathBuf> {
    icon_file(icon_name, 48)
}

/// The icon one desktop entry is shown with, looked up once per icon name (the menu asks for
/// the same programs again and again).
fn icon_for(icon_name: &str) -> Option<ShellIcon> {
    static CACHE: OnceLock<parking_lot::Mutex<std::collections::HashMap<String, Option<ShellIcon>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| parking_lot::Mutex::new(std::collections::HashMap::new()));
    if let Some(hit) = cache.lock().get(icon_name) {
        return hit.clone();
    }
    let icon = icon_file(icon_name, 48).and_then(|f| shell_icon_of(&f, 48));
    cache.lock().insert(icon_name.to_string(), icon.clone());
    icon
}

/// The entries for one extension, in menu order: mimeapps.list's order first (default at the
/// top), then everything else the type lists, alphabetical.
fn entries_for(ext: &str) -> Vec<Entry> {
    let Some(mime) = mime_of_ext(ext) else { return Vec::new() };
    let order = mimeapps_order(&mime);
    let mut out: Vec<Entry> = Vec::new();
    // mimeapps.list first, in its order (the default at the top): an association there binds the
    // program even when its `.desktop` file declares no MimeType key (AppImage launchers don't)
    for id in &order {
        if let Some(e) = entries().iter().find(|e| e.id == *id) {
            if !out.iter().any(|o: &Entry| o.id == e.id) {
                out.push(e.clone());
            }
        }
    }
    // then everything whose entry declares the type, alphabetical
    let mut rest: Vec<Entry> = entries().iter().filter(|e| e.mimes.iter().any(|m| *m == mime) && !out.iter().any(|o| o.id == e.id)).cloned().collect();
    rest.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out.extend(rest);
    out
}

pub fn handlers(ext: &str) -> Vec<App> {
    entries_for(ext)
        .into_iter()
        .map(|e| App { name: e.name, icon_location: e.icon.clone(), icon_index: 0, icon: icon_for(&e.icon) })
        .collect()
}

pub fn ext_for_items(items: &[PathBuf]) -> Option<String> {
    let ext = |p: &Path| p.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase()));
    let first = ext(items.first()?)?;
    items.iter().all(|p| ext(p).as_ref() == Some(&first)).then_some(first)
}

/// An `Exec=` line as a program and its arguments, with the files in place of the file field
/// codes (`%f` one file, `%F` all as separate arguments, `%u`/`%U` as URIs): the spec's expansion.
fn exec_argv_files(exec: &str, files: &[PathBuf]) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut file_used = false;
    for w in crate::thumbnails::split_args(exec) {
        match w.as_str() {
            "%f" | "%u" => {
                if let Some(f) = files.first() {
                    out.push(f.to_string_lossy().into_owned());
                    file_used = true;
                }
            }
            "%F" | "%U" => {
                out.extend(files.iter().map(|f| f.to_string_lossy().into_owned()));
                file_used = true;
            }
            _ => {
                // deprecated file codes go with their argument (the spec: they are removed)
                if matches!(w.as_str(), "%d" | "%D" | "%n" | "%N" | "%v" | "%m") {
                    continue;
                }
                if !w.contains("%i") {
                    out.push(w);
                }
            }
        }
    }
    // no file code at all (the spec says one should be there, but entries in the wild drop it): the files follow the arguments
    if !file_used {
        out.extend(files.iter().map(|f| f.to_string_lossy().into_owned()));
    }
    (!out.is_empty()).then_some(out)
}

/// Starts `argv` detached and reaped on its own thread (the same pattern `shell::open` uses).
fn spawn(argv: &[String]) -> anyhow::Result<()> {
    let mut child = std::process::Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| anyhow::anyhow!("{}: {e}", argv[0]))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Starts the handler named `name` (the display name `handlers` gave) with the files.
pub fn invoke(ext: &str, name: &str, items: &[PathBuf]) -> anyhow::Result<()> {
    let entry = entries_for(ext)
        .into_iter()
        .find(|e| e.name == name)
        .ok_or_else(|| anyhow::anyhow!("no handler named {name:?} for {ext}"))?;
    let argv = exec_argv_files(&entry.exec, items).ok_or_else(|| anyhow::anyhow!("{}: empty Exec=", entry.id))?;
    spawn(&argv)
}

/// Every application of the desktop with its Exec line, for the "choose another app" fallback:
/// the programs that registered no type for this file may still open it.
pub fn all_apps() -> Vec<App> {
    entries()
        .iter()
        .map(|e| App { name: e.name.clone(), icon_location: e.icon.clone(), icon_index: 0, icon: icon_for(&e.icon) })
        .collect()
}

/// Starts an application by its display name with the files, searched in the whole desktop (the
/// chooser's answer, which may not be a registered handler of the type).
pub fn invoke_any(name: &str, items: &[PathBuf]) -> anyhow::Result<()> {
    let entry = entries().iter().find(|e| e.name == name).ok_or_else(|| anyhow::anyhow!("no application named {name:?}"))?;
    let argv = exec_argv_files(&entry.exec, items).ok_or_else(|| anyhow::anyhow!("{}: empty Exec=", entry.id))?;
    spawn(&argv)
}

/// "Choose the default application": zenity (the desktop's dialog tool) lists the type's handlers
/// first, then every other application; the pick becomes the type's default (`xdg-mime default`,
/// the same the desktop's own settings write) and opens the file with it at once.
pub fn choose_default_and_open(ext: &str, items: &[PathBuf]) {
    let mime = mime_of_ext(ext).unwrap_or_default();
    let mut names: Vec<String> = handlers(ext).into_iter().map(|a| a.name).collect();
    for a in all_apps() {
        if !names.iter().any(|n| *n == a.name) {
            names.push(a.name);
        }
    }
    if names.is_empty() {
        return;
    }
    let file = items.first().cloned().unwrap_or_default().to_string_lossy().into_owned();
    let ext = ext.to_string();
    let items: Vec<PathBuf> = items.to_vec();
    // each row is the program's icon file (the image column) and its name; print-column pins the output to the name
    let rows: Vec<(String, String)> = names
        .iter()
        .map(|n| {
            let icon = entries_for(&ext)
                .into_iter()
                .chain(entries().iter().cloned())
                .find(|e| e.name == *n)
                .and_then(|e| icon_file(&e.icon, 48))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            (icon, n.clone())
        })
        .collect();
    std::thread::spawn(move || {
        let mut cmd = std::process::Command::new("zenity");
        cmd.args(["--list", "--imagelist", "--print-column", "2", "--title", "Set default application", "--text", &file, "--column", "", "--column", "Application", "--hide-header"])
            .args(["--width", "400", "--height", "480"])
            .args(rows.iter().flat_map(|(i, n)| [i.as_str(), n.as_str()]))
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let Ok(out) = cmd.output() else { return };
        if !out.status.success() {
            return;
        }
        let pick = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if pick.is_empty() {
            return;
        }
        if !mime.is_empty() {
            if let Some(id) = desktop_id_of(&ext, &pick).or_else(|| entries().iter().find(|e| e.name == pick).map(|e| e.id.clone())) {
                if let Err(e) = set_default_handler(&id, &mime) {
                    log::warn!("set default {id} for {mime}: {e:#}");
                }
            }
        }
        if let Err(e) = invoke_any(&pick, &items).or_else(|_| invoke(&ext, &pick, &items)) {
            log::warn!("open with {pick:?}: {e:#}");
        }
    });
}


/// The `.desktop` id of the handler named `name` for `ext` (as `mimeapps.list` writes it).
pub fn desktop_id_of(ext: &str, name: &str) -> Option<String> {
    entries_for(ext).into_iter().find(|e| e.name == name).map(|e| e.id)
}

/// The extension as a MIME type (exposed for the "set as default" menu command).
pub fn mime_type_of(ext: &str) -> Option<String> {
    mime_of_ext(ext)
}

/// Makes the program of desktop id `desktop_id` the default application of `mime` (the same
/// `xdg-mime default` writes into mimeapps.list, and what the desktop itself uses).
pub fn set_default_handler(desktop_id: &str, mime: &str) -> anyhow::Result<()> {
    let ok = std::process::Command::new("xdg-mime")
        .args(["default", desktop_id, mime])
        .status()
        .map_err(|e| anyhow::anyhow!("xdg-mime (xdg-utils) could not be started: {e}"))?
        .success();
    anyhow::ensure!(ok, "xdg-mime could not set {desktop_id} as the default of {mime}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exec_line_takes_the_files() {
        let f = vec![PathBuf::from("/tmp/a b.pdf")];
        assert_eq!(exec_argv_files("evince %f", &f).unwrap(), vec!["evince", "/tmp/a b.pdf"]);
        assert_eq!(exec_argv_files("/usr/bin/wps %F -o", &[PathBuf::from("/x.doc"), PathBuf::from("/y.doc")]).unwrap(), vec!["/usr/bin/wps", "/x.doc", "/y.doc", "-o"]);
        // no file code: the files are appended
        assert_eq!(exec_argv_files("qpdfview --unique", &f).unwrap(), vec!["qpdfview", "--unique", "/tmp/a b.pdf"]);
    }



    #[test]
    fn the_shared_database_maps_the_common_extensions() {
        // (skipped without the system's mime database, as in a container)
        if !Path::new("/usr/share/mime/globs2").exists() {
            return;
        }
        assert_eq!(mime_of_ext(".pdf").as_deref(), Some("application/pdf"));
        assert_eq!(mime_of_ext("txt").as_deref(), Some("text/plain"));
    }
}
