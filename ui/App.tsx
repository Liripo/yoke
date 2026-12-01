import { batch, computed, effect, host, keymap, mount, nativeComponent, Scroll, setTheme, signal, Text, View, windowSize } from "nsh";
import type { InputRef, ScrollRef } from "nsh";
import { Input, TextView } from "nsh/base";
import { Conversation } from "yoke/native";

const theme = {
  cssVars: {
    dark: {
      background: "#3B404C",
      foreground: "#F3EDE3",
      card: "#4A505C",
      "card-foreground": "#F3EDE3",
      muted: "#515764",
      "muted-foreground": "#BDB2A4",
      primary: "#E8A989",
      "primary-foreground": "#271B11",
      "composer-prompt": "#F2D083",
      "transcript-prompt": "#5A5F69",
      "transcript-code": "#ABCEF8",
      border: "#655A50",
      input: "#655A50",
      ring: "#E8A989",
      destructive: "#F5A29B",
      warning: "#EDC380",
    },
    light: {
      background: "#FAF7F0",
      foreground: "#28221C",
      card: "#EEE7DA",
      "card-foreground": "#28221C",
      muted: "#E3D9C9",
      "muted-foreground": "#62574A",
      primary: "#874411",
      "primary-foreground": "#FFF8EE",
      "composer-prompt": "#8D5900",
      "transcript-prompt": "#EEE9DF",
      "transcript-code": "#305E94",
      border: "#AD9D88",
      input: "#AD9D88",
      ring: "#874411",
      destructive: "#9C302D",
      warning: "#754711",
    },
  },
};

type Status =
  | { kind: "ready" }
  | { kind: "sending" | "stopping"; prompt: string }
  | { kind: "notice"; tone: "neutral" | "warning" | "error"; message: string };
type Entry =
  | { kind: "command"; prompt: string; reply: string }
  | { kind: "message"; prompt: string; reply: string; reasoning?: string; tools: ToolActivity[] };
type ToolActivity = Awaited<ReturnType<Conversation["send"]>>["tools"][number];
type Approval = { id: string; tool: string; summary: string };
type SavedSessions = Awaited<ReturnType<Conversation["listSessions"]>>;
type ModelCatalog = ReturnType<typeof Conversation.modelCatalog>;
type ModelOption = ModelCatalog["models"][number];
type ModelPicker = {
  kind: "models";
  catalog: ModelCatalog;
  discovered: ModelOption[];
  discovery: { kind: "ready" } | { kind: "loading"; provider: string } | { kind: "warning"; message: string };
};
type ModelChoice = { key: string; label: string; current: boolean } & (
  | { kind: "default" }
  | { kind: "model"; option: ModelOption }
  | { kind: "discover"; provider: string }
);
type Picker =
  | { kind: "permissions" }
  | { kind: "loading-session"; creating: boolean }
  | { kind: "resume"; sessions: SavedSessions }
  | ModelPicker;

function modelKey(option: ModelOption) {
  return JSON.stringify([option.provider ?? "", option.model]);
}

function modelLabel(option: ModelOption) {
  return option.provider ? `${option.model} · ${option.provider}` : option.model;
}

const modes = [
  { value: "ask", label: "Ask for approval", detail: "允许在工作区内读写。写入命令和联网操作需要确认。" },
  { value: "approve-for-me", label: "Approve for me", detail: "工作区内的普通操作自动放行。高风险操作需要确认。" },
  { value: "full-access", label: "Full Access", detail: "允许操作工作区以外的文件。系统路径保护仍生效。" },
  { value: "read-only", label: "Read Only", detail: "读取和搜索工作区文件。切换模式可执行写入。" },
] as const;
type Mode = (typeof modes)[number];

