# 在 Yoke 中改代码

Yoke 用 Rust 和 Rig 实现本地编码工作流。参考本地 `../codex/codex-rs` 中的 `exec`、`core`、`tui` 和 `app-server`，先追到对应的行为和测试，再在 Yoke 的执行接口上实现。安装、配置和命令用法见 [README.md](README.md)。

改后端前，先查 `Cargo.lock` 锁定版本的 Rig 源码和测试。优先复用 Rig 的模型、工具和进程接口。调整 shell 权限时，先查本地 Codex 的 `sandboxing`、`linux-sandbox` 和 `windows-sandbox-rs`。

Yoke 的权限语义以本地 Codex 为准。修改权限时，对照 Codex 的权限预设、审批触发条件和 Guardian 判定规则，并用测试覆盖对应行为。shell 按工作区范围和受保护路径启动平台沙箱，避免在每次启动前递归扫描项目。

## 从哪一层改

| 改动 | 先读 | 需要保留的行为 |
| --- | --- | --- |
| 命令行 | [src/main.rs](src/main.rs) | `yoke exec` 执行一轮，接受位置参数或管道输入。stdout 留给回复，`--json` 成功时只写一个 JSON 对象。诊断和 `--verbose` 进度走 stderr，执行失败返回非零退出码。 |
| 交互界面 | [ui/App.tsx](ui/App.tsx)、[ui/desktop/App.tsx](ui/desktop/App.tsx)、[DESIGN.md](DESIGN.md) | 无参数的 `yoke` 打开 NSH TUI。`yoke-desktop` 通过 `gui` feature 启动 GPUI Kit，使用 NSH 的 GPUI 后端渲染桌面 TSX。两个界面通过 `yoke/native` 的 `Conversation` 发送消息和处理审批，凭据留在 Rust。 |
| 多轮会话 | [src/conversation.rs](src/conversation.rs)、[src/conversation/sessions.rs](src/conversation/sessions.rs) | 续聊保留本轮模型消息和工具结果。切换模型或权限、取消当前轮、打开已保存会话后，用已完成的对话重建上下文。`Conversation` 在创建时绑定项目实际路径。`rig-memory` 将已完成的提问、回复和思考内容写入 JSONL，项目权限由 Rust 校验。 |
| 技能 | [src/skills.rs](src/skills.rs) | 项目 `.agents/skills`、个人 `~/.yoke/skills`、个人 `~/.agents/skills` 按优先级排列。`/skills` 列出并管理技能，禁用状态按路径保存。发送包含 `$技能名` 的消息时，已启用技能的 `SKILL.md` 正文参与本轮请求。 |
| Provider 和凭据 | [src/config.rs](src/config.rs) | `--provider` 优先于配置中的 `provider`。选中命名 Provider 后，从该条目取地址和凭据，`--model` 可以覆盖它的模型。只有未选择 Provider 时才走顶层配置和 `OPENAI_*` 默认值。 |
| 模型与工具调用 | [src/agent.rs](src/agent.rs) | Rig 发起 Responses 流式请求，Yoke 按权限执行 `function_call`，再用对应的 ID 回传工具结果。 |
| 权限和审批 | [src/permissions.rs](src/permissions.rs)、[src/conversation/approvals.rs](src/conversation/approvals.rs) | `exec` 默认 `read-only`。TUI 默认权限取决于目录信任和 Git 项目检测。Ask for approval 与 Approve for me 共用工作区沙箱，分别由用户和模型处理审批。命令批准按项目目录、执行权限和命令匹配。旧版按目录保存的规则仍按原目录生效。旧版全局规则停止生效。工作区文件操作使用目录句柄限制路径并检查硬链接。 |

## 排查执行问题

- **换了 Provider，却连到了意外的服务。** `[providers.<名称>]` 中的名称是用户起的别名。排查时核对 `--verbose` 输出的模型和端点。凭据可以直接写在 `api_key` 中，也可以用 `$NAME` 引用进程环境变量。诊断信息要能定位出错字段，同时保护字段原值和请求头。
- **工具调用被拒绝。** 核对当前权限、会话工作目录和用户审批结果。受限 shell 还需要可用的平台沙箱。

## 验证改动

在当前项目目录运行验证，复用 `target/` 缓存。用临时 `HOME` 隔离测试配置。

改 TSX 时使用 `nsh.json` 声明版本的 NSH CLI，运行 `nsh check`，再按[开发命令](DEVELOPING.md)构建并实跑对应界面。

- 新增 `yoke/native` Rust 导出时，为导出项写 `///` 文档注释。NSH 会把注释写入生成的 TypeScript 声明。
- TSX 使用自定义主题类时，在 `nsh.json` 的 `theme.cssVars` 中声明对应 token，并与运行时主题的亮色和暗色定义保持一致。构建时检查是否出现 `unknown class` 或 `without a doc comment` 警告。

改 Rust 代码时运行 `cargo fmt --all -- --check` 和 `cargo check --locked`。验证运行行为时执行一次 `cargo build --locked --bin yoke`，同一轮用例复用生成的二进制。

从仓库根目录运行 `python3 .agents/skills/verify/drive.py doctor`，再把 `doctor` 换成与改动对应的用例。配置和凭据用 `providers`，stdin 用 `exec`，JSON 和诊断用 `output`，启动入口用 `entrypoints`，工具权限用 `permissions`。权限用例还要核对工作目录内外文件的实际变化，工具被拒绝后，这一轮对话仍可能成功结束。

改动 TUI 命令、补全、会话或技能后，构建二进制并运行 `python3 tests/tui.py`。用例需要 tmux 和 curl，Linux 上的 shell 审批用例还需要 Bubblewrap。用例会核对屏幕、Responses 请求和文件结果。

使用验证脚本提供的测试凭据和本地 Responses 端点。不要用个人配置或真实 DeepSeek 做冒烟测试。用例和证据文件的说明见[验证指南](.agents/skills/verify/SKILL.md)。
