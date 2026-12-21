# osno2

osno2 is a Windows-first terminal music player built around WezTerm. It opens
an ordinary-sized WezTerm window with a fixed-height playback/status pane above
a native shell. The shell remains a normal shell; osno2 does not parse its
terminal output or emulate shell behavior.

## Windows installation

Install WezTerm first and make sure `wezterm` is available on `PATH`. From the
repository root, run:

```powershell
.\scripts\install.ps1
```

The script builds the release executable, installs it to
`%LOCALAPPDATA%\Programs\osno2`, and adds that directory to the current user's
`PATH`. It does not require administrator privileges or change `PATH` when
osno2 starts. Open a new terminal after installation, then launch the app with:

```powershell
osno2
```

To install a prebuilt executable instead of building from source:

```powershell
.\scripts\install.ps1 -BinaryPath .\path\to\osno2.exe
```

Uninstall with:

```powershell
.\scripts\uninstall.ps1
```

Uninstall removes the installed executable and its user `PATH` entry. It
intentionally preserves osno2's configuration, library index, and playlists
under `%APPDATA%\osno2`.

## Music commands

Run these in osno2's native shell. Quote paths containing spaces:

```powershell
osno2 play "D:\Audio\OPERATOR OF THE END.wav"
osno2 pause
osno2 resume
osno2 stop
osno2 status
```

Playback supports local audio files only in this alpha; video and network
libraries are not supported. Run `osno2 --help` for usage and
`osno2 --version` for the version.

## Development

```powershell
cargo run
cargo test --all-targets
```

`cargo run` launches the development build. The development executable is not
added to the shell's `PATH`; use the installer when you want to invoke `osno2`
from the shell pane as a normal command. Debug and release builds resolve the
same platform config directories; to sandbox a dev run inside the repository's
`dev_env` directory instead, set the overrides explicitly:

```powershell
$env:OSNO2_CONFIG_DIR = "$PWD\dev_env\config"
$env:OSNO2_IPC_RUNTIME_DIR = "$PWD\dev_env\ipc"
cargo run
```
