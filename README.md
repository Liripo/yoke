# Yoke

Yoke 是一个 Rust 写的 AI 助手。

## 安装

### 下载二进制文件
to do。

### 手动编译

手动编译需要安装 Rust。在 Yoke 源码目录运行以下命令。首次构建会下载依赖。

```sh
cargo install --locked --path .
```

## 配置运行

在 `~/.yoke/config.toml` 中填入以下配置。

```toml
provider = "openai"
[providers.openai]
base_url = ""
model = "gpt-6.1-sol"
api_key = "$OPENAI_API_KEY"
```

在终端运行 `yoke` 打开对话界面。在源码目录可以直接用 `cargo run`。输入消息后按 Enter 发送，按 Ctrl+C 退出。

输入 `/` 查看命令。用 ↑↓ 选择候选，按 Tab 补全，按 Enter 执行。

| 命令 | 用途 |
| --- | --- |
| `/help` | 查看全部命令。 |
| `/status` | 查看当前模型和权限。 |
| `/model [模型 ID]` | 查看当前模型，或在当前 Provider 下切换模型。 |
| `/permissions [模式]` | 查看或切换当前会话使用的工具权限。 |
| `/skills [名称] [任务]` | 列出技能，或使用指定技能开始一轮对话。 |

`/skills` 读取每个技能目录中的 `SKILL.md`。同名时按当前项目的 `.agents/skills`、`~/.yoke/skills`、`~/.agents/skills` 的顺序选择。`/model` 和 `/permissions` 从下一轮生效，并保留本次对话的消息。

在脚本或管道中使用 `yoke exec`。要查看所用模型和安全检查结果，加上 `--verbose`。

```sh
yoke exec --provider openai --verbose '你好'
```

首次发送消息时，Yoke 会加载 OpenHuman 的 TinySecurity 模块。缓存缺失时需要下载发布包。模块启动失败时，错误会提示检查网络或缓存。

## 执行权限

`yoke exec` 默认使用 `read-only`。用 `--permissions` 为本次执行选择权限。

| 模式 | 工具权限 |
| --- | --- |
| `read-only` | 读取、列出和搜索 `--cwd` 中的文件。 |
| `workspace-write` | 还可以在 `--cwd` 中创建、修改和补丁编辑文件。在 Unix 上，内置文件工具拒绝修改已有硬链接的目标。 |
| `full-access` | 开放 OpenHuman 默认工具，允许在工作目录所在文件系统内访问路径。OpenHuman 的受保护路径规则和进程权限继续生效。 |

```sh
yoke exec --permissions workspace-write '修改 README 中的拼写错误'
```
