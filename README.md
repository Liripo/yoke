<img src="assets/yoke-brand-mark.png" width="112" height="112" alt="Yoke 标志">

# Yoke

Yoke 是基于 Rust、NSH 的本地编码 agent，提供交互 TUI、桌面端。

## 安装

### 二进制安装

**macOS Apple Silicon 和 Linux x86_64 CLI**。安装脚本下载最新版本，校验 SHA-256 后安装到 `~/.local/bin`。Linux 需要 `python3`。

```sh
curl -fsSL https://raw.githubusercontent.com/Liripo/yoke/main/scripts/install.sh | sh
```

如果终端找不到 `yoke`，运行 `export PATH="$HOME/.local/bin:$PATH"`。

**Windows x64 CLI**。

```powershell
irm 'https://raw.githubusercontent.com/Liripo/yoke/main/scripts/install.ps1' | iex
```

[下载桌面版](https://github.com/Liripo/yoke/releases)

### 从源码编译

安装 Rust 工具链。克隆仓库并进入源码目录。

```sh
git clone https://github.com/Liripo/yoke.git
cd yoke
```

安装 cli 版本。

```sh
cargo install --locked --path . --bin yoke
```

在 macOS 或 Windows 上同时安装终端版和桌面版。Windows 需要 Visual Studio Build Tools 的 C++ 工作负载和 Windows SDK。安装后运行 `yoke-desktop` 打开桌面窗口。

```sh
cargo install --locked --path . --features gui
```

## 快速开始

配置模型服务后，在项目目录运行以下命令。[配置模型](docs/usage.md#配置模型)

```sh
yoke                      # 交互终端
yoke exec '解释项目结构'    # 单轮执行
```

## 文档

- [使用指南](docs/usage.md) · 模型配置、终端命令和桌面操作
- [开发命令](DEVELOPING.md) · 从源码启动、热更新和测试

## 许可证

Yoke 自有代码采用 MIT 许可证。第三方代码保留各自的许可证和署名。 [MIT 许可证](LICENSE) · [第三方声明](THIRD-PARTY-NOTICES)
