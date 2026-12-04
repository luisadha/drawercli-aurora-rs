use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};

const UA: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/120 Safari/537.36";

fn shortcuts_dir() -> PathBuf {
    let home = env::var("HOME").unwrap_or_else(|_| {
        eprintln!("HOME is not defined");
        exit(1);
    });
    PathBuf::from(home).join(".shortcuts")
}

fn cache_dir() -> PathBuf {
    PathBuf::from(env::var("HOME").unwrap_or_default())
        .join(".cache")
        .join("drawercli-aurora-rs-img")
}

/// Setara dengan manipulasi string bash: ambil package name dari baris `am start ... -n ...`
fn package_from_file(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    let line = content.lines().next()?;
    if !line.contains("am start") {
        return None;
    }
    let idx = line.find("-n ")?;
    let mut s = &line[idx + 3..];
    s = s.strip_prefix('"').unwrap_or(s);
    if let Some(i) = s.find('/') {
        s = &s[..i];
    }
    s = s.strip_suffix('"').unwrap_or(s);
    if let Some(i) = s.find(' ') {
        s = &s[..i];
    }
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

fn curl_text(url: &str) -> Option<String> {
    let out = Command::new("curl")
        .args(["-fsL", "--max-time", "8", "-A", UA, url])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        None
    }
}

fn find_icon_url(pkg: &str) -> Option<String> {
    // 1. Google Play: og:image, minta 128px
    let play = format!("https://play.google.com/store/apps/details?id={}&hl=en", pkg);
    if let Some(html) = curl_text(&play) {
        let marker = "<meta property=\"og:image\" content=\"";
        if let Some(i) = html.find(marker) {
            let rest = &html[i + marker.len()..];
            if let Some(j) = rest.find('"') {
                let url = &rest[..j];
                let base = url.split('=').next().unwrap_or(url);
                if !base.is_empty() {
                    return Some(format!("{}=s128", base));
                }
            }
        }
    }

    // 2. Fallback: F-Droid
    let fdroid = format!("https://f-droid.org/en/packages/{}/", pkg);
    if let Some(html) = curl_text(&fdroid) {
        if let Some(i) = html.find("<img class=\"package-icon\"") {
            let tag_rest = &html[i..];
            let tag = &tag_rest[..tag_rest.find('>').unwrap_or(tag_rest.len())];
            if let Some(k) = tag.find("src=\"") {
                let r = &tag[k + 5..];
                if let Some(e) = r.find('"') {
                    let src = &r[..e];
                    return Some(if src.starts_with('/') {
                        format!("https://f-droid.org{}", src)
                    } else {
                        src.to_string()
                    });
                }
            }
        }
    }
    None
}

/// Ambil ikon (dengan cache). Kalau gagal, tulis penanda .none supaya tidak
/// mengulang unduhan setiap kursor fzf berpindah.
fn get_icon(pkg: &str) -> Option<PathBuf> {
    let cache = cache_dir();
    fs::create_dir_all(&cache).ok()?;
    let out = cache.join(format!("{}.png", pkg));
    let none = cache.join(format!("{}.none", pkg));

    if fs::metadata(&out).map(|m| m.len() > 0).unwrap_or(false) {
        return Some(out);
    }
    if none.exists() {
        return None;
    }

    let ok = find_icon_url(pkg)
        .and_then(|url| {
            Command::new("curl")
                .args(["-fsL", "--max-time", "10", "-A", UA, &url, "-o"])
                .arg(&out)
                .stderr(Stdio::null())
                .status()
                .ok()
        })
        .map(|s| s.success())
        .unwrap_or(false);

    if ok && fs::metadata(&out).map(|m| m.len() > 0).unwrap_or(false) {
        Some(out)
    } else {
        let _ = fs::remove_file(&out);
        let _ = fs::write(&none, "");
        None
    }
}

fn show_icon(img: &Path) {
    let cols: u32 = env::var("FZF_PREVIEW_COLUMNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(40);
    let lines: u32 = env::var("FZF_PREVIEW_LINES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);
    let size = format!("{}x{}", cols.min(40), (lines / 2).max(5));
    let _ = Command::new("chafa").args(["-s", &size]).arg(img).status();
}

/// Mode: preview <nama-file>
fn preview(name: &str) {
    let dir = shortcuts_dir();
    let path = dir.join(name);

    match package_from_file(&path) {
        Some(pkg) => {
            if let Some(img) = get_icon(&pkg) {
                show_icon(&img);
                println!();
            }
            println!("{}", pkg);
        }
        None => {
            // Bukan format am start (mis. bash --init-file): tampilkan isi aslinya
            match fs::read_to_string(&path) {
                Ok(c) => print!("{}", c),
                Err(e) => eprintln!("cannot read {}: {}", name, e),
            }
        }
    }
}

/// Tulis satu file berisi semua informasi: ~/.shortcuts/.aurora/index.tsv
fn write_index(dir: &Path, names: &[String]) {
    let aurora = dir.join(".aurora");
    if fs::create_dir_all(&aurora).is_err() {
        return;
    }
    let mut buf = String::new();
    for n in names {
        if let Some(pkg) = package_from_file(&dir.join(n)) {
            buf.push_str(&format!("{}\t{}\n", n, pkg));
        }
    }
    let _ = fs::write(aurora.join("index.tsv"), buf);
}

/// Mode utama: picker
fn picker() {
    let dir = shortcuts_dir();
    if !dir.is_dir() {
        eprintln!("Directory {} does not exist", dir.display());
        exit(1);
    }

    // setara ls -1 (file biasa, tanpa file/folder tersembunyi)
    let mut names: Vec<String> = fs::read_dir(&dir)
        .expect("failed to read directory")
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort();

    write_index(&dir, &names);

    let me = env::current_exe().expect("cannot find own path");
    let preview_cmd = format!("'{}' preview {{}}", me.display());

    let mut fzf = Command::new("fzf")
        .args([
            "--prompt=applications> ",
            "--preview",
            &preview_cmd,
            "--preview-window=right:50%",
        ])
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("fzf is not installed (pkg install fzf)");

    fzf.stdin
        .take()
        .unwrap()
        .write_all(names.join("\n").as_bytes())
        .expect("failed to send the list to fzf");

    let out = fzf.wait_with_output().expect("fzf failed");
    if !out.status.success() {
        return; // Esc / Ctrl-C / no match
    }

    let chosen = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if chosen.is_empty() {
        return;
    }

    // xargs -a "$dir/$chosen" | sh
    let mut xargs = Command::new("xargs")
        .arg("-a")
        .arg(dir.join(&chosen))
        .stdout(Stdio::piped())
        .spawn()
        .expect("failed to run xargs");

    let status = Command::new("sh")
        .stdin(xargs.stdout.take().unwrap())
        .status()
        .expect("failed to run sh");

    let _ = xargs.wait();
    exit(status.code().unwrap_or(1));
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("preview") => match args.get(1) {
            Some(name) => preview(name),
            None => {
                eprintln!("usage: preview <name>");
                exit(2);
            }
        },
        _ => picker(),
    }
}
