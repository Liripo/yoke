# Yoke 开发命令

以下命令从 Yoke 仓库根目录运行。

## 从源码启动

桌面和终端共用 `nsh.json` 与 Rust 模块 `yoke/native`。

| 界面 | 启动命令 |
| --- | --- |
| 桌面 | `nsh run --target gpui` |
| 终端 | `nsh run ui/App.tsx --target tui` |

保存 TSX 会热更新。验证 Windows 原生 PSEC 沙箱、终端剪贴板或光标时，使用构建出的 Yoke 二进制。

在 macOS 上，点红色关闭按钮会隐藏聊天窗口，点 Dock 图标可回到原来的草稿。按 `⌘Q` 会结束进程。开发时重新运行 `nsh run --target gpui`，安装版直接打开 `Yoke.app`。

Windows 的 GPUI 开发宿主由 NSH 生成，不自带 Yoke 的可执行文件图标。桌面界面启动后会把项目图标设置到窗口和任务栏；修改这段原生代码后应关闭旧窗口，再运行 `nsh run --target gpui`。

NSH 0.8.0 的 GPUI 开发宿主可能在启动时打印 `Tokens is not supported on this platform and is ignored`。这条日志指 GPUI 系统控件的调色，应用视图仍使用 NSH 主题。上游已[修正这条日志](https://github.com/longbridge/nsh/commit/dedbef94e3f948b48e462c1d1afc54933bf6e90d)。

## 检查和构建

`nsh check` 和 `nsh build` 都会生成编辑器类型。

| 场景 | 命令 |
| --- | --- |
| 检查 Rust 和 TSX | `nsh check` |
| 验证桌面输入历史 | `python3 tests/desktop_history.py` |
| 构建桌面和终端界面 | `nsh build` 和 `nsh build ui/App.tsx` |
| 检查 Rust 格式 | `cargo fmt --all -- --check` |
| 检查默认构建 | `cargo check` |
| 运行 Rust 测试 | `cargo test` |
| 构建 CLI/TUI 调试版 | `cargo build --bin yoke` |
| 构建桌面调试版 | `cargo build --features gui --bin yoke-desktop` |

改动 CLI 行为或 TUI 交互后，按 [验证指南](AGENTS.md#验证改动) 运行对应的回归用例。

Windows shell 回归运行 `cargo test --locked --test windows-native-host`。它通过 NSH 的 native 注册入口调度真实 PSEC helper，核对 `cd`、`dir`、递归列表、文件读取、写入边界和子进程结束；测试使用独立临时工作区，不使用个人配置。

## 本地打包

打包脚本从二进制读取版本号，将产物和各自的 `.sha256` 写到 `dist/`。

在 macOS 上打包 CLI 和桌面版。

```sh
cargo build --locked --release --bin yoke
bash scripts/package-macos.sh cli target/release/yoke

cargo build --locked --release --features gui --bin yoke-desktop
bash scripts/package-macos.sh gui target/release/yoke-desktop
```

以 Apple Silicon 上的 `0.3.0` 为例，解压 `yoke-cli-0.3.0-aarch64-apple-darwin.tar.gz` 后运行 `./yoke`。安装桌面版时，双击 `Yoke_0.3.0_aarch64.dmg`，把 `Yoke.app` 拖到同一窗口里的「应用程序」。

在使用 glibc 的 Linux x86_64 上打包 CLI。

```sh
cargo build --locked --release --bin yoke
bash scripts/package-cli.sh target/release/yoke
```

以 `0.3.0` 为例，解压 `yoke-cli-0.3.0-x86_64-unknown-linux-gnu.tar.gz` 后运行 `./yoke`。

## 持续集成与发布

```bash
git tag v0.3.0
git push origin refs/tags/v0.3.0
```

推送 `v*` 标签后，Actions 在 github 构建。


## 验证通知

`python tests/notifications.py` 用临时 HOME 运行桌面通知回归，覆盖后台完成、前台静默、失败、取消和通知点击。界面使用真实组件，原生会话方法由测试替身控制；不会请求模型或发送系统通知。输出、JUnit 和清理证据保留在脚本打印的目录。

终端使用 OSC 7501。`cargo test --locked --lib program_status` 验证字节格式、队列及非交互输出；Windows 的 `python tests/terminal_status.py` 在独立 ConPTY 中实跑 TUI，使用临时 HOME 和本地模型端点。

系统通知由 `yoke-desktop` 的 GPUI 宿主桥接。NSH 0.8.0 的通用 GPUI 开发宿主不提供此桥接，`nsh run --target gpui` 只保留窗口注意提示。显式执行 `cargo run --locked --features gui --example notification_smoke` 可发送一条标注为测试的通知，不打开聊天窗口。系统是否显示横幅仍取决于权限和勿扰设置。


## 排查 Windows GPUI 启动

`nsh run --target gpui` 报 `cannot open windows while headless` 时，在出错的同一个 PowerShell 中启用启动诊断：

```powershell
$env:YOKE_GPUI_DIAGNOSTICS = "1"
nsh run --target gpui
```

保留 `starting headless:` 后面的具体原因。NSH 0.8.0 的开发日志会过滤这条 GPUI Info 日志，单独设置 `RUST_LOG=info` 无法显示它。诊断期间日志写入 stderr，不转发到开发服务器。排查后用 `Remove-Item Env:YOKE_GPUI_DIAGNOSTICS` 关闭。此开关只增加诊断，不强制更改 Windows 窗口站或 GPUI 窗口模式。

已确认的一个原因是 Rex 以 Windows 服务运行：终端位于 Session 0 的非交互窗口站，GPUI 无法在用户桌面显示窗口。可从独立 PowerShell 或 Windows Terminal 运行相同命令。若要直接在 Rex 内启动 GUI，应按 [Rex Windows 服务说明](https://www.superlogical.com/rex/docs/windows/running#starting-at-sign-in) 改为用户登录时启动；停止或卸载现有服务会结束它管理的终端程序，应先处理仍在运行的任务。Yoke 不会自动更改 Rex 服务或 Windows 桌面权限。


## 验证图片粘贴

构建 CLI 和桌面后，运行 `python tests/image_paste.py`。用例通过真实 GPUI 粘贴事件和 Windows ConPTY 图片路径粘贴，核对 GUI 无文件名的缩略图加载、TUI 编号图片标记、本地 Responses 请求中的 `input_image`、PNG 像素、纯图片发送、混合文字、移除、失败与取消重试。Windows TUI 通过连续输入识别兼容被控制台拆成普通按键的图片路径粘贴。测试使用临时 HOME 和本地测试凭据，不改动系统剪贴板。Rust 的 `cargo test --locked --lib pasted_images` 覆盖临时图片所有权、原图保留、像素与透明度及输入限制。 用 `--mode gui --appearance light` 或 `--mode gui --appearance dark` 分别验证 GPUI 明暗主题；出现 `invalid value for style` 时回归失败。
