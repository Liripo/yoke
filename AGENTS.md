# 在 Yoke 中改代码

Yoke 是 Rust 写的 agent。给用户的安装步骤、配置示例和命令用法放在 [README.md](README.md)。这里记录改动入口、需要保留的行为，以及如何验证。

## 从哪一层改

| 改动 | 先读 | 需要保留的行为 |
| --- | --- | --- |
| 命令行 | [src/main.rs](src/main.rs) | `yoke exec` 执行一轮，接受位置参数或管道输入。stdout 留给回复，`--json` 成功时只写一个 JSON 对象。诊断和 `--verbose` 进度走 stderr，执行失败返回非零退出码。 |
| 交互界面 | [ui/App.tsx](ui/App.tsx)、[DESIGN.md](DESIGN.md) | 无参数的 `yoke` 打开 NSH TUI。输入、状态和对话记录放在 TSX。通过 `yoke/native` 导出的 `Conversation` 实例发送消息，凭据留在 Rust。 |
| 多轮会话 | [src/conversation.rs](src/conversation.rs)、[src/tui.rs](src/tui.rs) | 模型调用在后台执行。普通续聊沿用 `session_id`，切换模型或权限后用已完成的对话启动新会话。工具权限由 Rust 校验。 |
| 技能 | [src/skills.rs](src/skills.rs) | 使用同版本的 `tinyskills` 读取技能。项目 `.agents/skills`、个人 `~/.yoke/skills`、个人 `~/.agents/skills` 按优先级排列。`/skills` 在本地列出目录，显式选中的技能以 `SKILL.md` 正文参与一轮模型请求。 |
| Provider 和凭据 | [src/config.rs](src/config.rs) | `--provider` 优先于配置中的 `provider`。选中命名 Provider 后，从该条目取地址和凭据，`--model` 可以覆盖它的模型。只有未选择 Provider 时才走顶层配置和 `OPENAI_*` 默认值。 |
| 模型与工具调用 | [src/agent.rs](src/agent.rs) | 通过 OpenHuman Embed 启动名为 `yoke` 的 agent，使用 Responses API。新增能力先查当前锁定版本的 Embed 接口，再考虑引入其他 Rust 库。OpenHuman CLI 供设计参考。 |
| 权限和审批 | [src/permissions.rs](src/permissions.rs) | 默认 `read-only`。`workspace-write` 启用工作区限制和 `Sandboxed`，Unix 文件工具检查已有硬链接。`full-access` 通过 `Access::trust` 授予工作目录所在文件系统的读写路径，沙箱为 `None`。OpenHuman 仍判定受保护路径。 |

## 两个容易误判的问题

- **换了 Provider，却连到了意外的服务。** `[providers.<名称>]` 中的名称是用户起的别名。排查时核对 `--verbose` 输出的模型和端点。凭据可以直接写在 `api_key` 中，也可以用 `$NAME` 引用进程环境变量。诊断信息要能定位出错字段，同时保护字段原值和请求头。
- **提示安全扫描超时。** `[screen.timeout]` 发生在发送模型请求之前。会话启动时先通过 OpenHuman 加载 TinySecurity，输入仍走原有的扫描和超时判定。排查启动错误时查模块发布包和网络，排查文件工具被拒绝时查权限和工作目录。

## OpenHuman 参考实现

- 调整斜杠命令时，先看 OpenHuman 如何用同一份命令元数据提供命令候选和帮助。路由由执行层负责。 [终端设计](https://github.com/tinyhumansai/openhuman/blob/68b725f3a5382a103a3f48002b23eb6325d61637/docs/plans/2026-10-10-02-minimal-terminal-ui-spec.md) · [命令清单实现](https://github.com/tinyhumansai/openhuman/blob/68b725f3a5382a103a3f48002b23eb6325d61637/crates/openhuman-core/src/commands/ops.rs)
- 调整技能读取、冲突规则或执行方式时，确认哪些行为已经由 `tinyskills` 提供。 [技能模块设计](https://github.com/tinyhumansai/openhuman/blob/68b725f3a5382a103a3f48002b23eb6325d61637/crates/openhuman-core/src/skills/README.md)

## 验证改动

改 Rust 代码时运行 `cargo fmt --all -- --check` 和 `cargo check --locked`。验证运行行为时执行一次 `cargo build --locked --bin yoke`，同一轮用例复用生成的二进制。

从仓库根目录运行 `python3 .agents/skills/verify/drive.py doctor`，再把 `doctor` 换成与改动对应的用例。配置和凭据用 `providers`，stdin 用 `exec`，JSON 和诊断用 `output`，启动入口用 `entrypoints`，工具权限用 `permissions`。权限用例还要核对工作目录内外文件的实际变化，工具被拒绝后，这一轮对话仍可能成功结束。

改动 TUI 命令、补全、会话或技能后，构建二进制并运行 `python3 tests/tui.py`。用例需要 tmux。为隔离运行提供本地 TinySecurity、TinyBox release bundle，路径通过 `OPENHUMAN_BUNDLED_MODULES` 传入。用例会核对屏幕、Responses 请求和文件结果。

使用验证脚本创建的临时用户目录、测试凭据和本地 Responses 端点。不要用个人配置或真实 DeepSeek 做冒烟测试。用例和证据文件的说明见[验证指南](.agents/skills/verify/SKILL.md)。
