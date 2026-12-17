# Remora Android 0.2.0-dev — Control integration

The Android client now uses the **unchanged** [Remora-pi server](https://github.com/glawks/Remora-pi).

## Pair and test

1. Confirm the existing Pi Remote/Remora-pi service is running on Raspberry Pi Wayland/labwc, reachable at `http://steamlink.local:3100` (or your private IP).
2. On the Pi, generate a one-time pairing code: `python3 ~/.local/share/pi-remote/server.py pair`. This command only works if your server is installed at that path; alternatively use your existing QR pairing helper.
3. Open Remora Android → Setup, enter the Pi host and the eight-digit code, then tap **Pair this Android device**.
4. Confirm the status says **Connected**. Use Touchpad: swipe to move, tap to click, or use explicit left/right click, scroll and hold/release drag buttons.
5. In Keys, send ASCII or paste text as Unicode using the Pi clipboard. Special navigation keys are also available.
6. In Apps, launch Moonlight if the server has approved and detected it.

## How the pairing is stored

The paired host and device token are saved so the app can reconnect. Tokens are never logged or sent in URLs.

- **Encrypted:** AES-256-GCM with a non-exportable key generated in the Android Keystore (alias `remora-session-v1`).
- **Not backed up:** the encrypted file is `remora-session.bin` in the app's `no_backup` folder, which Android leaves out of cloud backups and device-to-device transfers. The Keystore key is never backed up either, so a copied file cannot be decrypted elsewhere; if that happens the app discards it and asks for a new pairing code.
- **Upgrading from an earlier 0.2.0-dev build:** the old plaintext `remora-session.json` is encrypted and deleted on first launch, so you stay paired.
- **Desktop preview:** still a plain JSON file at `~/.config/remora/session.json` with 0600 permissions.

## Architecture and limits

- `POST /api/pair` → saved device token; `POST /api/verify` → check current pairing
- `ws://HOST:3100/ws` (or `wss` over HTTPS) with a matching `Origin` header and first message `{"type":"auth","token":"..."}`
- WebSocket commands are sent only after `{"type":"ready"}`. On disconnect, held drag is released by server and stale Android commands are dropped.
- App ping/pong heartbeat + automatic reconnect (bounded backoff), no replay of offline events.
- UI initial version supports **single finger** motion/tap only. True Android multitouch scroll/gesture support needs separate testing. Scroll buttons are provided.
- Text entry is explicit rather than keystroke mirroring; ASCII uses the Pi's US layout, Unicode paste uses `clipboard-set`.
- Moonlight uses the approved server `moonlight` launcher ID, not arbitrary shell execution.
- Pi discovery, QR scanning, and the complete application catalogue are not yet implemented.
- HTTP is unencrypted by design on the existing trusted LAN. Never expose port 3100 to the public internet. For remote use, configure a secure trusted HTTPS reverse proxy or private network.

## Build status

Push to `dev` to trigger GitHub Actions ARM64 APK upload. Verify the latest workflow succeeded before installing. Test on an actual phone before merging to `main`.
