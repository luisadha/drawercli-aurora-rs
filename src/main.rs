mod license;

use std::env;
use std::fs;
use std::io::{IsTerminal, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

const VERSION: &str = match option_env!("CARGO_PKG_VERSION") {
    Some(v) => v,
    None => "1.0.4",
};

const EDITION: &str = "free";

/// Ditampilkan oleh --unlock
fn mode_info() -> String {
    "mode: blocks".to_string()
}

const UA: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/120 Safari/537.36";

/// Lebar ikon dalam kolom (tinggi = setengahnya)
const MIN_W: usize = 4;
const MAX_W: usize = 40;
/// Langkah + dan - dalam persen. Angka 1-9 dan 0 = langsung 10%-90% dan 100%.
const STEP_PCT: usize = 25;
/// Nama entri khusus (tidak bentrok dengan file karena diawali titik)
const EXIT_ENTRY: &str = ".exit";
const UNSET_ENTRY: &str = ".unset";

fn home() -> PathBuf {
    PathBuf::from(env::var("HOME").unwrap_or_else(|_| "/data/data/com.termux/files/home".into()))
}

/// Symlink yang dibuat chsh
fn login_shell_link() -> PathBuf {
    home().join(".termux").join("shell")
}

/// Benar kalau login shell sekarang adalah drawercli
fn is_login_shell() -> bool {
    fs::read_link(login_shell_link())
        .map(|t| t.file_name().is_some_and(|n| n.to_string_lossy().starts_with("drawercli")))
        .unwrap_or(false)
}

fn shortcuts_dir() -> PathBuf {
    home().join(".shortcuts")
}

fn cache_dir() -> PathBuf {
    home().join(".cache").join("drawercli-aurora-rs-img")
}

/// Shell asli. SHELL bisa menunjuk ke drawercli sendiri (setelah chsh), jadi jangan dipakai.
fn real_shell() -> PathBuf {
    let bash = env::var("PREFIX")
        .map(|p| PathBuf::from(p).join("bin/bash"))
        .unwrap_or_default();
    if bash.is_file() {
        bash
    } else {
        PathBuf::from("bash")
    }
}

/// Command dengan SHELL sudah diarahkan ke bash
fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(program);
    c.env("SHELL", real_shell());
    c
}

/// Ganti proses ini dengan bash (hanya kembali kalau gagal)
fn exec_shell(args: &[String]) -> ! {
    let err = command(real_shell()).args(args).exec();
    eprintln!("drawercli: cannot run bash: {}", err);
    // cadangan terakhir supaya sesi Termux tidak terkunci
    let err = Command::new("/system/bin/sh").args(args).exec();
    eprintln!("drawercli: cannot run sh: {}", err);
    exit(127);
}

/// Ambil package name dari baris `am start ... -n pkg/Activity`
fn package_from_file(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    let line = content
        .lines()
        .find(|l| !l.trim_start().starts_with('#') && l.contains("am start"))?;
    let idx = line.find("-n ")?;
    let s = line[idx + 3..].trim_start_matches([' ', '"', '\'']);
    let pkg: String = s
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_')
        .collect();
    if pkg.is_empty() {
        None
    } else {
        Some(pkg)
    }
}

fn curl_text(url: &str) -> Option<String> {
    let out = Command::new("curl")
        .args(["-fsL", "--connect-timeout", "4", "--max-time", "8", "-A", UA, url])
        .stdin(Stdio::null())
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
    // 1. Google Play: og:image, 128px, paksa PNG (-rp)
    let play = format!("https://play.google.com/store/apps/details?id={}&hl=en", pkg);
    if let Some(html) = curl_text(&play) {
        let marker = "<meta property=\"og:image\" content=\"";
        if let Some(i) = html.find(marker) {
            let rest = &html[i + marker.len()..];
            if let Some(j) = rest.find('"') {
                let url = &rest[..j];
                let base = url.split('=').next().unwrap_or(url);
                if !base.is_empty() {
                    return Some(format!("{}=s256-rp", base));
                }
            }
        }
    }

    // 2. Fallback: F-Droid
    let fdroid = format!("https://f-droid.org/en/packages/{}/", pkg);
    let html = curl_text(&fdroid)?;
    let i = html.find("<img class=\"package-icon\"")?;
    let tag_rest = &html[i..];
    let tag = &tag_rest[..tag_rest.find('>').unwrap_or(tag_rest.len())];
    let r = &tag[tag.find("src=\"")? + 5..];
    let src = &r[..r.find('"')?];
    Some(if src.starts_with('/') {
        format!("https://f-droid.org{}", src)
    } else {
        src.to_string()
    })
}

fn has_data(p: &Path) -> bool {
    fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false)
}

