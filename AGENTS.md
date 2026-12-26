# AGENTS.md

Notes for coding agents working in this repository. Humans: see [README.md](README.md).
Update this file when you learn something non-obvious that the next agent will need.

## What this is

A CarPlay / Android Auto receiver in Rust. CarPlay goes through a Carlinkit USB adapter;
Android Auto can also run natively (AOA over USB). It must build and run natively on macOS,
Linux, Raspberry Pi and Windows. macOS comes first; keep platform code behind `cfg`.

## Layout

```
crates/aacplink-protocol/  adapter wire format; no I/O, unit-tested
crates/aacplink-dongle/    USB transport and the session thread; examples/probe.rs
crates/aacplink-aa/        native Android Auto; sans-I/O state machine, tests/phone_sim.rs
crates/aacplink/           the app
  src/main.rs              arguments, event routing
  src/video.rs             decoder thread, OpenH264 path, frame rate log
  src/vt.rs                VideoToolbox decoder (macOS)
  src/sps.rs               reads the colour range from the H.264 SPS
  src/audio.rs             output mixer, microphone
  src/ui.rs                window, drawing, input
  src/aa.rs                native Android Auto wiring
```

## Checks

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

All must be clean. `cargo test` and `cargo clippy` don't rebuild the release binary: run
`cargo build --release` before trying the app.

## Testing on hardware

- `RUST_LOG=debug cargo run --release` logs the protocol, plus the frame rate and longest gap
  once a second. CarPlay sends nothing while the screen is still, so a low rate or a long gap
  is not a fault by itself.
- Stop the app with Ctrl+C, SIGTERM or by closing the window, never SIGKILL: the session must
  be closed (`DisconnectPhone`, `CloseDongle`). An adapter left mid-session can be slow to
  reconnect.
- `cargo run --example probe -p aacplink-dongle -- cmd:1002 sleep:20` sends raw commands and
  prints the replies. It does not close the session and it ignores video.
- Recordings (`--dump-video`), screenshots and logs show the owner's contacts, messages and
  Bluetooth addresses. Never commit them; delete them when done.

## Facts that cost time to find

Adapter (seen on "Auto Box" 1314:1520, firmware 2020.10.27.1239CAY):

- A USB reset does not restart its Bluetooth. When it wasn't discoverable, only cutting the
  power helped. `Bluetooth: Listening` in the log means it is discoverable.
- It ignores `ForgetBluetoothAddr`: the paired list survives.
- Bluetooth disconnecting right after `phone plugged` is normal; CarPlay moves to Wi-Fi.
- Reconnecting after a restart usually takes about 10 s, sometimes over a minute. Cause unknown.
- 60 fps works, although most references use 30.

Video:

- iPhones send H.264 High profile, full range (0-255), BT.601, with long-term reference
  pictures and no B-frames.
- **OpenH264 decodes long-term references wrongly and reports no error.** Damage builds up
  until the next key frame. macOS therefore uses VideoToolbox; elsewhere the app asks for a key
  frame every 5 s to limit it. A real fix there needs another decoder.
- "No decode errors" proves nothing. Compare the pictures with ffmpeg's (PSNR):
  `examples/vtcheck.rs` and `examples/h264bench.rs` write raw frames for that.
- OpenH264 0.9.10 also leaks a picture buffer on flush; `video.rs` explains the workaround.

Threads:

- The router thread forwards video. Nothing on it may block: opening the microphone there froze
  the picture for 4 s.

## Limits

- **CarPlay without Apple's MFi authentication chip is not possible.** The private key never
  leaves the chip. Don't add code to extract, copy or fake it; the adapter supplies the chip.
- No Android Auto head-unit certificate ships with the project. It is a user setting.
- `aacplink-aa` sends AOA requests only to known Android phone vendors. Keep that allowlist.

## Conventions

- Unknown protocol values become `Other(n)` / `Incoming::Unknown`, never errors.
- Comments explain why, not what. Every `unsafe` block states why it is sound.
- Keep the README status table true: say what was tested on hardware and what wasn't.
- The credit line stays exactly: "Designed and built in Poland by
  [Michał Jaskólski](https://emdzej.pl)".
