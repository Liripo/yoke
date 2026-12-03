# Yoke 开发命令

以下命令从 Yoke 仓库根目录运行。

## 从源码启动

桌面和终端共用 `nsh.json` 与 Rust 模块 `yoke/native`。

| 界面 | 启动命令 |
| --- | --- |
| 桌面 | `nsh run --target gpui` |
| 终端 | `nsh run ui/App.tsx --target tui` |

保存 TSX 会热更新。验证 Windows AppContainer、终端剪贴板或光标时，使用构建出的 Yoke 二进制。

桌面组件使用仓库内的 shadcn-nsh `v0.12.0` 源码。

## 检查和构建

`nsh check` 和 `nsh build` 都会生成编辑器类型。

| 场景 | 命令 |
| --- | --- |
| 检查 Rust 和 TSX | `nsh check` |
| 构建桌面和终端界面 | `nsh build` 和 `nsh build ui/App.tsx` |
| 检查 Rust 格式 | `cargo fmt --all -- --check` |
| 检查默认构建 | `cargo check` |
| 运行 Rust 测试 | `cargo test` |
| 构建 CLI/TUI 调试版 | `cargo build --bin yoke` |
| 构建桌面调试版 | `cargo build --features gui --bin yoke-desktop` |

改动 CLI 行为或 TUI 交互后，按 [验证指南](AGENTS.md#验证改动) 运行对应的回归用例。

## 本地打包

打包脚本从二进制读取版本号，将产物和各自的 `.sha256` 写到 `dist/`。

在 macOS 上打包 CLI 和桌面版。

```sh
cargo build --locked --release --bin yoke
bash scripts/package-macos.sh cli target/release/yoke

cargo build --locked --release --features gui --bin yoke-desktop
bash scripts/package-macos.sh gui target/release/yoke-desktop
```

以 Apple Silicon 上的 `0.2.0` 为例，解压 `yoke-cli-0.2.0-aarch64-apple-darwin.tar.gz` 后运行 `./yoke`。安装桌面版时，双击 `Yoke_0.2.0_aarch64.dmg`，把 `Yoke.app` 拖到同一窗口里的「应用程序」。

在使用 glibc 的 Linux x86_64 上打包 CLI。

```sh
cargo build --locked --release --bin yoke
bash scripts/package-cli.sh target/release/yoke
```

以 `0.2.0` 为例，解压 `yoke-cli-0.2.0-x86_64-unknown-linux-gnu.tar.gz` 后运行 `./yoke`。

在 Windows x64 上打包 CLI 和桌面版。

```powershell
cargo build --locked --release --bin yoke
pwsh scripts/package-windows.ps1 -Variant cli -Binary target/release/yoke.exe

cargo build --locked --release --features gui --bin yoke-desktop
pwsh scripts/package-windows.ps1 -Variant gui -Binary target/release/yoke-desktop.exe
```

## 持续集成与发布

PR 在 macOS arm64 和 Windows x64 上构建并测试 CLI/TUI 和桌面版。Ubuntu 22.04 构建并测试 CLI/TUI，Ubuntu 24.04 检查桌面构建。macOS 和 Linux 用本地 Responses 端点验证工具调用和 TUI 审批。

在包含 [工作流](.github/workflows/ci.yml) 的提交上创建版本标签，再推送该标签。

```sh
git tag v0.2.0
git push origin refs/tags/v0.2.0
```

推送 `v*` 标签后，Actions 构建 macOS arm64、Windows x64 的 CLI 和桌面版，以及 Linux x86_64 CLI。发布任务校验所有压缩包和 macOS 磁盘映像的 SHA-256，再将产物和校验文件上传到同一个 GitHub Release。macOS 桌面应用目前使用临时签名，Developer ID 签名和 Apple 公证需要发布证书。