/// Ikon dari cache, atau unduh. Kegagalan diingat 1 hari saja.
fn get_icon(pkg: &str) -> Option<PathBuf> {
    let cache = cache_dir();
    fs::create_dir_all(&cache).ok()?;
    let out = cache.join(format!("{}.256.png", pkg));
    let miss = cache.join(format!("{}.256.miss", pkg));

    if has_data(&out) {
        return Some(out);
    }
    let recently_failed = fs::metadata(&miss)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map(|age| age < Duration::from_secs(24 * 3600))
        .unwrap_or(false);
    if recently_failed {
        return None;
    }

    let tmp = cache.join(format!("{}.tmp", pkg));
    let ok = find_icon_url(pkg)
        .and_then(|url| {
            Command::new("curl")
                .args(["-fsL", "--connect-timeout", "4", "--max-time", "10", "-A", UA, &url, "-o"])
                .arg(&tmp)
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .ok()
        })
        .map(|s| s.success())
        .unwrap_or(false);

    if ok && has_data(&tmp) && fs::rename(&tmp, &out).is_ok() {
        let _ = fs::remove_file(&miss);
        Some(out)
    } else {
        let _ = fs::remove_file(&tmp);
        let _ = fs::write(&miss, "");
        None
    }
}

/// Pembaca PNG + zlib sederhana (hanya std), pengganti chafa
mod png {
    pub struct Image {
        pub w: usize,
        pub h: usize,
        pub rgba: Vec<[u8; 4]>,
    }