const commands = [
  { name: "/help", args: "", description: "查看命令" },
  { name: "/status", args: "", description: "查看模型和权限" },
  { name: "/new", args: "", description: "新建会话" },
  { name: "/resume", args: "[ID]", description: "恢复会话" },
  { name: "/skills", args: "[名称] [任务]", description: "查看或使用技能" },
  { name: "/models", args: "[ID]", description: "查看或切换模型" },
  { name: "/permissions", args: "[模式]", description: "选择工具权限" },
];
const help = commands.map(({ name, args, description }) => [name, args, description].filter(Boolean).join("  ")).join("\n");

const terminalColumnWidth = 8;
const terminalRowHeight = 16;
const shortTerminal = () => windowSize().height <= 15 * terminalRowHeight;
const ComposerBackground = nativeComponent<{ hasSelection: boolean }>("yoke.composer-background", { props: ["hasSelection"] });

function SessionHeader(props: { directory: string; model: string }) {
  return (
    <View class="flex-row shrink-0 gap-x-4 px-2 py-2">
      <If when={!shortTerminal()}>
        <View class="w-10 shrink-0">
          <Text class="text-foreground">{"▀▄ "}<Text class="text-primary">▄▀</Text></Text>
          <Text class="text-foreground">{"  █"}</Text>
        </View>
      </If>
      <View class="min-w-0 flex-1">
        <View class="flex-row items-center gap-x-3">
          <Text class="shrink-0 font-bold text-foreground">Yoke</Text>
          <Text class="min-w-0 flex-1 truncate text-muted-foreground">{props.model}</Text>
        </View>
        <Text class="truncate text-muted-foreground">{props.directory}</Text>
      </View>
    </View>
  );
}

function Composer(props: {
  value: string;
  locked: boolean;
  onEdit: (value: string) => void;
  onSubmit: (value: string) => void;
  inputRef: (input: InputRef) => void;
}) {
  const contentHeight = signal(terminalRowHeight);
  const columns = signal(0);
  const divider = () => "─".repeat(columns());
  const hasSelection = signal(false);
  const height = () => {
    const limit = (shortTerminal() ? 2 : 3) * terminalRowHeight;
    return props.value ? Math.min(contentHeight(), limit) : terminalRowHeight;
  };
  return (
    <View class="shrink-0" onLayout={({ bounds }) => columns.set(Math.floor(bounds.size.width / terminalColumnWidth))}>
      <Text class="h-4 text-border">{divider()}</Text>
      <View class="relative mx-2" style={{ height: height() }}>
        <Text class="absolute left-0 top-0 font-bold text-composer-prompt">›</Text>
        <Input
          ref={(input) => props.inputRef(input)}
          autoFocus
          accessibilityLabel="消息"
          value={props.value}
          onChange={({ value }) => props.onEdit(value)}
          onContentSizeChange={({ size }) => contentHeight.set(Math.max(terminalRowHeight, size.height))}
          onSelectionChange={({ start, end }) => hasSelection.set(start !== end)}
          onSubmit={({ text }) => props.onSubmit(text)}
          readonly={props.locked}
          multiline
          submitBehavior="submit"
          placeholder="输入消息"
          class="absolute inset-y-0 left-4 right-0 text-foreground"
        />
        <ComposerBackground class="absolute inset-0" style={{ pointerEvents: "none" }} hasSelection={hasSelection()} />
      </View>
      <Text class="h-4 text-border">{divider()}</Text>
    </View>
  );
}

function EntryBlock(props: { entry: Entry }) {
  return props.entry.kind === "command" ? (
    <View class="px-3">
      <Text class="font-bold text-primary">{props.entry.prompt}</Text>
      <Text class="text-muted-foreground">{props.entry.reply}</Text>
    </View>
  ) : (
    <View class="gap-4">
      <View class="bg-transcript-prompt px-3 py-2" accessibilityLabel="用户消息">
        <Text class="text-card-foreground">{props.entry.prompt}</Text>
      </View>
      <View class="px-3 gap-1">
        <If when={props.entry.kind === "message" ? props.entry.reasoning : undefined}>
          {(reasoning) => <Thinking text={reasoning()} />}
        </If>
        <ToolCalls tools={props.entry.kind === "message" ? props.entry.tools : []} />
        <Text class="font-bold text-primary">Yoke</Text>
        <TextView
          markdown={props.entry.reply}
          classes={{ code: "text-transcript-code", codeBlock: "bg-card" }}
          styles={{ code: { backgroundColor: "transparent" } }}
        />
      </View>
    </View>
  );
}

