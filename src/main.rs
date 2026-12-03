use std::env;
use std::io::Write;
use std::process::{exit, Command, Stdio};

fn main() {
    let home = env::var("HOME").unwrap_or_else(|_| {
        eprintln!("HOME is not defined");
        exit(1);
    });
    let dir = format!("{}/.shortcuts", home);

    if !std::path::Path::new(&dir).is_dir() {
        eprintln!("Directory {} does not exist", dir);
        exit(1);
    }

    // cd "$dir" && ls -1
    let list = Command::new("ls")
        .arg("-1")
        .current_dir(&dir)
        .output()
        .expect("failed to run ls");

    // | fzf --prompt=... --preview 'cat -- {}' --preview-window=right:50%
    let mut fzf = Command::new("fzf")
        .args([
            "--prompt=shortcuts> ",
            "--preview",
            "cat -- {}",
            "--preview-window=right:50%",
        ])
        .current_dir(&dir) // so {} in the preview is relative to ~/.shortcuts
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("fzf is not installed (pkg install fzf)");

    fzf.stdin
        .take()
        .unwrap()
        .write_all(&list.stdout)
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
        .arg(format!("{}/{}", dir, chosen))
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
