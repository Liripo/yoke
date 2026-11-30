import { computed, effect, keymap, mount, Scroll, signal, Text, View } from "nsh";
import type { InputRef, ScrollRef } from "nsh";
import { Input } from "nsh/base";
import { Conversation } from "yoke/native";

type Status = { kind: "ready" } | { kind: "sending" } | { kind: "error"; message: string };
type Permission = "read-only" | "workspace-write" | "full-access";
const commands = [
  { name: "/help", args: "", description: "查看命令" },
  { name: "/status", args: "", description: "查看当前设置" },
  { name: "/skills", args: "[名称] [任务]", description: "列出或使用技能" },
  { name: "/model", args: "[ID]", description: "查看或切换模型" },
  { name: "/permissions", args: "[read-only|workspace-write|full-access]", description: "查看或切换权限" },
];
const permissionModes: Permission[] = ["read-only", "workspace-write", "full-access"];
const help = commands.map(({ name, args, description }) => [name, args, description].filter(Boolean).join("  ")).join("\n");

function Chat() {
  const conversation = new Conversation();
  const draft = signal("");
  const history = signal("");
  const status = signal<Status>({ kind: "ready" });
  const model = signal("");
  const configuredModel = Conversation.configuredModel();
  const currentModel = () => model() || configuredModel || "配置默认模型";
  const permissions = signal<Permission>("read-only");
  let composer: InputRef | undefined;
  let transcript: ScrollRef | undefined;

  const active = signal(0);
  const editingSkill = computed(() => /^\/skills\s+\S*$/.test(draft()));
  const skillNames = computed(() => {
    if (!editingSkill()) return [];
    try {
      return Conversation.listSkills().map((skill) => skill.name);
    } catch {
      // Submitting /skills reports the discovery error in the chat.
      return [];
    }
  });
  const choices = computed(() => {
    const value = draft();
    if (!value.startsWith("/") || status().kind === "sending") return [];
    if (!/\s/.test(value)) {
      return commands.filter((command) => command.name.startsWith(value))
        .map(({ name, args }) => name + (args ? " " : ""));
    }
    const match = /^(\/permissions|\/skills)\s+(\S*)$/.exec(value);
    if (!match) return [];
    const names = match[1] === "/permissions" ? permissionModes : skillNames();
    return names.filter((name) => name.startsWith(match[2]))
      .map((name) => `${match[1]} ${name}${match[1] === "/skills" ? " " : ""}`);
  });

  function edit(value: string) {
    active.set(0);
    draft.set(value);
  }

  function navigate(key: string) {
    const items = choices();
    if (!items.length) return;
    if (key === "Tab") {
      edit(items[active()] ?? items[0]);
    } else if (key === "ArrowDown" || key === "ArrowUp") {
      active.set((active() + (key === "ArrowDown" ? 1 : -1) + items.length) % items.length);
    }
  }

  const menuOpen = computed(() => choices().length > 0);
  effect(() => {
    if (menuOpen()) {
      keymap.bind({
        tab: () => navigate("Tab"),
        up: () => navigate("ArrowUp"),
        down: () => navigate("ArrowDown"),
      }, { when: "always", overFocused: true });
    }
  });

  function menuText(): string {
    const items = choices();
    const start = Math.max(0, active() - 3);
    return items.slice(start, start + 4)
      .map((item, index) => `${start + index === active() ? "›" : " "} ${item.trimEnd()}`).join("\n");
  }

  function addTurn(prompt: string, reply: string) {
    const previous = history();
    const turn = `你\n${prompt}\n\nYoke\n${reply}`;
    history.set(previous ? `${previous}\n\n${turn}` : turn);
  }

  function runCommand(line: string): string {
    const [command, ...args] = line.split(/\s+/);
    switch (command) {
      case "/help": return args.length ? "用法：/help" : help;
      case "/skills": {
        const skills = Conversation.listSkills();
        return skills.length
          ? skills.map(({ name, description, source }) => `${name}  [${source}]  ${description}`).join("\n")
          : "没有找到可用技能。";
      }
      case "/status":
        return args.length ? "用法：/status" : `模型：${currentModel()}\n权限：${permissions()}`;
      case "/model":
        if (args.length > 1) return "用法：/model [ID]";
        if (args.length === 1) model.set(args[0]);
        return `模型：${currentModel()}`;
      case "/permissions": {
        if (args.length === 0) return `权限：${permissions()}`;
        const mode = args[0];
        if (args.length !== 1 || (mode !== "read-only" && mode !== "workspace-write" && mode !== "full-access")) {
          return "用法：/permissions [read-only|workspace-write|full-access]";
        }
        permissions.set(mode);
        return `权限：${mode}`;
      }
      default: return `未知命令 ${command}。输入 /help 查看可用命令。`;
    }
  }

  async function send(prompt: string) {
    const line = prompt.trim();
    if (!line || status().kind === "sending") return;
    const skill = /^\/skills\s+(\S+)(?:\s+([\s\S]*))?$/.exec(line);
    try {
      if (line.startsWith("/") && !skill) {
        addTurn(line, runCommand(line));
        draft.set("");
        status.set({ kind: "ready" });
        return;
      }
      status.set({ kind: "sending" });
      const reply = skill
        ? await conversation.send(skill[2] || `使用 ${skill[1]} 技能。`, model(), permissions(), skill[1])
        : await conversation.send(prompt, model(), permissions());
      addTurn(prompt, reply);
      draft.set("");
      status.set({ kind: "ready" });
    } catch (error: unknown) {
      status.set({ kind: "error", message: error instanceof Error ? error.message : String(error) });
    } finally {
      composer?.focus();
    }
  }

  function statusText(): string {
    const current = status();
    switch (current.kind) {
      case "ready": return "";
      case "sending": return "正在处理…";
      case "error": return `错误 · ${current.message}`;
    }
  }

  return (
    <View class="flex-1 flex-col bg-background px-2">
      <Text class="font-bold text-foreground">Yoke  ·  {currentModel()}  ·  {permissions()}</Text>
      <Scroll ref={transcript} class="flex-1">
        <View onLayout={() => transcript?.scrollToEnd({ animated: false })}>
          <Text class="text-foreground">{history()}</Text>
        </View>
      </Scroll>
      <Text class={status().kind === "error" ? "text-destructive" : "text-muted-foreground"}>{statusText()}</Text>
      <Text class={choices().length ? "text-foreground" : "hidden"}>{menuText()}</Text>
      <Input
        ref={composer}
        autoFocus
        value={draft()}
        onChange={({ value }) => edit(value)}
        onSubmit={({ text }) => send(text)}
        readonly={status().kind === "sending"}
        submitBehavior="submit"
        placeholder="输入消息"
        class="h-12 border border-input px-2 text-foreground focus:border-ring"
      />
      <Text class="text-muted-foreground">
        {choices().length ? "↑↓ 选择   Tab 补全   Enter 发送" : "Enter 发送   /help 命令   Ctrl+C 退出"}
      </Text>
    </View>
  );
}

mount(Chat);