function Thinking(props: { text: string }) {
  return (
    <View class="mb-2 gap-1 text-muted-foreground">
      <Text class="font-bold text-muted-foreground">思考</Text>
      <Text class="text-muted-foreground">{props.text}</Text>
    </View>
  );
}

function ToolCalls(props: { tools: ToolActivity[] }) {
  return (
    <Each of={props.tools} key={(tool) => tool.index}>
      {(tool) => (
        <Text class={tool().success === false ? "text-destructive" : "text-muted-foreground"}>
          • {tool().success == null ? "调用中" : tool().success ? "已完成" : "失败"} · {tool().name}
          {tool().target ? ` · ${tool().target}` : ""}
        </Text>
      )}
    </Each>
  );
}

function Chat() {
  const conversation = new Conversation();
  const directory = Conversation.workingDirectory();
  const draft = signal("");
  const streamingReasoning = signal("");
  const streamingTools = signal<ToolActivity[]>([]);
  let submitted: string[] = [];
  const historyIndex = signal<number | undefined>(undefined);
  const history = signal<Entry[]>([]);
  const status = signal<Status>({ kind: "ready" });
  const model = signal<ModelOption | undefined>(undefined);
  const configuredModel = signal(Conversation.configuredModel());
  const currentModel = () => {
    const selected = model();
    return selected ? modelLabel(selected) : configuredModel() || "模型未就绪";
  };
  const permission = signal<Mode>(modes[0]);
  const approvals = signal<Approval[]>([]);
  const approval = () => approvals()[0];
  const picker = signal<Picker | undefined>(undefined);
  const active = signal(0);
  let composer: InputRef | undefined;
  let transcript: ScrollRef | undefined;

  const busy = () => status().kind === "sending" || status().kind === "stopping";
  const locked = () => busy() || picker() !== undefined;
  host.on("yoke.composer-input", (text) => {
    if (!composer || locked() || typeof text !== "string") return;
    transcript?.clearSelection();
    edit(draft() + text);
    composer.focus();
  });
  const skillInput = computed(() => /^\/skills\s+\S*$/.test(draft()));
  const catalog = computed(() => {
    if (!skillInput()) return [];
    try {
      return Conversation.listSkills();
    } catch {
      return [];
    }
  });
  const choices = computed(() => {
    const value = draft();
    if (!value.startsWith("/") || historyIndex() !== undefined || locked()) return [];
    if (!/\s/.test(value)) {
      return commands.filter((command) => command.name.startsWith(value)).map((command) => ({
        value: command.name + (command.args ? " " : ""),
        description: command.description,
      }));
    }
    const match = /^(\/permissions|\/skills)\s+(\S*)$/.exec(value);
    if (!match) return [];
    const prefix = match[2];
    if (match[1] === "/permissions") {
      return modes.filter((mode) => mode.value.startsWith(prefix)).map((mode) => ({
        value: `/permissions ${mode.value}`,
        description: mode.label,
      }));
    }
    return catalog().filter((skill) => skill.name.startsWith(prefix)).map((skill) => ({
      value: `/skills ${skill.name} `,
      description: skill.description,
    }));
  });
  const menuOpen = computed(() => choices().length > 0);
  const selectedChoice = () => choices()[active()];
  const exactChoice = computed(() => {
    const line = draft().trim().split(/\s+/).join(" ");
    return selectedChoice()?.value.trim() === line;
  });
  const firstVisible = () => Math.max(0, active() - 3);
  const visibleChoices = () => choices().slice(firstVisible(), firstVisible() + 4);
  const modelPicker = () => {
    const current = picker();
    return current?.kind === "models" ? current : undefined;
  };
  const modelChoices = computed(() => {
    const current = modelPicker();
    if (!current) return [];
    const { catalog, discovered } = current;
    const selected = model();
    const selectedOption = selected && {
      model: selected.model,
      provider: selected.provider ?? catalog.configuredProvider,
    };
    const selectedKey = selectedOption && modelKey(selectedOption);
    const defaultKey = catalog.current && modelKey(catalog.current);
    const items: ModelChoice[] = [{
      kind: "default",
      key: "default",
      label: catalog.current ? `默认模型 · ${modelLabel(catalog.current)}` : "默认模型",
      current: !selected,
    }];
    const options = new Map([...catalog.models, ...discovered].map((option) => [modelKey(option), option]));
    if (selectedOption && selectedKey) options.set(selectedKey, selectedOption);
    for (const [key, option] of options) {
      if (key !== defaultKey || key === selectedKey) {
        items.push({ kind: "model", key, option, label: modelLabel(option), current: key === selectedKey });
      }
    }
    for (const provider of new Set([catalog.configuredProvider ?? "", ...catalog.providers, ""])) {
      items.push({
        kind: "discover",
        key: `discover:${provider}`,
        provider,
        label: `获取模型 · ${provider || "顶层配置"}`,
        current: false,
      });
    }
    return items;
  });
  const modelDiscoveryMessage = () => {
    const discovery = modelPicker()?.discovery;
    if (discovery?.kind === "loading") return `正在获取 ${discovery.provider} 的模型…`;
    return discovery?.kind === "warning" ? discovery.message : "";
  };
  const sessions = () => {
    const current = picker();
    return current?.kind === "resume" ? current.sessions : [];
  };
  const selectedSession = () => sessions()[active()];
  const sessionLoadingMessage = () => {
    const current = picker();
    if (current?.kind === "loading-session") {
      return current.creating ? "正在新建会话…" : "正在读取会话…";
    }
    return "";
  };
  const pendingPrompt = () => {
    const current = status();
    return current.kind === "sending" || current.kind === "stopping" ? current.prompt : "";
  };
  const notice = () => {
    const current = status();
    return current.kind === "notice" ? current : undefined;
  };
  const noticeColor = () => {
    const tone = notice()?.tone;
    return tone === "error" ? "text-destructive" : tone === "warning" ? "text-warning" : "text-muted-foreground";
  };
  const shortcuts = () => {
    if (status().kind === "stopping") return "";
    if (busy()) return "Esc 中断";
    const current = picker();
    if (current?.kind === "loading-session") return "";
    if (current?.kind === "permissions" || current?.kind === "models" || selectedSession()) return "↑↓ 选择   Enter 确认   Esc 返回";
    if (current?.kind === "resume") return "Esc 返回";
    if (menuOpen()) return exactChoice() ? "↑↓ 选择   Tab 补全   Enter 执行" : "↑↓ 选择   Tab/Enter 补全";
    if (windowSize().width < 480) return "Enter 发送   / 命令";
    return "Enter 发送   ↑↓ 历史   / 命令   Ctrl+C 退出";
  };

  function edit(value: string) {
    if (value === draft()) return;
    batch(() => {
      historyIndex.set(undefined);
      active.set(0);
      draft.set(value);
    });
  }

  function recall(by: -1 | 1) {
    const index = historyIndex();
    if (!submitted.length || (index === undefined && by === 1)) return;

    const nextIndex = Math.max(0, (index ?? submitted.length) + by);
    const next = submitted[nextIndex];
    batch(() => {
      historyIndex.set(next === undefined ? undefined : nextIndex);
      draft.set(next ?? "");
    });
  }

  function move(by: number, count: number) {
    if (count) active.set((active() + by + count) % count);
  }

  function closePicker() {
    picker.set(undefined);
    active.set(0);
    composer?.focus();
  }

  function chooseMode() {
    const selected = modes[active()];
    if (selected) {
      permission.set(selected);
      addEntry({ kind: "command", prompt: "/permissions", reply: `权限：${selected.label}` });
    }
    closePicker();
  }

  async function discoverModels(current: ModelPicker, provider: string | undefined, refresh: boolean) {
    const route = provider ?? current.catalog.configuredProvider ?? "";
    const pending: ModelPicker = {
      ...current,
      discovery: { kind: "loading", provider: route || "顶层配置" },
    };
    picker.set(pending);
    let result: Awaited<ReturnType<Conversation["fetchModels"]>>;
    try {
      result = await conversation.fetchModels(provider, refresh);
    } catch (error: unknown) {
      const message = error instanceof Error ? error.message : String(error);
      result = { models: [], warning: `无法获取模型目录。${message}` };
    }
    if (picker() !== pending) return;
    const highlighted = modelChoices()[active()]?.key;
    batch(() => {
      picker.set({
        ...pending,
        discovered: [...pending.discovered.filter((option) => (option.provider ?? "") !== route), ...result.models],
        discovery: result.warning ? { kind: "warning", message: result.warning } : { kind: "ready" },
      });
      active.set(Math.max(0, modelChoices().findIndex((choice) => choice.key === highlighted)));
    });
  }

  function chooseModel() {
    const current = modelPicker();
    const selected = modelChoices()[active()];
    if (!current || !selected) return;
    if (selected.kind === "discover") {
      if (current.discovery.kind !== "loading") void discoverModels(current, selected.provider, true);
      return;
    }
    model.set(selected.kind === "model" ? { ...selected.option, provider: selected.option.provider ?? "" } : undefined);
    addEntry({ kind: "command", prompt: "/models", reply: `模型：${currentModel()}` });
    closePicker();
  }

  function completeChoice() {
    const choice = selectedChoice();
    if (choice) edit(choice.value);
  }

  function resolveApproval(approve: boolean) {
    const request = approval();
    if (request && conversation.resolveApproval(request.id, approve)) {
      approvals.update((requests) => requests.filter(({ id }) => id !== request.id));
    }
  }

  function interrupt() {
    const current = status();
    if (current.kind === "sending" && conversation.interrupt()) {
      batch(() => {
        status.set({ kind: "stopping", prompt: current.prompt });
        approvals.set([]);
      });
    }
  }

  effect(() => {
    const current = picker();
    if (busy()) {
      const decision: Record<string, () => void> = approval()
        ? { y: () => resolveApproval(true), n: () => resolveApproval(false) }
        : {};
      keymap.bind({
        ...decision,
        escape: interrupt,
      }, { when: "always", overFocused: true });
    } else if (current?.kind === "permissions" || current?.kind === "resume" || current?.kind === "models") {
      const count = current.kind === "permissions" ? modes.length
        : current.kind === "models" ? modelChoices().length
        : current.sessions.length;
      keymap.bind({
        enter: () => {
          if (current.kind === "permissions") chooseMode();
          else if (current.kind === "models") chooseModel();
          else {
            const selected = selectedSession();
            if (selected) void changeSession({ id: selected.id });
          }
        },
        up: () => move(-1, count),
        down: () => move(1, count),
        escape: closePicker,
      }, { when: "always", overFocused: true });
    } else if (menuOpen()) {
      keymap.bind({
        tab: completeChoice,
        up: () => move(-1, choices().length),
        down: () => move(1, choices().length),
      }, { when: "always", overFocused: true });
    } else if (!current && (historyIndex() !== undefined || !draft())) {
      keymap.bind({
        up: () => recall(-1),
        down: () => recall(1),
      }, { when: "always", overFocused: true, repeat: true });
    }
  });

  function addEntry(entry: Entry) {
    history.update((entries) => [...entries, entry]);
  }

  async function changeSession(request: "list" | "new" | { id: string }) {
    const previous = picker();
    if (previous?.kind === "loading-session") return;
    const creating = request === "new";
    batch(() => {
      picker.set({ kind: "loading-session", creating });
      status.set({ kind: "ready" });
    });
    try {
      if (request === "list") {
        const saved = await conversation.listSessions();
        picker.set({ kind: "resume", sessions: saved });
        return;
      }
      const { messages } = await (request === "new"
        ? conversation.openSession()
        : conversation.openSession(request.id));
      batch(() => {
        submitted = messages.map(({ prompt }) => prompt);
        historyIndex.set(undefined);
        history.set(messages.map(({ prompt, reply, reasoning, tools }) => ({
          kind: "message", prompt, reply, reasoning: reasoning ?? undefined, tools,
        })));
        model.set(undefined);
        configuredModel.set(Conversation.configuredModel());
        permission.set(modes[0]);
        closePicker();
      });
    } catch (error: unknown) {
      batch(() => {
        picker.set(previous);
        const message = error instanceof Error ? error.message : String(error);
        status.set({ kind: "notice", tone: "error", message: `${creating ? "新建会话失败" : "恢复会话失败"} · ${message}` });
      });
      composer?.focus();
    }
  }

  function runCommand(line: string): string | undefined {
    const [command, ...args] = line.split(/\s+/);
    switch (command) {
      case "/help":
        return args.length ? "用法：/help" : help;
      case "/skills": {
        const skills = Conversation.listSkills();
        return skills.length
          ? skills.map(({ name, description, source }) => `${name}  [${source}]  ${description}`).join("\n")
          : "没有找到可用技能。";
      }
      case "/status":
        return args.length ? "用法：/status" : `模型：${currentModel()}\n权限：${permission().label}`;
      case "/new":
        if (args.length) return "用法：/new";
        void changeSession("new");
        return;
      case "/resume":
        if (args.length > 1) return "用法：/resume [ID]";
        void changeSession(args.length ? { id: args[0] } : "list");
        return;
      case "/models": {
        if (args.length > 1) return "用法：/models [ID]";
        if (args.length === 1) {
          model.set({ model: args[0], provider: model()?.provider });
          return `模型：${currentModel()}`;
        }
        try {
          const catalog = Conversation.modelCatalog();
          configuredModel.set(catalog.current?.model ?? Conversation.configuredModel());
          const current: ModelPicker = { kind: "models", catalog, discovered: [], discovery: { kind: "ready" } };
          picker.set(current);
          active.set(Math.max(0, modelChoices().findIndex((choice) => choice.current)));
          void discoverModels(current, model()?.provider ?? undefined, false);
        } catch (error: unknown) {
          const message = error instanceof Error ? error.message : String(error);
          return `无法读取模型目录。${message}`;
        }
        return;
      }
      case "/permissions": {
        if (!args.length) {
          active.set(modes.indexOf(permission()));
          picker.set({ kind: "permissions" });
          return;
        }
        const selected = modes.find(({ value }) => value === args[0]);
        if (args.length !== 1 || !selected) {
          return `用法：/permissions [${modes.map(({ value }) => value).join("|")}]`;
        }
        permission.set(selected);
        return `权限：${selected.label}`;
      }
      default:
        return `未知命令 ${command}。输入 /help 查看可用命令。`;
    }
  }

  async function send(prompt: string) {
    const line = prompt.trim();
    if (!line || locked()) return;
    if (line === draft().trim() && menuOpen() && !exactChoice()) {
      completeChoice();
      return;
    }
    if (submitted[submitted.length - 1] !== prompt) submitted.push(prompt);
    const skill = /^\/skills\s+(\S+)(?:\s+([\s\S]*))?$/.exec(line);
    try {
      if (line.startsWith("/") && !skill) {
        batch(() => {
          edit("");
          status.set({ kind: "ready" });
          const result = runCommand(line);
          if (result !== undefined) addEntry({ kind: "command", prompt: line, reply: result });
        });
        return;
      }

      batch(() => {
        edit("");
        streamingReasoning.set("");
        streamingTools.set([]);
        status.set({ kind: "sending", prompt });
      });
      const task = skill ? skill[2] || `使用 ${skill[1]} 技能。` : prompt;
      const selected = model();
      const { reply, reasoning, tools, warning } = await conversation.send(task, selected?.model ?? "", permission().value, (request: Approval) => {
        if (status().kind === "sending") approvals.update((requests) => [...requests, request]);
      }, skill?.[1], prompt, selected?.provider ?? undefined, undefined, undefined, (text) => {
        if (status().kind === "sending") streamingReasoning.update((previous) => previous + text);
      }, (tool) => {
        if (status().kind === "sending") {
          streamingTools.update((previous) => {
            const next = previous.slice();
            next[tool.index] = tool;
            return next;
          });
        }
      });
      batch(() => {
        approvals.set([]);
        streamingReasoning.set("");
        streamingTools.set([]);
        if (reply === undefined || reply === null) {
          edit(prompt);
          status.set({
            kind: "notice",
            tone: warning ? "warning" : "neutral",
            message: warning ? `已中断 · ${warning}` : "已中断",
          });
          return;
        }
        addEntry({ kind: "message", prompt, reply, reasoning: reasoning ?? undefined, tools });
        status.set(warning ? { kind: "notice", tone: "warning", message: warning } : { kind: "ready" });
      });
    } catch (error: unknown) {
      batch(() => {
        approvals.set([]);
        streamingReasoning.set("");
        streamingTools.set([]);
        draft.set(prompt);
        const message = error instanceof Error ? error.message : String(error);
        status.set({ kind: "notice", tone: "error", message: `发送失败 · ${message}` });
      });
    } finally {
      composer?.focus();
    }
  }

  return (
    <View class="flex-1 bg-background px-2">
      <View class="w-full max-w-[880px] mx-auto flex-1">
        <SessionHeader directory={directory} model={currentModel()} />

        <Scroll ref={transcript} class="min-h-0 flex-1">
          <View selectable class="gap-4 py-4" onLayout={() => transcript?.scrollToEnd({ animated: false })}>
            <Each of={history()}>{(entry) => <EntryBlock entry={entry()} />}</Each>
            <If when={busy()}>
              <View class="bg-transcript-prompt px-3 py-2" accessibilityLabel="用户消息">
                <Text class="text-card-foreground">{pendingPrompt()}</Text>
              </View>
              <If when={!!streamingReasoning() || streamingTools().length > 0}>
                <View class="px-3 gap-1">
                  <If when={streamingReasoning()}>
                    {(text) => <Thinking text={text()} />}
                  </If>
                  <ToolCalls tools={streamingTools()} />
                </View>
              </If>
            </If>
          </View>
        </Scroll>

        <If when={approval() !== undefined}>
          <View class="shrink-0 bg-card border-l border-warning px-3 py-2">
            <Text class="font-bold text-warning">需要批准 · {approval()?.tool}</Text>
            <Text class="text-card-foreground">{approval()?.summary}</Text>
            <Text class="text-muted-foreground">Y 批准一次   N 拒绝</Text>
          </View>
        </If>
        <If when={busy() && !approval() && (!streamingReasoning() || status().kind === "stopping")}>
          <Text class="px-2 text-muted-foreground">{status().kind === "stopping" ? "正在中断…" : "Yoke 正在处理…"}</Text>
        </If>
        <If when={notice() !== undefined}>
          <Text class={`px-2 ${noticeColor()}`}>{notice()?.message}</Text>
        </If>

        <If when={picker()?.kind === "permissions"}>
          <View class="shrink-0 bg-card border-l border-primary px-3 py-2">
            <Text class="font-bold text-card-foreground">工具权限</Text>
            <Each of={modes}>
              {(mode, index) => (
                <View class={index() === active() ? "bg-muted" : ""}>
                  <Text class={index() === active() ? "font-bold text-primary" : "text-card-foreground"}>
                    {`${index() === active() ? "›" : " "} ${mode().label}${mode() === permission() ? "  当前" : ""}`}
                  </Text>
                </View>
              )}
            </Each>
            <Text class="text-muted-foreground">{modes[active()]?.detail}</Text>
          </View>
        </If>
        <If when={modelPicker() !== undefined}>
          <View class="shrink-0 bg-card border-l border-primary px-3 py-2">
            <Text class="font-bold text-card-foreground">选择模型</Text>
            <Each of={modelChoices().slice(firstVisible(), firstVisible() + 4)} key={(choice) => choice.key}>
              {(choice, index) => (
                <View class={firstVisible() + index() === active() ? "bg-muted" : ""}>
                  <Text class={firstVisible() + index() === active() ? "truncate font-bold text-primary" : "truncate text-card-foreground"}>
                    {`${firstVisible() + index() === active() ? "›" : " "} ${choice().label}${choice().current ? "  当前" : ""}`}
                  </Text>
                </View>
              )}
            </Each>
            <If when={modelDiscoveryMessage()}>
              <Text class={`truncate ${modelPicker()?.discovery.kind === "warning" ? "text-warning" : "text-muted-foreground"}`}>
                {modelDiscoveryMessage()}
              </Text>
            </If>
          </View>
        </If>
        <If when={picker()?.kind === "loading-session"}>
          <Text class="px-2 text-muted-foreground">{sessionLoadingMessage()}</Text>
        </If>
        <If when={picker()?.kind === "resume"}>
          <View class="shrink-0 bg-card border-l border-primary px-3 py-2">
            <Text class="font-bold text-card-foreground">恢复会话</Text>
            <If when={sessions().length === 0}>
              <Text class="text-muted-foreground">当前目录没有可恢复的会话。</Text>
            </If>
            <Each of={sessions().slice(firstVisible(), firstVisible() + 4)} key={(session) => session.id}>
              {(session, index) => (
                <View class={firstVisible() + index() === active() ? "bg-muted" : ""}>
                  <Text class={firstVisible() + index() === active() ? "truncate font-bold text-primary" : "truncate text-card-foreground"}>
                    {`${firstVisible() + index() === active() ? "›" : " "} ${session().title}`}
                  </Text>
                </View>
              )}
            </Each>
            <If when={selectedSession() !== undefined}>
              <Text class="truncate text-muted-foreground">{selectedSession()?.id}</Text>
            </If>
          </View>
        </If>
        <If when={menuOpen()}>
          <View class="shrink-0 bg-card border-l border-primary px-3">
            <Each of={visibleChoices()} key={(choice) => choice.value}>
              {(choice, index) => (
                <View class={firstVisible() + index() === active() ? "flex-row gap-3 bg-muted" : "flex-row gap-3"}>
                  <Text class={firstVisible() + index() === active() ? "font-bold text-primary" : "text-card-foreground"}>
                    {`${firstVisible() + index() === active() ? "›" : " "} ${choice().value.trimEnd()}`}
                  </Text>
                  <Text class="min-w-0 flex-1 truncate text-muted-foreground">{choice().description}</Text>
                </View>
              )}
            </Each>
          </View>
        </If>

        <Composer
          value={draft()}
          locked={locked()}
          onEdit={edit}
          onSubmit={send}
          inputRef={(input) => { composer = input; }}
        />
        <View class="flex-row flex-wrap shrink-0 justify-between gap-x-4 px-2">
          <Text class="font-bold text-primary"><Text class="font-normal text-muted-foreground">权限{" "}</Text>{permission().label}</Text>
          <Text class="text-muted-foreground">{shortcuts()}</Text>
        </View>
      </View>
    </View>
  );
}

setTheme(theme);
mount(Chat);