    struct Bits<'a> {
        data: &'a [u8],
        pos: usize,
        buf: u32,
        n: u32,
    }

    impl Bits<'_> {
        fn get(&mut self, count: u32) -> Option<u32> {
            while self.n < count {
                self.buf |= (*self.data.get(self.pos)? as u32) << self.n;
                self.pos += 1;
                self.n += 8;
            }
            let v = self.buf & ((1u32 << count) - 1);
            self.buf >>= count;
            self.n -= count;
            Some(v)
        }
    }

    /// Tabel Huffman kanonik: jumlah kode per panjang + simbol terurut
    struct Huff {
        count: [u16; 16],
        sym: Vec<u16>,
    }

    impl Huff {
        fn new(lens: &[u8]) -> Huff {
            let mut count = [0u16; 16];
            for &l in lens {
                count[l as usize] += 1;
            }
            count[0] = 0;
            let mut sym = Vec::new();
            for len in 1..16u8 {
                for (i, &l) in lens.iter().enumerate() {
                    if l == len {
                        sym.push(i as u16);
                    }
                }
            }
            Huff { count, sym }
        }

        fn decode(&self, b: &mut Bits) -> Option<u16> {
            let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
            for len in 1..16 {
                code |= b.get(1)? as i32;
                let c = self.count[len] as i32;
                if code - first < c {
                    return self.sym.get((index + code - first) as usize).copied();
                }
                index += c;
                first = (first + c) << 1;
                code <<= 1;
            }
            None
        }
    }

    fn inflate(data: &[u8], limit: usize) -> Option<Vec<u8>> {
        const LBASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
        const LEXT: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
        const DBASE: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
        const DEXT: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
        const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

        let mut b = Bits { data, pos: 2, buf: 0, n: 0 }; // lewati header zlib
        let mut out = Vec::new();
        loop {
            let last = b.get(1)?;
            let kind = b.get(2)?;
            if kind == 0 {
                b.buf = 0;
                b.n = 0;
                let len = b.get(16)? as usize;
                b.get(16)?;
                out.extend_from_slice(data.get(b.pos..b.pos + len)?);
                b.pos += len;
            } else if kind < 3 {
                let (lit, dist) = if kind == 1 {
                    let mut l = [8u8; 288];
                    l[144..256].fill(9);
                    l[256..280].fill(7);
                    (Huff::new(&l), Huff::new(&[5u8; 30]))
                } else {
                    let hlit = b.get(5)? as usize + 257;
                    let hdist = b.get(5)? as usize + 1;
                    let hclen = b.get(4)? as usize + 4;
                    let mut cl = [0u8; 19];
                    for &i in ORDER.iter().take(hclen) {
                        cl[i] = b.get(3)? as u8;
                    }
                    let clh = Huff::new(&cl);
                    let mut lens = Vec::new();
                    while lens.len() < hlit + hdist {
                        let (val, rep) = match clh.decode(&mut b)? {
                            v @ 0..=15 => (v as u8, 1),
                            16 => (*lens.last()?, 3 + b.get(2)?),
                            17 => (0, 3 + b.get(3)?),
                            _ => (0, 11 + b.get(7)?),
                        };
                        for _ in 0..rep {
                            lens.push(val);
                        }
                    }
                    (Huff::new(lens.get(..hlit)?), Huff::new(lens.get(hlit..)?))
                };
                loop {
                    let sym = lit.decode(&mut b)? as usize;
                    if sym == 256 {
                        break;
                    }
                    if sym < 256 {
                        out.push(sym as u8);
                    } else {
                        let i = sym - 257;
                        let len = *LBASE.get(i)? as usize + b.get(LEXT[i] as u32)? as usize;
                        let d = dist.decode(&mut b)? as usize;
                        let back = *DBASE.get(d)? as usize + b.get(DEXT[d] as u32)? as usize;
                        let start = out.len().checked_sub(back)?;
                        for k in 0..len {
                            let byte = out[start + k];
                            out.push(byte);
                        }
                    }
                    if out.len() > limit {
                        return None;
                    }
                }
            } else {
                return None;
            }
            if last == 1 {
                return Some(out);
            }
        }
    }

    fn paeth(a: u8, b: u8, c: u8) -> u8 {
        let p = a as i32 + b as i32 - c as i32;
        let (pa, pb, pc) = ((p - a as i32).abs(), (p - b as i32).abs(), (p - c as i32).abs());
        if pa <= pb && pa <= pc {
            a
        } else if pb <= pc {
            b
        } else {
            c
        }
    }

    pub fn decode(file: &[u8]) -> Option<Image> {
        if !file.starts_with(b"\x89PNG\r\n\x1a\n") {
            return None;
        }
        let (mut w, mut h, mut depth, mut color, mut interlace) = (0, 0, 0, 0, 0);
        let (mut plte, mut trns, mut idat) = (Vec::new(), Vec::new(), Vec::new());
        let mut p = 8;
        while p + 8 <= file.len() {
            let len = u32::from_be_bytes(file[p..p + 4].try_into().ok()?) as usize;
            let kind = &file[p + 4..p + 8];
            let body = file.get(p + 8..(p + 8).checked_add(len)?)?;
            match kind {
                b"IHDR" if len == 13 => {
                    w = u32::from_be_bytes(body[0..4].try_into().ok()?) as usize;
                    h = u32::from_be_bytes(body[4..8].try_into().ok()?) as usize;
                    depth = body[8] as usize;
                    color = body[9];
                    interlace = body[12];
                }
                b"PLTE" => plte = body.to_vec(),
                b"tRNS" => trns = body.to_vec(),
                b"IDAT" => idat.extend_from_slice(body),
                b"IEND" => break,
                _ => {}
            }
            p += len + 12;
        }
        if w == 0 || h == 0 || w > 2048 || h > 2048 || ![1, 2, 4, 8, 16].contains(&depth) {
            return None;
        }
        let channels = match color {
            0 | 3 => 1,
            2 => 3,
            4 => 2,
            6 => 4,
            _ => return None,
        };
        let raw = inflate(&idat, w * h * 8 + h * 8 + 64)?;
        let bpp = (channels * depth).div_ceil(8);

        // (x0, y0, dx, dy): gambar biasa satu lintasan, Adam7 tujuh lintasan
        let passes: &[(usize, usize, usize, usize)] = if interlace == 0 {
            &[(0, 0, 1, 1)]
        } else {
            &[(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]
        };
        let mut rgba = vec![[0u8; 4]; w * h];
        let mut pos = 0;
        for &(x0, y0, dx, dy) in passes {
            let pw = (w + dx - 1 - x0) / dx;
            let ph = (h + dy - 1 - y0) / dy;
            if pw == 0 || ph == 0 {
                continue;
            }
            let stride = (pw * channels * depth).div_ceil(8);
            let mut prev = vec![0u8; stride];
            for row in 0..ph {
                let filter = *raw.get(pos)?;
                let mut line = raw.get(pos + 1..pos + 1 + stride)?.to_vec();
                pos += 1 + stride;
                for i in 0..stride {
                    let a = if i >= bpp { line[i - bpp] } else { 0 };
                    let b = prev[i];
                    let c = if i >= bpp { prev[i - bpp] } else { 0 };
                    line[i] = line[i].wrapping_add(match filter {
                        1 => a,
                        2 => b,
                        3 => ((a as u16 + b as u16) / 2) as u8,
                        4 => paeth(a, b, c),
                        _ => 0,
                    });
                }
                let sample = |i: usize| -> u16 {
                    match depth {
                        8 => line[i] as u16,
                        16 => u16::from_be_bytes([line[2 * i], line[2 * i + 1]]),
                        _ => {
                            let shift = 8 - depth - (i * depth) % 8;
                            ((line[i * depth / 8] >> shift) & ((1 << depth) - 1)) as u16
                        }
                    }
                };
                let to8 = |v: u16| -> u8 {
                    match depth {
                        16 => (v >> 8) as u8,
                        8 => v as u8,
                        _ => (v * 255 / ((1 << depth) - 1)) as u8,
                    }
                };
                // warna transparan untuk gambar abu-abu / RGB
                let key = |k: usize| trns.get(2 * k..2 * k + 2).map(|t| u16::from_be_bytes([t[0], t[1]]));
                for x in 0..pw {
                    let i = x * channels;
                    let px = match color {
                        0 => {
                            let v = sample(i);
                            let g = to8(v);
                            [g, g, g, if key(0) == Some(v) { 0 } else { 255 }]
                        }
                        2 => {
                            let v = [sample(i), sample(i + 1), sample(i + 2)];
                            let clear = (0..3).all(|k| key(k) == Some(v[k]));
                            [to8(v[0]), to8(v[1]), to8(v[2]), if clear { 0 } else { 255 }]
                        }
                        3 => {
                            let n = sample(i) as usize;
                            let c = plte.get(3 * n..3 * n + 3)?;
                            [c[0], c[1], c[2], trns.get(n).copied().unwrap_or(255)]
                        }
                        4 => {
                            let g = to8(sample(i));
                            [g, g, g, to8(sample(i + 1))]
                        }
                        _ => [to8(sample(i)), to8(sample(i + 1)), to8(sample(i + 2)), to8(sample(i + 3))],
                    };
                    rgba[(y0 + row * dy) * w + x0 + x * dx] = px;
                }
                prev = line;
            }
        }
        Some(Image { w, h, rgba })
    }
}

