# DSC Signer

A small, fast, free app that signs PDFs with an Indian DSC token. Open the PDF, click the field, enter your PIN. Done.

![DSC Signer with a PDF open and a popover to select who signs](docs/screenshot.png)

## Why

Signing a PDF with a DSC should take seconds. It should not need a heavy PDF suite, a background service or an account. DSC Signer does this one job and stays out of your way.

- **Fast**: The window is ready in about 0.7 seconds on an M2 Mac. It is a native Rust app, not a browser in a window.
- **Small**: One app of about 52 MB, with nothing else to install except the driver of your token.
- **No bloat**: No account, no ads, no tracking, no background service.
- **Private**: Your PDF and your PIN stay on your computer. The app signs without an internet connection. Only the optional long-term validation goes online.
- **Made for more than one signer**: Swap tokens and the next person signs immediately, without a restart.
- **Safe with your files**: It never changes the original PDF. It checks each signature before it saves the signed copy.
- **Careful with your PIN**: It sends the PIN to the token one time for each signature, and warns you before the last try that can lock the token.

## Get it

There are no downloads yet, so you build the app yourself. You need a Mac, [Rust](https://rustup.rs) and the driver that came with your token.

```bash
git clone https://github.com/amol909/dsc-signer.git
cd dsc-signer
scripts/make-macos-app.sh
```

Then move `target/DSC Signer.app` to your Applications folder. The first build takes some minutes. Windows and Linux are not supported yet.

## Desktop app

For development:

```bash
scripts/make-macos-app.sh        # Makes "target/DSC Signer.app"
cargo run -p dsc-signer-app      # Starts the app without a bundle
swift scripts/make_icon.swift    # Draws the app icon again, only after a design change
```

Open or drop a PDF, click a marked field and enter the PIN in the popover beside it. The sidebar shows the connected tokens and all signature fields, so a field with no visible box can also be signed there. The app saves `name-signed.pdf` next to the source file and shows it. The next person can then connect a token and sign immediately. If the PDF has no field, drag on the page to draw a box.

To go to a page, enter its number in the header (⌥⌘G). To change the size of the pages, use the zoom buttons, ⌘+ and ⌘−, or a pinch. Click the percentage (⌘0) to fit the page to the window again.

If the app cannot save next to the source file, for example in a read-only folder, it keeps the signed PDF and asks for a different folder. The user does not sign again.

## Command-line tool

```bash
dsc-signer watch                 # Show tokens when you connect or remove them
dsc-signer fields agreement.pdf  # Show the signature fields
dsc-signer sign agreement.pdf --field Buyer
dsc-signer sign agreement.pdf --new-box 1,72,100,252,160
```

`sign` never changes the source file. It saves a new file only after it checks the signature.

## Long-term validation (LTV)

A PDF reader must know if a certificate was good at the time of the signature. With LTV, the PDF contains the proof, so a reader can check it later without the servers of the CA. To add it, select "Add long-term validation (LTV)" beside the PIN, or use `sign --ltv`. It is off when the app starts.

- The app downloads the missing CA certificates and asks the CA if your certificate is revoked (OCSP, or a CRL if there is no OCSP answer). It sends the serial number of the certificate, never the PDF or the PIN.
- If the certificate is revoked, the app does not sign.
- If there is no usable answer in 20 seconds, the app signs without this data and tells you.
- The data makes the file larger. Turn LTV off if a portal has a small size limit.
- The PDF reader must still trust the CCA India root certificate.

## Design

The project has a desktop app (`app/`), a command-line tool and a shared library (`src/`).

- **`token`**: Each driver call runs in a new process, with a time limit. There is no old state after a token change, and drivers cannot disturb each other. The PIN goes to the process through stdin.
- **`pdf`**: Fills an existing field or adds a new one, always as an incremental update. It obeys certification and field locks.
- **`ltv`**: Collects the certificates and revocation answers for long-term validation. It goes in the Document Security Store (DSS) of the PDF, in the same update as the signature, so the signature protects it.
- **`signer`**: Finds the certificates that can sign.
- **`signing`**: The full procedure. The app and the command-line tool use the same one.
- **`app`**: The window, made with [Rune](https://github.com/anomalyco/rune). Background threads send each result as a `Message`, and `State::receive` is the only place that applies it. `hayro` draws the pages. `viewer.rs` holds the zoom, the scroll position and the current page. `theme.rs` holds all colors, type and icons.

Rune has no stable release, so `app/Cargo.toml` pins one commit. That commit needs the Rust version in `rust-toolchain.toml`.

The app sends a PIN to a token one time for each signature. It never tries a PIN again by itself.

## Test

The tests use SoftHSM as simulated tokens and `scripts/test_ca.py` as a local CA, which needs Python 3 and OpenSSL 3. All test files stay in `.dev/`.

```bash
scripts/setup-test-tokens.sh          # One time
cargo test --workspace
cargo test --lib -- --ignored         # Asks the real CCA India servers
cargo test -p dsc-signer-app -- --ignored  # Saves pictures of the window in .dev/pictures
uv run scripts/check_signatures.py    # Checks the results with pyHanko
```

To use the app with simulated tokens, set two variables:

```bash
SOFTHSM2_CONF=<file> DSC_SIGNER_DRIVERS=.dev/test-tokens/driver cargo run -p dsc-signer-app
```

`<file>` contains `directories.tokendir = <folder>`. To connect a token, copy a folder from `.dev/test-tokens/tokens/<name>/` to that folder.

## Limits

- Signatures are PAdES B-B, with revocation data if you select LTV. They have no trusted timestamp, so the signing time comes from the clock of your computer.
- The CCA guidelines name an older place for revocation data, a signed attribute in the signature. The app uses the DSS of the PDF standard.
- Encrypted PDFs and fields with mandatory seed values are refused.
- Known driver locations are only for macOS. Use `--driver` on other systems.
- Without LTV, the app does not check if a certificate is revoked.
- LTV is tested with simulated tokens and the CCA India servers, but not yet with a real DSC token or in Adobe Acrobat.
- Tested on macOS with a real DSC token. Other token models can behave differently. With no token connected, the ePass2003 driver (`libcastle`) needs about 3 seconds to answer, so its connect message can be slow. This driver and `libcryptoida_pkcs11_f2` can hang when they unload, so the worker process sends its answer and stops without an unload.
- The macOS app has only a local signature. Other Macs show a warning until a release has an Apple Developer ID.
- There is no build for Windows or Linux yet.

## Security

To report a security fault, see [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE)
