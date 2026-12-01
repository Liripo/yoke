# Yoke 使用指南

## 配置模型

在 `~/.yoke/config.toml` 中填入以下配置。

```toml
provider = "openai"
[providers.openai]
base_url = ""
model = "gpt-6.1-sol"
api_key = "$OPENAI_API_KEY"
```

要为同一 Provider 添加多个模型，可以在对应配置块加上 `models = ["模型 ID 1", "模型 ID 2"]`。`model` 指定默认模型。

## 交互终端

在终端运行 `yoke` 打开对话界面。输入消息后按 Enter 发送。

拖选对话或草稿中的文字，松开鼠标即可复制，也可以按 Ctrl+C 或 Ctrl+Insert。选中对话后，直接打字或用终端的粘贴快捷键，输入会回到草稿框。输入框中的 Ctrl+V 和 Shift+Insert 也能粘贴。没有选区时，Ctrl+C 退出。

输入框为空时，按 ↑ 找回上一条消息或命令，再用 ↑↓ 浏览本次会话的输入历史。输入 `/` 查看命令。用 ↑↓ 选择候选，按 Tab 或 Enter 补全。命令完整时，按 Enter 执行。

发送消息后，按 Esc 中断当前轮。中断后，输入框会恢复这条消息供修改或重试。

| 命令 | 用途 |
| --- | --- |
| `/help` | 查看全部命令。 |
| `/status` | 查看当前模型和权限。 |
| `/models [模型 ID]` | 打开模型菜单，或输入模型 ID 在当前 Provider 下切换。 |
| `/permissions [模式]` | 打开权限选择菜单，也可输入模式名直接切换。 |
| `/new` | 在当前工作目录开始新会话。 |
| `/resume [ID]` | 选择当前目录的已保存会话，或按 ID 直接恢复。 |
| `/skills [名称] [任务]` | 列出技能，或使用指定技能开始一轮对话。 |

`/skills` 读取每个技能目录中的 `SKILL.md`。同名时按当前项目的 `.agents/skills`、`~/.yoke/skills`、`~/.agents/skills` 的顺序选择。用 `/models` 或 `/permissions` 调整的设置从下一轮生效，本次对话的消息会保留。

在模型菜单里按 ↑↓ 选择，按 Enter 确认，按 Esc 返回。打开菜单时会获取当前 Provider 的列表。选择「获取模型」可以刷新指定 Provider。选择「默认模型」恢复配置中的默认值。

交互会话中的受限 shell 命令需要单次批准。批准后，命令仍在工作区沙箱中运行，网络保持关闭。macOS 使用 Seatbelt，Linux 需要安装 Bubblewrap（`bwrap`），Windows 使用 AppContainer。

## 单轮执行

在脚本或管道中使用 `yoke exec`。要查看所用模型、请求端点和工具进度，加上 `--verbose`。

```sh
yoke exec --provider openai --verbose '你好'
```

服务返回思考文本时，`--json` 将它放在 `reasoning` 字段里，服务报告的思考用量出现在 `usage.reasoning_tokens`。普通文本模式下，`--verbose` 把思考内容写到 stderr，方便 stdout 直接接入管道。

## macOS 桌面

在源码目录运行 `cargo install --locked --path . --features gui` 安装桌面应用，然后在要处理的目录运行 `yoke-desktop`。

桌面优先打开启动目录。点击 **添加项目** 选择本地文件夹。点击 **新建聊天** 在当前项目开始会话。侧栏的 **最近** 可以直接打开不同项目里的会话。模型工具在会话所属的项目目录执行。

在项目行的 **⋯** 菜单中可以打开 Finder（Windows 上为资源管理器）、复制路径或归档项目。归档后，项目和它的聊天会从侧栏的活跃列表和 **最近** 隐藏。点击侧栏底部的 **设置** 或按 `⌘,`（Windows 上为 `Ctrl+,`）。在 **归档项目** 中恢复项目或删除它的 Yoke 记录和聊天历史。删除确认会显示聊天条数，项目目录和磁盘文件会保留。

在 **设置 → 模型服务** 中新增或编辑 Provider。填写 API 根地址和密钥后，点 **获取模型**，从返回的文本模型中选择，也可以手动输入模型 ID。点击 **保存并设为默认** 后，桌面和命令行都会用此 Provider 和模型作为默认值。API Key 可以填原值，也可以用 `$变量名` 引用环境变量。编辑同一服务时留空会沿用已有凭据。配置保存在 `~/.yoke/config.toml`。

在桌面输入框按 Enter 发送，按 Shift+Enter 换行，按 Esc 中断。输入框随文字增高，达到上限后在框内滚动。

点击 **添加附件** 选择文件。文件名显示在输入框上方，可在发送前移除。支持 PNG、JPEG、WebP、GIF、PDF，以及 UTF-8 文本、Markdown 和 CSV。模型需支持对应的图片或 PDF 输入。Yoke 将附件内容随消息发送给模型服务。

点击输入框右下角的模型名称，在卡片内选择模型、Provider 和思考深度。打开模型列表时，Yoke 会读取当前 Provider 的模型目录，也可以用菜单里的「获取模型」或「刷新模型」查询指定 Provider。请求沿用该 Provider 的 `base_url`，例如 `https://api.openai.com/v1` 对应 `GET /v1/models`。

Yoke 优先按服务返回的输出类型筛选，保留支持 `text` 输出的模型。服务省略输出类型时，Yoke 按模型名称排除已知的专用模型。模型目录按端点和凭据在内存中缓存 10 分钟，刷新失败时显示上次成功的列表。也可以选择配置中的模型，或通过「输入模型 ID…」手动指定。

**思考深度** 从左到右为低、中、高。点击重置可恢复模型默认设置。滑动选择低、中或高后，Yoke 会在下次发送时把档位交给 Provider。可用档位取决于模型服务。

点击底栏的圆环查看当前会话的上下文占用。读数在每轮模型回复后更新，随会话保存。有窗口容量数据时会同时显示占用比例。

终端和桌面共用 `~/.yoke/sessions/<会话 ID>/logs/yoke.jsonl` 中的 Rig 会话日志。日志保存已完成的提问、回复、思考内容和工具调用摘要。`/resume` 恢复当前项目的会话，模型取当前配置，权限从 **Ask for approval** 开始。附件在已保存的聊天中显示文件名。恢复聊天后可重新添加需要继续讨论的文件。