/// Perkecil dengan rata-rata area. None = piksel transparan.
fn shrink(img: &png::Image, w: usize, h: usize) -> Vec<Option<[u32; 3]>> {
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let y0 = y * img.h / h;
        let y1 = ((y + 1) * img.h / h).max(y0 + 1);
        for x in 0..w {
            let x0 = x * img.w / w;
            let x1 = ((x + 1) * img.w / w).max(x0 + 1);
            let (mut sum, mut alpha, mut n) = ([0u32; 3], 0u32, 0u32);
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let p = img.rgba[sy * img.w + sx];
                    let a = p[3] as u32;
                    for k in 0..3 {
                        sum[k] += p[k] as u32 * a;
                    }
                    alpha += a;
                    n += 1;
                }
            }
            out.push((alpha / n >= 128).then(|| [sum[0] / alpha, sum[1] / alpha, sum[2] / alpha]));
        }
    }
    out
}

fn average(px: &[Option<[u32; 3]>; 4], mask: usize) -> [u32; 3] {
    let mut sum = [0u32; 3];
    let mut n = 0;
    for (i, p) in px.iter().enumerate() {
        if let (true, Some(c)) = (mask & (1 << i) != 0, p) {
            for k in 0..3 {
                sum[k] += c[k];
            }
            n += 1;
        }
    }
    let n = n.max(1);
    [sum[0] / n, sum[1] / n, sum[2] / n]
}

/// Satu karakter = 2x2 piksel dengan dua warna (depan dan latar)
fn cell(px: [Option<[u32; 3]>; 4]) -> String {
    // bit: 0 kiri-atas, 1 kanan-atas, 2 kiri-bawah, 3 kanan-bawah
    const GLYPH: [char; 16] = [' ', '▘', '▝', '▀', '▖', '▌', '▞', '▛', '▗', '▚', '▐', '▜', '▄', '▙', '▟', '█'];
    let solid = (0..4).filter(|&i| px[i].is_some()).fold(0, |m, i| m | 1 << i);
    let fg = |c: [u32; 3]| format!("\x1b[38;2;{};{};{}m", c[0], c[1], c[2]);
    if solid == 0 {
        return "\x1b[0m ".to_string();
    }
    if solid != 15 {
        // ada bagian transparan: latar dibiarkan sesuai terminal
        return format!("\x1b[0m{}{}", fg(average(&px, solid)), GLYPH[solid]);
    }
    // cari pembagian dua warna dengan selisih terkecil
    let mut best = (u32::MAX, 15);
    for mask in (8..16).rev() { // warna rata jadi blok penuh
        let (a, b) = (average(&px, mask), average(&px, 15 ^ mask));
        let mut error = 0;
        for (i, p) in px.iter().flatten().enumerate() {
            let c = if mask & (1 << i) != 0 { a } else { b };
            error += (0..3).map(|k| p[k].abs_diff(c[k]).pow(2)).sum::<u32>();
        }
        if error < best.0 {
            best = (error, mask);
        }
    }
    let mask = best.1;
    let (a, b) = (average(&px, mask), average(&px, 15 ^ mask));
    let bg = if mask == 15 {
        "\x1b[49m".to_string()
    } else {
        format!("\x1b[48;2;{};{};{}m", b[0], b[1], b[2])
    };
    format!("{}{}{}", fg(a), bg, GLYPH[mask])
}

