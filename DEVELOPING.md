# Yoke 开发命令

以下命令从 Yoke 仓库根目录运行。

## 从源码启动

| 场景 | 命令 |
| --- | --- |
| 启动 TUI 热更新 | `cargo cli` |
| 启动桌面热更新 | `cargo gui` |

在 TUI 热更新模式下，保存 `ui/App.tsx` 后，NSH 会更新当前终端界面。构建错误会显示在终端中，修正后再次保存即可。

桌面版使用 GPUI Kit 托管 NSH 的 GPUI 后端。在桌面热更新模式下，保存 `ui/desktop/` 中的 TSX 后，NSH 会更新当前窗口。首次构建时，Cargo 从 GitHub 获取锁定版本的 NSH 源码。

桌面组件从仓库内的 `ui/desktop/shadcn/` 编译，源码对应 shadcn-nsh `v0.12.0`。独立的 NSH 项目可通过 `nsh add github:aningdev/shadcn-nsh` 安装 TSX 模块。

Linux 桌面版需要 Vulkan 驱动和 Wayland 或 X11。以下命令安装 Ubuntu 上的构建依赖。

```sh
sudo apt-get install clang libclang-dev pkg-config libfontconfig-dev libfreetype-dev \
  libwayland-dev libx11-xcb-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev libzstd-dev libvulkan1
```

开发服务器监听本机回环地址，随 TUI 或桌面窗口退出。修改 Rust 代码后，重新运行启动命令。

## 检查和构建

| 场景 | 命令 |
| --- | --- |
| 检查 Rust 格式 | `cargo fmt --all -- --check` |
| 检查默认构建 | `cargo check` |
| 运行 Rust 测试 | `cargo test` |
| 构建 CLI/TUI 调试版 | `cargo build --bin yoke` |
| 构建桌面调试版 | `cargo build --features gui --bin yoke-desktop` |

改动 CLI 行为或 TUI 交互后，按 [验证指南](AGENTS.md#验证改动) 运行对应的回归用例。

## 本地打包

在仓库根目录运行构建和打包命令。打包脚本从二进制读取版本号，将产物和各自的 `.sha256` 写到 `dist/`。

在 macOS 上打包 CLI 和桌面版。

```sh
cargo build --locked --release --bin yoke
bash scripts/package-macos.sh cli target/release/yoke

cargo build --locked --release --features gui --bin yoke-desktop
bash scripts/package-macos.sh gui target/release/yoke-desktop
```

以 Apple Silicon 上的 `0.1.0` 为例，解压 `yoke-cli-0.1.0-aarch64-apple-darwin.tar.gz` 后运行 `./yoke`。安装桌面版时，双击 `Yoke_0.1.0_aarch64.dmg`，把 `Yoke.app` 拖到同一窗口里的「应用程序」。

在使用 glibc 的 Linux x86_64 上打包 CLI。

```sh
cargo build --locked --release --bin yoke
bash scripts/package-cli.sh target/release/yoke
```

以 `0.1.0` 为例，解压 `yoke-cli-0.1.0-x86_64-unknown-linux-gnu.tar.gz` 后运行 `./yoke`。

## 持续集成与发布

在 Windows x64 上打包 CLI 和桌面版。

```powershell
cargo build --locked --release --bin yoke
pwsh scripts/package-windows.ps1 -Variant cli -Binary target/release/yoke.exe

cargo build --locked --release --features gui --bin yoke-desktop
pwsh scripts/package-windows.ps1 -Variant gui -Binary target/release/yoke-desktop.exe
```

PR 会在 macOS arm64 和 Windows x64 上检查、测试并构建 CLI/TUI 和 GUI，在 Ubuntu 22.04 x86_64 上构建并测试 CLI/TUI。Ubuntu 24.04 检查桌面版的内置界面和热更新构建。macOS 和 Linux 会验证 Responses 工具调用及 TUI 审批。Windows 还会检查桌面热更新构建和程序入口。

在包含 [工作流](.github/workflows/ci.yml) 的提交上创建版本标签，再推送该标签。

```sh
git tag v0.1.0
git push origin refs/tags/v0.1.0
```

推送 `v*` 标签后，Actions 构建 macOS arm64、Windows x64 的 CLI 和桌面版，以及 Linux x86_64 CLI。发布任务校验所有压缩包和 macOS 磁盘映像的 SHA-256，再将产物和校验文件上传到同一个 GitHub Release。macOS 桌面应用目前使用临时签名，Developer ID 签名和 Apple 公证需要发布证书。
