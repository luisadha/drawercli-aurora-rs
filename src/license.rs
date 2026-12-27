use super::*;
// ---------------------------------------------------------------------------
// Lisensi (Polar lewat Cloudflare Worker). Tanpa lisensi: mode blok + fzf.
// Worker menandatangani token, di sini diverifikasi offline dengan kunci publik.
// ---------------------------------------------------------------------------

/// URL Worker, tanpa garis miring di akhir
const LICENSE_URL: &str = "https://drawercli-license.adharudin14.workers.dev";
/// Modulus kunci publik RSA-2048 (512 karakter hex), e = 65537
const LICENSE_N: &str = "DA7D61FB584C9441313A37ABC2A31DEEA765E4DCCAF63E4626D939DF91CF85AAF227CE48CD54951626080C5EC9AE9C1A1A66C87067E8C0D819F6AC8BB15685494FFE39DFF6DEF768E089CC1193FAB177A453C3C3CFA2123805BC43CD4CB6FF2DBD9DD7C58AD7AD64672021F859E64617E4C682296506E46128C7CC4FB5CD6891A329C18E9652119D4E53A97C6259B24CE5E7CF51291DA18C55E3366F2DC736511D669EEA869432B38931AB6533F04780AD5D2D2FEEA7E69C947B017D62987509A422D08FE5325C815E8639F6FB64D4997192E68516B471961AACDCD371A6324EFCDB70DCD8EB7FE7350ED3111BEFD453020A9885FA4BB3F3325848E5101053B3";

const DAY: u64 = 86_400;
/// Token berlaku 30 hari; diperbarui diam-diam kalau sisanya di bawah ini
const RENEW_BEFORE: u64 = 15 * DAY;

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, c) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let [a, b, c, d, e, f, g, hh] = v;
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            v = [t1.wrapping_add(s0).wrapping_add(maj), a, b, c, d.wrapping_add(t1), e, f, g];
        }
        for (x, y) in h.iter_mut().zip(v) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 32];
    for (i, x) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{:02x}", b)).collect()
}

/// Bilangan 2048 bit, limb paling rendah di depan
type Big = [u64; 32];

/// 512 karakter hex menjadi Big
fn big_from_hex(s: &str) -> Option<Big> {
    if s.len() != 512 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u64; 32];
    for (i, limb) in out.iter_mut().enumerate() {
        *limb = u64::from_str_radix(&s[512 - 16 * (i + 1)..512 - 16 * i], 16).ok()?;
    }
    Some(out)
}

fn less(a: &Big, b: &Big) -> bool {
    a.iter().rev().lt(b.iter().rev())
}

/// (a + b) mod n, dengan a, b < n
fn add_mod(a: &Big, b: &Big, n: &Big) -> Big {
    let mut s = [0u64; 32];
    let mut carry = false;
    for i in 0..32 {
        let (x, c1) = a[i].overflowing_add(b[i]);
        let (y, c2) = x.overflowing_add(carry as u64);
        s[i] = y;
        carry = c1 || c2;
    }
    if carry || !less(&s, n) {
        let mut borrow = false;
        for i in 0..32 {
            let (x, b1) = s[i].overflowing_sub(n[i]);
            let (y, b2) = x.overflowing_sub(borrow as u64);
            s[i] = y;
            borrow = b1 || b2;
        }
    }
    s
}

fn mul_mod(a: &Big, b: &Big, n: &Big) -> Big {
    let mut r = [0u64; 32];
    for i in (0..2048).rev() {
        r = add_mod(&r, &r, n);
        if b[i / 64] >> (i % 64) & 1 == 1 {
            r = add_mod(&r, a, n);
        }
    }
    r
}