/// Gambar ikon menjadi baris-baris karakter berwarna selebar `w` kolom
fn render_icon(img: &Path, w: usize) -> Option<Vec<(String, usize)>> {
    let Some(pic) = fs::read(img).ok().and_then(|d| png::decode(&d)) else {
        // bukan PNG yang bisa dibaca: buang, coba unduh lagi besok
        let _ = fs::remove_file(img);
        let _ = fs::write(img.with_extension("miss"), "");
        return None;
    };
    let h = w / 2;
    let px = shrink(&pic, w * 2, h * 2);
    Some(
        (0..h)
            .map(|y| {
                let line: String = (0..w)
                    .map(|x| {
                        let i = y * 4 * w + x * 2;
                        cell([px[i], px[i + 1], px[i + 2 * w], px[i + 2 * w + 1]])
                    })
                    .collect();
                (line + "\x1b[0m", w)
            })
            .collect(),
    )
}

/// Font mini 3x5; tiap angka = satu baris (bit 4 = kiri, 1 = kanan)
fn glyph(c: char) -> [u8; 5] {
    match c.to_ascii_uppercase() {
        'A' => [2, 5, 7, 5, 5], 'B' => [6, 5, 6, 5, 6], 'C' => [3, 4, 4, 4, 3], 'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7], 'F' => [7, 4, 6, 4, 4], 'G' => [3, 4, 5, 5, 3], 'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7], 'J' => [1, 1, 1, 5, 2], 'K' => [5, 5, 6, 5, 5], 'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5], 'N' => [6, 5, 5, 5, 5], 'O' => [2, 5, 5, 5, 2], 'P' => [6, 5, 6, 4, 4],
        'Q' => [2, 5, 5, 7, 3], 'R' => [6, 5, 6, 5, 5], 'S' => [3, 4, 2, 1, 6], 'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7], 'V' => [5, 5, 5, 5, 2], 'W' => [5, 5, 7, 7, 5], 'X' => [5, 5, 2, 5, 5],
        'Y' => [5, 5, 2, 2, 2], 'Z' => [7, 1, 2, 4, 7],
        '0' => [7, 5, 5, 5, 7], '1' => [2, 6, 2, 2, 7], '2' => [6, 1, 2, 4, 7], '3' => [6, 1, 2, 1, 6],
        '4' => [5, 5, 7, 1, 1], '5' => [7, 4, 6, 1, 6], '6' => [3, 4, 7, 5, 7], '7' => [7, 1, 2, 2, 2],
        '8' => [7, 5, 7, 5, 7], '9' => [7, 5, 7, 1, 6],
        '-' => [0, 0, 7, 0, 0], '_' => [0, 0, 0, 0, 7], '.' => [0, 0, 0, 0, 2], '+' => [0, 2, 7, 2, 0],
        ' ' => [0; 5],
        _ => [7, 1, 2, 0, 2],
    }
}

/// Satu baris huruf besar. Skala 1 = 3x3 karakter per huruf, skala 2 = 6x5.
fn big_text(text: &[char], scale: usize) -> Vec<String> {
    let glyphs: Vec<[u8; 5]> = text.iter().map(|&c| glyph(c)).collect();
    let pixel = |g: &[u8; 5], x: usize, y: usize| y < 5 * scale && g[y / scale] & (4 >> (x / scale)) != 0;
    (0..(5 * scale).div_ceil(2))
        .map(|row| {
            let mut line = String::new();
            for g in &glyphs {
                for x in 0..3 * scale {
                    line.push(match (pixel(g, x, row * 2), pixel(g, x, row * 2 + 1)) {
                        (true, true) => '█',
                        (true, false) => '▀',
                        (false, true) => '▄',
                        _ => ' ',
                    });
                }
                line.push(' ');
            }
            line
        })
        .collect()
}

/// Isi kolom label: huruf besar + nama kecil (tetap ada supaya pencarian jalan)
fn label_rows(label: &str, width: usize, height: usize) -> Vec<String> {
    let name = label.strip_suffix(".sh").unwrap_or(label);
    let chars: Vec<char> = name.chars().collect();
    let small = format!("\x1b[2m{}\x1b[0m", label);
    let plain = vec![format!("\x1b[1m{}\x1b[0m", label)];

    let fits = |scale: usize| (width + 1) / (3 * scale + 1);
    // skala 2 kalau nama muat utuh dalam satu baris
    let scale = if height >= 6 && chars.len() <= fits(2) { 2 } else { 1 };
    let per_line = fits(scale);
    let big_h = (5 * scale).div_ceil(2);
    // sisakan satu baris untuk nama kecil
    let max_lines = height.saturating_sub(1) / big_h;
    if per_line < 3 || max_lines == 0 {
        return plain;
    }

    let mut rows = Vec::new();
    let mut rest = &chars[..];
    for _ in 0..max_lines {
        if rest.is_empty() {
            break;
        }
        let mut end = rest.len().min(per_line);
        let mut skip = end;
        if rest.len() > per_line {
            // usahakan putus di spasi / tanda hubung
            if let Some(i) = rest[..=per_line].iter().rposition(|c| " -_".contains(*c)) {
                if i > 0 {
                    end = i;
                    skip = i + 1;
                }
            }
        }
        rows.extend(big_text(&rest[..end], scale));
        rest = &rest[skip..];
    }
    rows.push(small);
    rows
}


