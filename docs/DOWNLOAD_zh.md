# 下载 intent-lang

[English](DOWNLOAD.md) · **简体中文** · [首页](../README_zh.md) · [示例](../examples/README_zh.md) · [语言规范](lang/SPEC.md)

`intent` 命令行工具已内置 Z3。只做需求验证时，不需要安装 Rust、Python、Go 或单独的求解器。

## 选择安装包

把可执行文件和对应的 SHA-256 校验文件下载到同一个空目录。下表指向[最新版本](https://github.com/popsicle-lab/intent-lang/releases/latest)。
如果要在 CI 中固定版本，请在[发布页](https://github.com/popsicle-lab/intent-lang/releases)选定标签，从同一次发布中下载两个文件。

| 平台 | 可执行文件 | 校验文件 |
| --- | --- | --- |
| macOS，Apple 芯片 | [intent-macos-aarch64](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-macos-aarch64) | [SHA-256](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-macos-aarch64.sha256) |
| macOS，Intel 芯片 | [intent-macos-x86_64](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-macos-x86_64) | [SHA-256](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-macos-x86_64.sha256) |
| Linux，x86-64 | [intent-linux-x86_64](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-linux-x86_64) | [SHA-256](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-linux-x86_64.sha256) |
| Linux，ARM64 | [intent-linux-aarch64](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-linux-aarch64) | [SHA-256](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-linux-aarch64.sha256) |
| Windows，x86-64 | [intent-windows-x86_64.exe](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-windows-x86_64.exe) | [SHA-256](https://github.com/popsicle-lab/intent-lang/releases/latest/download/intent-windows-x86_64.exe.sha256) |

在 macOS 或 Linux 上运行 `uname -m` 可以查看处理器架构。`arm64` 和 `aarch64` 都选 ARM64 版本。

## 校验并运行

在下载目录中执行对应平台的命令。校验文件中记录的是原始文件名，所以要**先校验，再改名**。

**macOS**

```sh
shasum -a 256 -c intent-macos-*.sha256
```

**Linux**

```sh
sha256sum -c intent-linux-*.sha256
```

以上两个系统都要在看到 `OK` 后再继续。把可执行文件改名为 `intent`，然后运行：

```sh
chmod +x intent
./intent --version
```

**Windows（PowerShell）**

```powershell
$file = "intent-windows-x86_64.exe"
$expected = ((Get-Content "$file.sha256" -Raw) -split '\s+')[0]
if ((Get-FileHash $file -Algorithm SHA256).Hash -ne $expected) { throw "SHA-256 mismatch" }
Rename-Item $file intent.exe
.\intent.exe --version
```

## 第一次验证

把 `intent`（或 `intent.exe`）放到 `PATH` 中的目录。在新终端运行 `intent --help`，然后试试[外卖优惠示例](../README_zh.md#动手试试)。
只有运行[验收测试](../examples/acceptance/README.md)时，才需要按绑定选择相应的工具链：装有 `pytest` 的 Python 3、Go 或带 Cargo 的 Rust。

想自己编译命令行工具？请看[源码构建与贡献](../README_zh.md#源码构建与贡献)。
