## Which file do I need?

### Windows

| File | What it is |
|---|---|
| `Glasswing-VERSION-Windows-Setup.exe` | Installer, the one most people want |
| `Glasswing-VERSION-Windows.msi` | Installer for deploying with Group Policy, Intune and the like |
| `Glasswing-VERSION-Windows-Portable.exe` | No install needed, just run it |

### Linux

| File | What it is |
|---|---|
| `Glasswing-VERSION-Linux-amd64.deb` | Debian, Ubuntu, Mint, Pop!_OS: `sudo apt install ./Glasswing-VERSION-Linux-amd64.deb` |
| `Glasswing-VERSION-Linux-x86_64.rpm` | Fedora, openSUSE, RHEL: `sudo dnf install ./Glasswing-VERSION-Linux-x86_64.rpm` |
| `Glasswing-VERSION-Linux-x86_64.AppImage` | Any distro, no install: `chmod +x` it and run it |

Glasswing needs [rclone](https://rclone.org/install/) installed. If `rclone version` works in a terminal you're good. On Linux the version in your distro's repositories can be quite old, so the install script from rclone.org is the better pick. macOS builds are planned.