// ---------------------------------------------------------------------------
// Konfigurasi: ~/.config/drawercli/config.toml (subset TOML: string, angka, array string)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Config {
    /// opsi fzf tambahan; dipasang paling akhir sehingga menang atas bawaan
    fzf_opts: Vec<String>,
    /// zoom awal (persen) kalau belum pernah mengatur zoom
    zoom: Option<usize>,
}

fn config_path() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".config"))
        .join("drawercli")
        .join("config.toml")
}

/// Pecah isi array/string TOML satu baris menjadi daftar string
fn toml_strings(v: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut inq = false;
    let mut esc = false;
    for c in v.chars() {
        if inq {
            if esc {
                cur.push(c);
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                inq = false;
                out.push(std::mem::take(&mut cur));
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            inq = true;
        } else if c == '#' {
            break;
        }
    }
    out
}

fn parse_config(text: &str) -> Config {
    let mut cfg = Config::default();
    let mut pending: Option<(String, String)> = None; // array yang belum ditutup
    for raw in text.lines() {
        let (key, val) = match pending.take() {
            Some((k, mut acc)) => {
                acc.push(' ');
                acc.push_str(raw.trim());
                (k, acc)
            }
            None => {
                let line = raw.trim();
                if line.is_empty() || line.starts_with('#') || line.starts_with('[') && !line.contains('=') {
                    continue;
                }
                let Some((k, v)) = line.split_once('=') else { continue };
                (k.trim().to_string(), v.trim().to_string())
            }
        };
        if val.starts_with('[') && !val.contains(']') {
            pending = Some((key, val));
            continue;
        }
        let num = val.split('#').next().unwrap_or("").trim();
        match key.as_str() {
            "fzf_opts" => cfg.fzf_opts = toml_strings(&val),
            "zoom" => cfg.zoom = num.parse::<usize>().ok().map(|z| z.min(100)),
            _ => {}
        }
    }
    cfg
}

fn config() -> Config {
    fs::read_to_string(config_path()).map(|t| parse_config(&t)).unwrap_or_default()
}

const CONFIG_TEMPLATE: &str = "# drawercli-aurora-rs configuration\n\
# Extra fzf flags. They are added last, so they win over the built-in ones.\n\
# fzf_opts = [\"--border\", \"--margin=1\", \"--padding=1\", \"--height=40%\"]\n\
fzf_opts = []\n\n\
# Initial zoom in percent, used until you press a zoom key\n\
# zoom = 50\n";

/// Tulis templat kalau belum ada
fn init_config() {
    let path = config_path();
    if path.exists() {
        println!("{} already exists", path.display());
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    match fs::write(&path, CONFIG_TEMPLATE) {
        Ok(()) => println!("created {}", path.display()),
        Err(e) => eprintln!("cannot write {}: {}", path.display(), e),
    }
}

/// Satu entri fzf: "<file>\t<logo | label>" (beberapa baris)
fn make_item(file: &str, label: &str, icon: Option<Vec<(String, usize)>>, w: usize, cols: usize) -> String {
    let h = w / 2;
    let icon = icon.unwrap_or_default();
    // sisa lebar di kanan logo (dikurangi jarak dan penanda pilihan fzf)
    let text = label_rows(label, cols.saturating_sub(w + 2 + 3), h);
    let top = h.saturating_sub(text.len()) / 2;
    let mut rows = Vec::new();
    for i in 0..h {
        let (art, width) = match icon.get(i) {
            Some((a, n)) => (a.clone(), *n),
            // tanpa gambar: kotak polos di tengah
            None if icon.is_empty() && i >= h / 4 && i < h - h / 4 => {
                let pad = w / 4;
                (format!("{}{}", " ".repeat(pad), "█".repeat(w - 2 * pad)), w - pad)
            }
            None => (String::new(), 0),
        };
        let pad = " ".repeat(w.saturating_sub(width));
        let line = i.checked_sub(top).and_then(|j| text.get(j)).map_or("", |s| s);
        rows.push(format!("{}\x1b[0m{}  {}", art, pad, line));
    }
    format!("{}\t{}", file, rows.join("\n"))
}

/// Ukuran layar (baris, kolom)
fn term_size() -> (usize, usize) {
    Command::new("stty")
        .arg("size")
        .stdin(Stdio::inherit())
        .stderr(Stdio::null())
        .output()
        .ok()
        .and_then(|o| {
            let t = String::from_utf8_lossy(&o.stdout).to_string();
            let mut it = t.split_whitespace().filter_map(|v| v.parse::<usize>().ok());
            Some((it.next()?, it.next()?))
        })
        .unwrap_or((30, 50))
}

fn zoom_file() -> PathBuf {
    home().join(".config").join("drawercli-percent")
}

/// Batas lebar ikon supaya muat di layar
fn max_width() -> usize {
    let (lines, cols) = term_size();
    let limit = cols.saturating_sub(14).min(lines.saturating_sub(4)).min(MAX_W);
    (limit / 2 * 2).max(MIN_W)
}

/// 0% = ikon terkecil, 100% = sebesar yang muat di layar (selalu genap)
fn width_for(percent: usize, max: usize) -> usize {
    MIN_W + ((max - MIN_W) * percent + 100) / 200 * 2
}

/// Persen tersimpan; kalau belum ada, ukuran awal sekitar seperenam lebar layar
fn zoom_percent() -> usize {
    let saved = fs::read_to_string(zoom_file())
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok());
    if let Some(p) = saved {
        return p.min(100);
    }
    if let Some(z) = config().zoom {
        return z;
    }
    let max = max_width();
    let auto = (term_size().1 / 6).min(10).clamp(MIN_W, max);
    (auto - MIN_W) * 100 / (max - MIN_W).max(1)
}

#[derive(Clone, Copy)]
enum Zoom {
    In,
    Out,
    To(usize),
}

fn zoom_key(key: &str) -> Option<Zoom> {
    match key {
        "+" | "=" => Some(Zoom::In),
        "-" => Some(Zoom::Out),
        "0" => Some(Zoom::To(100)),
        _ => key
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=9).contains(n))
            .map(|n| Zoom::To(n * 10)),
    }
}

