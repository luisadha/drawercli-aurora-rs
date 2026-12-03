## Install

```sh
cargo install --git https://github.com/luisadha/drawercli-aurora
```

Atau pasang versi tertentu (tag):

```sh
cargo install --git https://github.com/luisadha/drawercli-aurora --tag 1.0.01
```

Binary otomatis masuk ke `~/.cargo/bin`, jadi pastikan folder itu ada di `PATH`.

## Build

```sh
git clone https://github.com/luisadha/drawercli-aurora
cd drawercli-aurora
cargo build --release
cp target/release/drawercli-aurora ~/.local/bin/
```