/// Verifikasi RSASSA-PKCS1-v1_5 SHA-256
fn rsa_verify(message: &[u8], signature_hex: &str, modulus_hex: &str) -> bool {
    let (Some(s), Some(n)) = (big_from_hex(signature_hex), big_from_hex(modulus_hex)) else {
        return false;
    };
    if !less(&s, &n) {
        return false;
    }
    // s^65537 = s^(2^16) * s
    let mut m = s;
    for _ in 0..16 {
        m = mul_mod(&m, &m, &n);
    }
    m = mul_mod(&m, &s, &n);
    let got: String = m.iter().rev().map(|l| format!("{:016x}", l)).collect();
    // 00 01 FF..FF 00 || DigestInfo || hash
    let want = format!(
        "0001{}003031300d060960864801650304020105000420{}",
        "ff".repeat(256 - 3 - 19 - 32),
        hex(&sha256(message))
    );
    got == want
}

fn license_file() -> PathBuf {
    config_path().with_file_name("license")
}

/// Tulis file rahasia secara atomik (hanya bisa dibaca pemilik)
fn write_private(path: &Path, content: &str) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(content.as_bytes())?;
    fs::rename(tmp, path)
}

/// Identitas perangkat: angka acak tersimpan + model HP, supaya file lisensi
/// yang disalin ke HP lain tidak berlaku
fn device_id() -> Option<String> {
    use std::io::Read;
    let path = config_path().with_file_name("device-id");
    let seed = match fs::read_to_string(&path) {
        Ok(s) if !s.trim().is_empty() => s.trim().to_string(),
        _ => {
            let mut b = [0u8; 16];
            fs::File::open("/dev/urandom").ok()?.read_exact(&mut b).ok()?;
            let s = hex(&b);
            write_private(&path, &s).ok()?;
            s
        }
    };
    let model = Command::new("getprop")
        .arg("ro.product.model")
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    Some(hex(&sha256(format!("{}\n{}", seed, model).as_bytes())))
}

struct License {
    key: String,
    activation: String,
    /// "dc1|<device>|<kedaluwarsa unix>"
    payload: String,
    signature: String,
}

impl License {
    fn load() -> Option<License> {
        let text = fs::read_to_string(license_file()).ok()?;
        let mut l = text.lines().map(str::to_string);
        Some(License { key: l.next()?, activation: l.next()?, payload: l.next()?, signature: l.next()? })
    }

    fn save(&self) -> std::io::Result<()> {
        write_private(
            &license_file(),
            &format!("{}\n{}\n{}\n{}\n", self.key, self.activation, self.payload, self.signature),
        )
    }

