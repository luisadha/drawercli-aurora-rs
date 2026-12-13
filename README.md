# Launcher for Drawercli Aurora

## Feature

* Each app's drawable/icon

* Fast because it's binary

## Install

```sh
cargo install --git https://github.com/luisadha/drawercli-aurora-rs
```

Atau pasang versi tertentu (tag):

```sh
cargo install --git https://github.com/luisadha/drawercli-aurora-rs --tag 1.0.01
```

Binary otomatis masuk ke `~/.cargo/bin`, jadi pastikan folder itu ada di `PATH`.

## Build

```sh
git clone https://github.com/luisadha/drawercli-aurora-rs
cd drawercli-aurora-rs
cargo build --release
cp target/release/drawercli-aurora-rs ~/.local/bin/
```
Ketergantungan
* Instalasi pertamana drawercli aurora lihat url berikut
* Termux Float

# Usage
chsh -s drawercli-aurora-rs
