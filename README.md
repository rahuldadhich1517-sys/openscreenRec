# OpenScreenRec

OpenScreenRec is an open-source Windows desktop screen recorder. It is built
with Rust and Windows capture/media APIs, with a React and TypeScript interface.

## Features

- Record a display, a virtual desktop, or a selected region.
- Capture microphone/system audio and webcam video.
- Save recordings locally as MP4 and manage them in the recording library.
- Capture screenshots.

## Requirements

- Windows 10 or 11
- [Rust](https://www.rust-lang.org/tools/install) with the MSVC toolchain
- Visual Studio Build Tools with the **Desktop development with C++** workload
  and a Windows SDK
- [Node.js](https://nodejs.org/) 20 LTS or newer (includes npm)

The application uses Windows-specific capture, audio, and media APIs and is not
currently buildable on macOS or Linux.

## Build and run

From the repository root, install the UI dependencies and build the frontend:

```powershell
cd ui
npm ci
npm run build
cd ..
```

Then build or launch the desktop application:

```powershell
cargo build --workspace
cargo run -p openscreenrec
```

The desktop shell loads the compiled frontend from `ui/dist`, so build the UI
before launching the app.

## Tests

Run the Rust workspace tests on Windows:

```powershell
cargo test --workspace --locked
```

Check the frontend TypeScript and production build:

```powershell
cd ui
npm ci
npm run build
```

GitHub Actions runs these checks on Windows for pushes and pull requests.

## Project layout

- `crates/` — Rust application and supporting libraries
- `ui/` — React/TypeScript desktop interface
- `docs/` — architecture, implementation, and research notes

## License

This project is distributed under the MIT License. See [LICENSE](LICENSE).