fn zoom(action: Zoom) {
    let now = zoom_percent();
    let new = match action {
        Zoom::In => (now + STEP_PCT).min(100),
        Zoom::Out => now.saturating_sub(STEP_PCT),
        Zoom::To(p) => p,
    };
    let file = zoom_file();
    if let Some(dir) = file.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(file, new.to_string());
}

/// Siapkan semua entri secara paralel (unduhan pertama jadi jauh lebih cepat)
fn build_items(dir: &Path, names: &[String], w: usize) -> Vec<String> {
    let cols = term_size().1;
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let items = Mutex::new(vec![String::new(); names.len()]);

    thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(name) = names.get(i) else { break };
                let img = package_from_file(&dir.join(name)).and_then(|p| get_icon(&p));
                let item = make_item(name, name, img.and_then(|i| render_icon(&i, w)), w, cols);
                items.lock().unwrap()[i] = item;
                let n = done.fetch_add(1, Ordering::SeqCst) + 1;
                eprint!("\rLoading icons {}/{} ", n, names.len());
            });
        }
    });
    eprint!("\r\x1b[K");
    items.into_inner().unwrap()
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

fn list_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.') && !n.contains(['\t', '\n']))
        .collect();
    names.sort();
    names
}

enum Choice {
    App(String),
    Shell,
    Exit,
    Unset,
    Zoom(Zoom),
    Again,
}

/// Tampilkan fzf sekali
fn pick(items: &[String], percent: usize) -> Choice {
    let prompt = format!("--prompt={}% | Browse apps > ", percent);
    let ghost = format!("--ghost=search..  (+/- or 1-0 zoom)  v{}", VERSION);
    let mut cmd = command("fzf");
    let child = cmd
        .args([
            &prompt,
            &ghost,
            // tombol zoom langsung bereaksi, tanpa enter
            "--expect=+,=,-,1,2,3,4,5,6,7,8,9,0",
            // tampilan rapat
            "--info=hidden",
            "--no-separator",
            "--no-scrollbar",
            "--read0",
            "--ansi",
            "--delimiter=\t",
            "--with-nth=2..",
            "--layout=reverse",
            "--no-sort",
            // sekali sentuh (ikon maupun nama) langsung buka
            "--bind=left-click:accept",
        ])
        .args(&config().fzf_opts)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn();

    let mut fzf = match child {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot run fzf ({}). Install: pkg install fzf", e);
            return Choice::Shell;
        }
    };

    if let Some(mut stdin) = fzf.stdin.take() {
        let _ = stdin.write_all(items.join("\0").as_bytes());
    }

    let Ok(out) = fzf.wait_with_output() else {
        return Choice::Shell;
    };
    match out.status.code() {
        Some(0) => {
            // baris pertama = tombol yang ditekan (kosong kalau enter / sentuh)
            let text = String::from_utf8_lossy(&out.stdout);
            let (key, item) = text.split_once('\n').unwrap_or(("", &text));
            if let Some(z) = zoom_key(key) {
                return Choice::Zoom(z);
            }
            match item.split('\t').next() {
                Some(EXIT_ENTRY) => Choice::Exit,
                Some(UNSET_ENTRY) => Choice::Unset,
                Some(n) if !n.is_empty() => Choice::App(n.to_string()),
                _ => Choice::Again,
            }
        }
        // tidak ada yang cocok: tombol zoom tetap berfungsi
        Some(1) => {
            let text = String::from_utf8_lossy(&out.stdout);
            zoom_key(text.lines().next().unwrap_or("")).map_or(Choice::Again, Choice::Zoom)
        }
        _ => Choice::Shell,       // Esc / Ctrl-C / error
    }
}

