# Download intent-lang

**English** · [简体中文](DOWNLOAD_zh.md) · [Home](../README.md) · [Examples](../examples/README.md) · [Language reference](lang/SPEC_en.md)

The `intent` CLI includes Z3. You can verify requirements without installing Rust,
Python, Go, or a separate solver.

## Choose a binary

Download the binary and its SHA-256 file into the same empty directory. These
links follow the [latest release](https://github.com/popsicle-lab/intent-lang/releases/latest).
For a fixed version in CI, choose a tag on the [releases page](https://github.com/popsicle-lab/intent-lang/releases)
and get both files from that release.

| Platform | Binary | Checksum |
| --- | --- | --- |
| macOS, Apple silicon | [intent-macos-aarch64](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-macos-aarch64) | [SHA-256](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-macos-aarch64.sha256) |
| macOS, Intel | [intent-macos-x86_64](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-macos-x86_64) | [SHA-256](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-macos-x86_64.sha256) |
| Linux, x86-64 | [intent-linux-x86_64](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-linux-x86_64) | [SHA-256](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-linux-x86_64.sha256) |
| Linux, ARM64 | [intent-linux-aarch64](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-linux-aarch64) | [SHA-256](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-linux-aarch64.sha256) |
| Windows, x86-64 | [intent-windows-x86_64.exe](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-windows-x86_64.exe) | [SHA-256](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-windows-x86_64.exe.sha256) |

On macOS or Linux, `uname -m` reports the architecture. `arm64` and `aarch64`
both correspond to the ARM64 build.

## Verify and run

Run the commands for your platform from the download directory. Check the hash
**before renaming the binary**: the checksum file contains its original name.

**macOS**

```sh
shasum -a 256 -c intent-macos-*.sha256
```

**Linux**

```sh
sha256sum -c intent-linux-*.sha256
```

On either system, continue only if the check prints `OK`. Rename the binary
to `intent`, then run:

```sh
chmod +x intent
./intent --version
```

**Windows (PowerShell)**

```powershell
$file = "intent-windows-x86_64.exe"
$expected = ((Get-Content "$file.sha256" -Raw) -split '\s+')[0]
if ((Get-FileHash $file -Algorithm SHA256).Hash -ne $expected) { throw "SHA-256 mismatch" }
Rename-Item $file intent.exe
.\intent.exe --version
```

## Your first check

Put `intent` (or `intent.exe`) in a directory on `PATH`. Run `intent --help`
in a new terminal, then try the [food delivery example](../README.md#try-it).
You only need a language toolchain when you run [acceptance tests](../examples/acceptance/README_en.md):
Python 3 with `pytest`, Go, or Rust with Cargo, depending on the binding.

Prefer to compile the CLI yourself? See [Build and contribute](../README.md#build-and-contribute).
