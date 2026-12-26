# aacplink

I wanted a window that shows CarPlay and Android Auto, on any computer. aacplink is a receiver
for both, written in Rust: it drives a Carlinkit USB adapter (CPC200 family, wired
and wireless), shows the phone's screen in a desktop window, plays its audio, and sends back
touch and button input.

Why the adapter? Because CarPlay needs an Apple authentication chip, and the adapter has one.
Android Auto doesn't, so that part can also run without it.

The aim is native builds for macOS, Linux (including Raspberry Pi) and Windows, with no
system dependencies beyond the OS. I started with macOS, and that's the only platform tested
so far.

## Status

| Part | State |
|---|---|
| Adapter protocol (encode / decode, all known message types) | done, unit-tested |
| USB transport, reset, start-up sequence, heartbeat, reconnect | done, tested with an "Auto Box" (1314:1520, firmware 2020.10.27) and wireless CarPlay on an iPhone |
| H.264 decode → window, macOS (VideoToolbox, hardware) | done, checked picture by picture against ffmpeg with recorded CarPlay |
| H.264 decode → window, other platforms (OpenH264, software) | works, but **CarPlay shows artifacts**: OpenH264 mishandles the long-term reference pictures iPhones use |
| Audio out (per-stream jitter buffers, resampling, mixing) | done, unit-tested |
| Touch (mouse) and buttons (keyboard) | done, tested with CarPlay |
| Microphone (Siri, Assistant, calls), 16 kHz to the phone | done, unit-tested |
| **Native Android Auto (wired, no adapter)** | done, tested end to end against a simulated phone; **not yet tested with a real phone** |
| Native CarPlay | needs an Apple MFi chip (see below) |
| Hardware video decode on Linux / Pi / Windows (V4L2, Media Foundation) | not yet |

## Build and run

```sh
cargo run --release                 # waits for the adapter, then for a phone
cargo run --release -- --help       # resolution, fps, DPI, name, Wi-Fi band, …
cargo run --release -- --dump-video session.h264   # also record the raw stream
cargo run --release -- --play session.h264         # replay a stream, no adapter needed
cargo run --release -- --android-auto --aa-cert hu.pem --aa-key hu-key.pem   # no adapter
RUST_LOG=debug cargo run --release  # protocol trace
```

Needs only a Rust toolchain (1.88 or newer) and a C/C++ compiler: libusb and OpenH264 are compiled from source.

**Platform notes**

- **macOS**: works without drivers.
- **Linux / Raspberry Pi**: add a udev rule so the adapter can be opened without root:
  `SUBSYSTEM=="usb", ATTR{idVendor}=="1314", MODE="0666"` in `/etc/udev/rules.d/99-carlinkit.rules`.
- **Windows**: bind the adapter to WinUSB once with [Zadig](https://zadig.akeo.ie/).

### Pairing an iPhone

1. Plug in the adapter and start aacplink.
2. On the iPhone, turn on Bluetooth and Wi-Fi, open **Settings → Bluetooth** and tap the
   adapter (`AutoKit-xxxx`). Don't join its Wi-Fi by hand; the phone does that itself.
3. Accept **Use CarPlay**. Later sessions connect without any taps.

If the adapter isn't in the list, unplug it for 10 seconds. The USB reset aacplink does at
start-up does not restart its Bluetooth; on the tested unit, only cutting the power made it
discoverable.

### Native Android Auto

With `--android-auto` the phone connects straight to this computer over USB; no adapter is
used. aacplink switches the phone into Android Open Accessory mode, then runs the head-unit
side of the protocol: version exchange, TLS, service discovery, video (H.264 at
800×480 / 1280×720 / 1920×1080, picked from `--height`), media, navigation and system audio,
microphone, touch, keys and the rotary knob, night mode and driving status.

The phone accepts the TLS session only if the head unit's certificate chains to Google's
Android Auto CA. **No certificate comes with aacplink.** Pass your own with
`--aa-cert` / `--aa-key` (PEM). If the phone rejects the certificate, the session ends
after 15 s with a message saying so. AOA requests go only to devices from known Android
phone vendors, never to other USB devices on the machine.

### Controls

| Input | Sends |
|---|---|
| Left mouse button and drag | touch |
| ← → | knob left / right |
| ↑ ↓ | up / down |
| Enter | knob press |
| Esc, Backspace | back |
| Space | play / pause |
| `n` / `p` | next / previous track |
| `h` | home |
| `s` | Siri / Assistant (AA: voice search) |
| `a` / `r` | accept / reject a call |
| `d` / `l` | night mode on / off |
| `f` | request a key frame |

## Layout

```
crates/
  aacplink-protocol/   wire format, no I/O
  aacplink-dongle/     USB transport (rusb) and the session supervisor thread
  aacplink-aa/         native Android Auto: framing, protobufs, TLS (rustls), sans-I/O
                       head-unit state machine, AOA over USB; tests/phone_sim.rs
                       runs a whole session against a simulated phone
  aacplink/            the app: window (winit + softbuffer), H.264 (VideoToolbox / openh264), audio (cpal)
```

Threads: `dongle` reads USB and supervises reconnects; `dongle-tx` writes input and timed
messages (heartbeat every 2 s, Wi-Fi pairing after 15 s without a phone); `router` sends video to `h264` and audio to the mixer; the
main thread runs the window. The UI draws only the latest decoded frame, so a slow display
never builds up delay.

## Roadmap: without the adapter

Doing this without the adapter is possible for Android Auto. It is a different and much
harder problem for CarPlay.

**Android Auto (wired)**: implemented (see above). The host switches the phone into
Android Open Accessory mode over USB (libusb works for this on macOS too), then runs the
AA protocol: version exchange, TLS, service discovery, and channels for H.264, audio and
input. The phone checks that the head unit's TLS certificate is signed by Google's Android
Auto CA. Open-source head units (aasdk / OpenAuto) work only because they carry a
certificate taken from a real head unit. This project does not include one; the certificate
is a setting. Wireless AA also needs Bluetooth RFCOMM and a Wi-Fi access point
the phone joins.

**CarPlay**: the phone checks the car through iAP2 authentication. An Apple MFi
authentication chip signs a challenge with a private key that never leaves the chip, so
it **cannot be emulated in software**. You need a real chip. [nbt-aacp](https://github.com/valinet/nbt-aacp)
(see its `docs/CARPLAY.md`) shows the rest of the path, which a USB host such as a Mac
can follow: a vendor request (0x52) makes the iPhone add the Apple USB multiplexor and a
CDC-NCM network function; then lockdown pairing, `com.apple.carkit.service`, iAP2
identification and authentication; then AirPlay on port 7000 over the NCM link for video
(H.264), audio and input. [nbt-wireless](https://github.com/aurimelisprojects/nbt-wireless)
covers the wireless version: Bluetooth iAP2 and a 5 GHz Wi-Fi link.

## References

- [node-CarPlay](https://github.com/rhysmorgan134/node-CarPlay) and
  [pycarplay](https://github.com/electric-monk/pycarplay): reverse-engineered adapter protocol
- [valinet/nbt-aacp](https://github.com/valinet/nbt-aacp): native CarPlay and AA on BMW NBT
- [aurimelisprojects/nbt-wireless](https://github.com/aurimelisprojects/nbt-wireless): wireless add-on for it

## License

[MIT](LICENSE)

Unofficial. Not affiliated with Apple, Google or Carlinkit.

---

Designed and built in Poland by [Michał Jaskólski](https://emdzej.pl)