    /// Waktu kedaluwarsa, hanya kalau tanda tangan sah dan untuk perangkat ini
    fn expires(&self) -> Option<u64> {
        if !rsa_verify(self.payload.as_bytes(), &self.signature, LICENSE_N) {
            return None;
        }
        let mut f = self.payload.split('|');
        let (version, device, exp) = (f.next()?, f.next()?, f.next()?);
        (version == "dc1" && Some(device) == device_id().as_deref()).then(|| exp.parse().ok())?
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// POST form ke Worker, kembalikan (status HTTP, isi teks). Status 0 = tidak terhubung.
fn worker_post(endpoint: &str, fields: &[(&str, &str)]) -> (u16, String) {
    let (status, body) = worker_post_raw(endpoint, fields, "15");
    (status, String::from_utf8_lossy(&body).into_owned())
}

/// Sama, tapi isi berupa byte (untuk unduhan binary).
/// Data dikirim lewat stdin supaya key tidak muncul di daftar proses.
fn worker_post_raw(endpoint: &str, fields: &[(&str, &str)], max_time: &str) -> (u16, Vec<u8>) {
    let body: Vec<String> = fields.iter().map(|(k, v)| format!("{}={}", k, v)).collect();
    let url = format!("{}/{}", LICENSE_URL, endpoint);
    let child = Command::new("curl")
        .args(["-s", "--connect-timeout", "5", "--max-time", max_time, "-w", "\n%{http_code}", "--data-binary", "@-", &url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return (0, Vec::new()) };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(body.join("&").as_bytes());
    }
    let Ok(out) = child.wait_with_output() else { return (0, Vec::new()) };
    // curl menambahkan "\n<status>" di akhir
    let mut data = out.stdout;
    let cut = data.iter().rposition(|&c| c == b'\n').unwrap_or(0);
    let status = String::from_utf8_lossy(&data[cut..]).trim().parse().unwrap_or(0);
    data.truncate(cut);
    (status, data)
}

/// Jawaban Worker: activation_id, payload, tanda tangan (satu per baris)
fn license_from_reply(key: &str, body: &str) -> Option<License> {
    let mut l = body.lines().map(str::to_string);
    let lic = License { key: key.to_string(), activation: l.next()?, payload: l.next()?, signature: l.next()? };
    lic.expires().filter(|&e| e > now())?;
    Some(lic)
}

/// Minta token baru. Lisensi dihapus hanya kalau Worker tegas menolak (403).
pub fn renew_license() -> Result<(), u16> {
    let (Some(old), Some(device)) = (License::load(), device_id()) else {
        return Err(0);
    };
    let (status, body) =
        worker_post("renew", &[("key", &old.key), ("activation_id", &old.activation), ("device", &device)]);
    if status == 403 {
        let _ = fs::remove_file(license_file());
    }
    if status != 200 {
        return Err(status);
    }
    license_from_reply(&old.key, &body).and_then(|l| l.save().ok()).ok_or(status)
}

/// Gerbang fitur HD. Offline selama token masih berlaku.
pub fn unlocked() -> bool {
    let Some(exp) = License::load().and_then(|l| l.expires()) else {
        return false;
    };
    let t = now();
    if exp <= t {
        // token habis: coba perbarui sekarang
        return renew_license().is_ok();
    }
    if exp - t < RENEW_BEFORE {
        // masih berlaku: perbarui di latar belakang, menu tidak menunggu
        if let Ok(me) = env::current_exe() {
            let _ = Command::new(me)
                .arg("renew")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    }
    true
}

fn print_status() {
    let days = License::load().and_then(|l| l.expires()).map_or(0, |e| e.saturating_sub(now()) / DAY);
    println!("license: unlocked (offline token: {} days, renews automatically)", days);
    println!("edition: {}", EDITION);
    println!("{}", mode_info());
}

fn free_backup() -> PathBuf {
    config_path().with_file_name("free-bin")
}

/// Ganti file program secara atomik: tulis di sebelahnya, coba jalankan, baru rename
fn replace_binary(target: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = target.with_extension("new");
    let result = (|| {
        fs::write(&tmp, data)?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
        let runs = Command::new(&tmp).arg("--version").stdout(Stdio::null()).status()?.success();
        if !runs {
            return Err(std::io::Error::other("the new binary does not run on this device"));
        }
        fs::rename(&tmp, target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Unduh versi Pro, periksa tanda tangannya, lalu timpa program ini
pub fn install_pro() -> i32 {
    let (Some(l), Some(device)) = (License::load(), device_id()) else {
        eprintln!("locked: run --unlock first");
        return 1;
    };
    eprintln!("downloading Pro version...");
    let (status, data) = worker_post_raw(
        "download",
        &[("key", &l.key), ("activation_id", &l.activation), ("device", &device), ("arch", env::consts::ARCH)],
        "180",
    );
    if status != 200 {
        eprintln!("download failed (status {}); your license is saved, run --unlock again", status);
        return 1;
    }
    // isi: 512 karakter hex tanda tangan, "\n", lalu binary
    let valid = data.len() > 513
        && data[512] == b'\n'
        && std::str::from_utf8(&data[..512]).is_ok_and(|sig| rsa_verify(&data[513..], sig, LICENSE_N));
    if !valid {
        eprintln!("signature check failed, nothing was changed");
        return 1;
    }
    let result = env::current_exe().and_then(|me| {
        // simpan versi gratis supaya --lock bisa mengembalikannya
        if EDITION == "free" {
            fs::copy(&me, free_backup())?;
        }
        replace_binary(&me, &data[513..])
    });
    match result {
        Ok(()) => {
            println!("Pro version installed");
            0
        }
        Err(e) => {
            eprintln!("cannot install: {}", e);
            1
        }
    }
}

/// Sesudah lisensi sah: versi gratis memasang Pro, versi Pro menampilkan status
fn after_unlock() -> i32 {
    if EDITION == "free" {
        return install_pro();
    }
    print_status();
    0
}

/// --unlock [KEY]: aktifkan lisensi, atau tampilkan status kalau sudah aktif
pub fn unlock(key: Option<&str>) -> i32 {
    if key.is_none() && unlocked() {
        return after_unlock();
    }
    if big_from_hex(LICENSE_N).is_none() {
        eprintln!("this build has no license server configured (LICENSE_URL / LICENSE_N)");
        return 1;
    }
    let key = match key {
        Some(k) => k.to_string(),
        None => {
            ask_key()
        }
    };
    if key.is_empty() || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
        eprintln!("invalid license key format");
        return 1;
    }
    // key yang sama: cukup perbarui, supaya tidak memakan jatah aktivasi
    if License::load().is_some_and(|l| l.key == key) && renew_license().is_ok() {
        return after_unlock();
    }
    let Some(device) = device_id() else {
        eprintln!("cannot create a device id");
        return 1;
    };
    let (status, body) = worker_post("activate", &[("key", &key), ("device", &device)]);
    match (status, license_from_reply(&key, &body)) {
        (200, Some(lic)) => match lic.save() {
            Ok(()) => return after_unlock(),
            Err(e) => eprintln!("cannot save license: {}", e),
        },
        (200, None) => eprintln!("server reply failed verification (check LICENSE_N and the phone clock)"),
        (403, _) => eprintln!("key rejected: wrong, expired, revoked, or activation limit reached"),
        (0, _) => eprintln!("cannot reach the license server (internet? curl installed?)"),
        (s, _) => eprintln!("license server error {}, try again later", s),
    }
    1
}

/// --lock: lepas aktivasi perangkat ini supaya jatahnya bisa dipakai di perangkat lain
pub fn lock() -> i32 {
    let Some(l) = License::load() else {
        println!("already locked");
        return 0;
    };
    let (status, _) = worker_post("deactivate", &[("key", &l.key), ("activation_id", &l.activation)]);
    if status != 200 {
        eprintln!("cannot deactivate (status {}), license kept", status);
        return 1;
    }
    let _ = fs::remove_file(license_file());
    println!("locked: this device was deactivated");
    if EDITION == "pro" {
        let restored = env::current_exe()
            .and_then(|me| fs::read(free_backup()).and_then(|data| replace_binary(&me, &data)));
        match restored {
            Ok(()) => println!("free version restored"),
            Err(e) => println!("free version not restored ({}), reinstall it from the public repo", e),
        }
    }
    0
}


fn ask_key() -> String {
    const URL: &str = "https://buy.polar.sh/polar_cl_0LgsLeSpu6YJ6cM4ZmWCYGy67aKxTRbp9T2cZ1OXHBb";
    let read = || {
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        line.trim().to_string()
    };
    eprint!("Buy a key:\n\n{URL}\n\nPaste your license key (or press Enter to buy): ");
    let key = read();
    if !key.is_empty() {
        return key;
    }
    // tidak ditunggu: termux-clipboard-set bisa menggantung kalau Termux:API tidak ada
    for cmd in ["termux-clipboard-set", "termux-open"] {
        let _ = Command::new(cmd)
            .arg(URL)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    eprint!("\nLink copied and opened.\nLicense key: ");
    read()
}