/// Jalankan file shortcut. stdin tetap terminal, jadi script interaktif juga jalan.
fn launch(path: &Path) -> i32 {
    match command(real_shell()).arg(path).status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("cannot run {}: {}", path.display(), e);
            1
        }
    }
}

fn prog_name(argv0: &str) -> String {
    let base = argv0.rsplit('/').next().unwrap_or(argv0).trim_start_matches('-');
    if base.is_empty() { "drawercli-aurora-rs".into() } else { base.into() }
}

fn print_help(name: &str) {
    println!(
        "{name} {VERSION}
Terminal app launcher for Drawercli Aurora: pick an Android app from an fzf list
with its icon and open it with one tap. Works as a login shell (chsh -s {name}).

USAGE:
    {name} [OPTIONS]

OPTIONS:
    -h, --help       Show this help
    -V, --version    Show the version
        --unlock [KEY] Activate a license and install the Pro (HD icons) version
        --update       Download the newest Pro version
        --lock         Deactivate this device and go back to the free version
        --init-config  Create ~/.config/drawercli/config.toml with defaults
        --config     Print the config file path

KEYS:
    Enter / tap      Open the app          1-9, 0   Zoom 10%-90%, 100%
    + / =  and  -    Zoom in / out 25%     Esc      Leave the menu (bash)

ICONS:
    Icons are drawn as colour blocks inside the list.
    HD icons are part of the Pro version (--unlock).

Any other arguments are passed to bash, so ssh and scp keep working."
    );
}

/// Mode utama. `login` = dipakai sebagai shell (chsh): tidak boleh keluar begitu saja.
fn picker(login: bool) {
    let dir = shortcuts_dir();
    if !dir.is_dir() {
        eprintln!("Directory {} does not exist", dir.display());
        if login {
            exec_shell(&["-l".to_string()]);
        }
        exit(1);
    }

    loop {
        let names = list_names(&dir);
        write_index(&dir, &names);
        let percent = zoom_percent();
        let w = width_for(percent, max_width());
        let mut items = build_items(&dir, &names, w);
        let cols = term_size().1;
        items.push(make_item(EXIT_ENTRY, "EXIT", None, w, cols));
        if is_login_shell() {
            items.push(make_item(UNSET_ENTRY, "DETACH", None, w, cols));
        }

        match pick(&items, percent) {
            Choice::App(name) => {
                let code = launch(&dir.join(name));
                if !login {
                    exit(code);
                }
                if code != 0 {
                    thread::sleep(Duration::from_secs(2)); // beri waktu baca error
                }
            }
            Choice::Zoom(action) => zoom(action),
            Choice::Again => {}
            // benar-benar keluar: sebagai login shell, sesi Termux ikut tertutup
            Choice::Exit => exit(0),
            // hapus drawercli dari login shell, lalu keluar
            Choice::Unset => match fs::remove_file(login_shell_link()) {
                Ok(()) => exit(0),
                Err(e) => {
                    eprintln!("cannot remove {}: {}", login_shell_link().display(), e);
                    thread::sleep(Duration::from_secs(2));
                }
            },
            Choice::Shell => {
                if login {
                    exec_shell(&["-l".to_string()]);
                }
                return;
            }
        }
    }
}

fn main() {
    let argv0 = env::args().next().unwrap_or_default();
    let args: Vec<String> = env::args().skip(1).collect();

    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["--unlock"] => exit(license::unlock(None)),
        ["--unlock", key] => exit(license::unlock(Some(key))),
        ["--lock"] => exit(license::lock()),
        ["--update"] => exit(license::install_pro()),
        // dipanggil di latar belakang untuk memperbarui token
        ["renew"] => {
            let _ = license::renew_license();
            return;
        }
        ["--init-config"] => return init_config(),
        ["--config"] => return println!("{}", config_path().display()),
        ["-h" | "--help"] => return print_help(&prog_name(&argv0)),
        ["-V" | "--version"] => return println!("{} {}", prog_name(&argv0), VERSION),
        _ => {}
    }

    // `drawercli -c "..."` (ssh, scp, fzf, dll) atau menjalankan script: serahkan ke bash
    let only_login_flags = args
        .iter()
        .all(|a| matches!(a.as_str(), "-l" | "-i" | "--login"));
    if !only_login_flags {
        exec_shell(&args);
    }

    let login = argv0.starts_with('-') || args.iter().any(|a| a == "-l" || a == "--login");
    if !std::io::stdin().is_terminal() {
        exec_shell(&args);
    }
    picker(login);
}