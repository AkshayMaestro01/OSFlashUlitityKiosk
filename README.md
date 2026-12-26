# OS Flashing Utility

A native Rust desktop interface for Windows 11 and Ubuntu. The blue installer layout includes a two-step indicator, image selection panel, and internal disk target status. The Browse files button is currently visual only and has no click action.

The Windows implementation uses Win32. Ubuntu uses X11, including XWayland when available in a Wayland desktop session. There are no external Rust crate dependencies. The Linux window requests fullscreen from an EWMH-compatible window manager. The interface scales to the available window size. This version does not select images or flash devices.

## Develop on Windows

1. Install Git and Rust using https://rustup.rs/ . For the MSVC Rust toolchain, install Visual Studio Build Tools with the Desktop development with C++ workload and Windows SDK.
2. Open PowerShell in this directory.
3. Run the following commands.

```powershell
rustup update stable
cargo run
cargo build --release --locked
```

The release executable is at `target\release\os-flash-utility.exe`.

## Build manually with GitHub Actions

1. Create a GitHub repository and push this project, including `Cargo.lock` and `.github/workflows/build.yml`.
2. Open the repository on GitHub and select **Actions**.
3. Select **Build desktop applications**, then **Run workflow**.
4. Choose the branch and select **Run workflow** again.
5. Open the completed run. Under **Artifacts**, download the Windows or Ubuntu artifact.
6. Extract the ZIP. On Windows, run the .exe. On Ubuntu, run `chmod +x os-flash-utility` followed by `./os-flash-utility` from a graphical desktop session.

The workflow also runs on pushes and pull requests. It checks formatting and Clippy, builds release binaries on hosted Windows and Ubuntu runners, and uploads each binary as an artifact. The builds target the runners' default x86-64 architecture. Ubuntu binaries require compatible system libraries, including libX11, and an X11 or XWayland display.

To push an existing local folder to a new empty GitHub repository, initialize Git if needed, then run the following with your repository URL substituted.

```powershell
git init
git add .
git commit -m "Initial desktop application"
git branch -M main
git remote add origin https://github.com/YOUR-USER/YOUR-REPO.git
git push -u origin main
```

## Build on Ubuntu locally

```bash
sudo apt-get update
sudo apt-get install -y build-essential libx11-dev
cargo run --locked
```

Install Rust through rustup first if Cargo is unavailable. The release binary is produced by `cargo build --release --locked` under `target/release/`.



## Ubuntu kiosk workflow

The home screen has four stages. Click the Windows 11 IoT Enterprise card to continue to disk selection. Choose a whole disk from the dropdown and click Select Target Disk to reach Validate. Validate is currently inactive. Flashing is not implemented.

The DATA partition must be mounted separately by the kiosk system configuration. The card currently selects the named image conceptually and does not resolve or verify an image file. Disk enumeration uses lsblk.
