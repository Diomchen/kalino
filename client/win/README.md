# kalino-agent for Windows (preview)

The part of Kalino that sees a Windows screen and works its mouse and keys, with an icon in the tray. The installer
puts it beside `kalino`, which starts it; Kalino then runs in the terminal.

## Build

On Linux, with Rust and mingw-w64:

```bash
sudo apt install gcc-mingw-w64-x86-64
rustup target add x86_64-pc-windows-gnu
cd client/win
cargo build --profile agent --target x86_64-pc-windows-gnu    # crates/target/x86_64-pc-windows-gnu/agent/kalino-agent.exe
```

## Run by itself

`kalino-agent.exe` serves `127.0.0.1:28765` with a token in `%LOCALAPPDATA%\Kalino\agent.token` (or in the folder
`KALINO_HOME` names), for a core started elsewhere with `kalino live --computer http://127.0.0.1:28765`.
