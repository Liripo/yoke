import { batch, computed, effect, host, keymap, mount, nativeComponent, Scroll, setTheme, signal, Text, View, windowSize } from "nsh";
import type { InputRef, ScrollRef, ViewRef } from "nsh";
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
  | {
    kind: "message";
    prompt: string;
    reply: TurnResult["reply"];
    reasoning?: string;
    tools: ToolActivity[];
    context?: TurnResult["context"];
    usage?: TurnUsage;
  };
type TurnResult = Awaited<ReturnType<Conversation["send"]>>;
type TurnUsage = NonNullable<TurnResult["usage"]>;
type ToolActivity = TurnResult["tools"][number];
type Approval = Parameters<Parameters<Conversation["send"]>[3]>[0];
type SavedSessions = Awaited<ReturnType<Conversation["listSessions"]>>;
type TerminalPermissions = ReturnType<Conversation["terminalPermissions"]>;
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
  | { kind: "folder"; path: string; restricted: boolean }
  | { kind: "effort" }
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
  { value: "ask", label: "Ask for approval", shortLabel: "询问", detail: "在工作区内读写和运行普通命令。工作区外写入、额外访问和危险命令由你批准。" },
  { value: "approve-for-me", label: "Approve for me", shortLabel: "代批", detail: "使用工作区沙箱，由模型审核需要审批的操作。" },
  { value: "full-access", label: "Full Access", shortLabel: "全权限", detail: "以 Yoke 进程权限访问文件和网络。" },
  { value: "read-only", label: "Read Only", shortLabel: "只读", detail: "在只读沙箱内操作。写入和额外访问由你批准。" },
] as const;
type Mode = (typeof modes)[number];
const workspaceMode = { value: "workspace", label: "Workspace", shortLabel: "工作区" } as const;
const untrustedMode = { value: "untrusted", label: "Workspace · 不受信任", shortLabel: "不受信任" } as const;
type ActivePermission = Mode | typeof workspaceMode | typeof untrustedMode;

function activePermission(value: string): ActivePermission {
  if (value === workspaceMode.value) return workspaceMode;
  if (value === untrustedMode.value) return untrustedMode;
  return modes.find((mode) => mode.value === value) ?? modes[3];
}

const approvalDecisions = [
  { value: "once", key: "y", label: "批准一次" },
  { value: "prefix", key: "a", label: "以后允许" },
  { value: "deny", key: "n", label: "不同意" },
] as const;
type ApprovalChoice = (typeof approvalDecisions)[number];

const defaultEffort = { value: "medium", label: "中" } as const;
const effortLevels = [
  { value: "low", label: "低" },
  defaultEffort,
  { value: "high", label: "高" },
] as const;
type Effort = (typeof effortLevels)[number];
const effortLabels = new Map<string, string>([
  ...effortLevels.map(({ value, label }) => [value, label] as const),
  ["none", "关闭"],
  ["minimal", "极低"],
  ["xhigh", "超高"],
  ["max", "最高"],
]);

const tokenUsageFields = [
  ["inputTokens", "输入"],
  ["outputTokens", "输出"],
  ["cachedInputTokens", "缓存输入"],
  ["reasoningTokens", "思考输出"],
] as const;

function compactTokens(tokens: number) {
  if (tokens < 1000) return String(tokens);
  const [scale, suffix] = tokens >= 1_000_000 ? [1_000_000, "M"] as const : [1000, "k"] as const;
  return `${(Math.floor(tokens / (scale / 10)) / 10).toFixed(1).replace(/\.0$/, "")}${suffix}`;
}

const commands = [
  { name: "/help", args: "", description: "查看命令" },
  { name: "/status", args: "", description: "查看会话状态和 token 用量" },
  { name: "/new", args: "", description: "新建会话" },
  { name: "/resume", args: "[ID]", description: "恢复会话" },
  { name: "/skills", args: "[名称] [任务]", description: "查看或使用技能" },
  { name: "/models", args: "[ID]", description: "查看或切换模型" },
  { name: "/effort", args: "[档位]", description: "选择思考深度" },
  { name: "/permissions", args: "[模式]", description: "选择工具权限" },
];
const help = commands.map(({ name, args, description }) => [name, args, description].filter(Boolean).join("  ")).join("\n");

const terminalColumnWidth = 8;
const terminalRowHeight = 16;
const shortTerminal = () => windowSize().height <= 15 * terminalRowHeight;
const narrowTerminal = () => windowSize().width < 60 * terminalColumnWidth;
const ComposerBackground = nativeComponent<{ hasSelection: boolean }>("yoke.composer-background", { props: ["hasSelection"] });

function SessionHeader(props: { directory: string }) {
  return (
    <View class="flex-row shrink-0 gap-x-4 px-2 py-2">
      <If when={!shortTerminal()}>
        <View class="w-10 shrink-0">
          <Text class="text-foreground">{"▀▄ "}<Text class="text-primary">▄▀</Text></Text>
          <Text class="text-foreground">{"  █"}</Text>
        </View>
      </If>
      <View class="min-w-0 flex-1">
        <Text class="font-bold text-foreground">Yoke</Text>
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
        {host.params.composerBackground === true && (
          <ComposerBackground class="absolute inset-0" style={{ pointerEvents: "none" }} hasSelection={hasSelection()} />
        )}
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
        <ToolCalls tools={props.entry.kind === "message" ? props.entry.tools : []} interrupted={props.entry.reply == null} />
        <If when={props.entry.reply} else={<Text class="text-muted-foreground">已中断</Text>}>
          {(reply) => (
            <>
              <Text class="font-bold text-primary">Yoke</Text>
              <TextView
                markdown={reply()}
                classes={{ code: "text-transcript-code", codeBlock: "bg-card" }}
                styles={{ code: { backgroundColor: "transparent" } }}
              />
            </>
          )}
        </If>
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

function ToolCalls(props: { tools: ToolActivity[]; interrupted?: boolean }) {
  return (
    <Each of={props.tools} key={(tool) => tool.index}>
      {(tool) => (
        <Text class={tool().success === false ? "text-destructive" : "text-muted-foreground"}>
          • {tool().success == null ? (props.interrupted ? "已中断" : "调用中") : tool().success ? "已完成" : "失败"} · {tool().name}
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
  const status = signal<Status>({ kind: "ready" });
  let promptHistory: string[] = [];
  try {
    promptHistory = Conversation.promptHistory();
  } catch (error: unknown) {
    const message = error instanceof Error ? error.message : String(error);
    status.set({ kind: "notice", tone: "warning", message });
  }
  let submitted = [...promptHistory];
  const historyIndex = signal<number | undefined>(undefined);
  const history = signal<Entry[]>([]);
  const sessionUsage = computed(() => {
    const totals: TurnUsage = {};
    let partial = false;
    let context: TurnResult["context"];
    for (const entry of history()) {
      if (entry.kind !== "message" || entry.reply == null) continue;
      const { usage } = entry;
      context = entry.context;
      if (usage?.inputTokens == null || usage.outputTokens == null) partial = true;
      for (const [key] of tokenUsageFields) {
        const count = usage?.[key];
        if (count != null) totals[key] = (totals[key] ?? 0) + count;
      }
    }
    const { inputTokens, outputTokens } = totals;
    const tokens = inputTokens == null && outputTokens == null ? undefined : (inputTokens ?? 0) + (outputTokens ?? 0);
    return { totals, tokens, partial, context };
  });
  const footerUsage = () => {
    const { tokens, partial } = sessionUsage();
    if (tokens === undefined) return "";
    return `${narrowTerminal() ? "" : "会话 "}${partial ? "≥" : ""}${compactTokens(tokens)} token`;
  };
  const model = signal<ModelOption | undefined>(undefined);
  const configuredModel = signal(Conversation.configuredModel());
  const effort = signal<Effort>(defaultEffort);
  const reportedEffort = signal<string | undefined>(undefined);
  const reportedEffortLabel = () => effortLabels.get(reportedEffort() ?? "");
  const modelId = () => model()?.model || configuredModel();
  const currentModel = () => {
    const selected = model();
    return selected ? modelLabel(selected) : configuredModel() || "模型未就绪";
  };
  function readTerminalPermissions(): TerminalPermissions {
    try {
      return conversation.terminalPermissions();
    } catch (error: unknown) {
      const message = error instanceof Error ? error.message : String(error);
      status.set({ kind: "notice", tone: "error", message });
      return { mode: "read-only" };
    }
  }
  const initialPermissions = readTerminalPermissions();
  const permission = signal<ActivePermission>(activePermission(initialPermissions.mode));
  const approvals = signal<Approval[]>([]);
  const approvalDismissed = signal(false);
  const approval = () => approvals()[0];
  const approvalMenuOpen = () => approval() !== undefined && !approvalDismissed();
  const approvalOptions = computed(() => {
    const request = approval();
    return request ? approvalDecisions.filter(({ value }) => value !== "prefix" || request.reuseLabel !== undefined) : [];
  });
  const picker = signal<Picker | undefined>(initialPermissions.reviewFolder ? {
    kind: "folder",
    path: initialPermissions.reviewFolder,
    restricted: initialPermissions.mode === "untrusted",
  } : undefined);
  const folderPicker = () => {
    const current = picker();
    return current?.kind === "folder" ? current : undefined;
  };
  const active = signal(0);
  let composer: InputRef | undefined;
  let transcript: ScrollRef | undefined;
  let footer: ViewRef | undefined;

  const busy = () => status().kind === "sending" || status().kind === "stopping";
  const locked = () => busy() || picker() !== undefined;
  host.on("yoke.composer-input", (text) => {
    if (!composer || locked() || typeof text !== "string") return;
    transcript?.clearSelection();
    footer?.clearSelection();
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
    const match = /^(\/permissions|\/effort|\/skills)\s+(\S*)$/.exec(value);
    if (!match) return [];
    const prefix = match[2];
    if (match[1] === "/permissions") {
      return modes.filter((mode) => mode.value.startsWith(prefix)).map((mode) => ({
        value: `/permissions ${mode.value}`,
        description: mode.label,
      }));
    }
    if (match[1] === "/effort") {
      return effortLevels.filter((level) => level.value.startsWith(prefix)).map((level) => ({
        value: `/effort ${level.value}`,
        description: level.label,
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
    const text = next ?? "";
    batch(() => {
      historyIndex.set(next === undefined ? undefined : nextIndex);
      draft.set(text);
    });
    composer?.setSelection(text.length);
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

  function chooseFolder(path: string, restricted: boolean) {
    if (active() === 1) {
      Conversation.requestTerminalExit();
      return;
    }
    try {
      if (!restricted) conversation.trustTerminalProject(path);
      status.set({ kind: "ready" });
      const access = restricted ? undefined : readTerminalPermissions();
      batch(() => {
        if (access) permission.set(activePermission(access.mode));
        if (access?.reviewFolder) {
          active.set(0);
          picker.set({
            kind: "folder",
            path: access.reviewFolder,
            restricted: access.mode === "untrusted",
          });
        } else closePicker();
      });
    } catch (error: unknown) {
      const message = error instanceof Error ? error.message : String(error);
      status.set({ kind: "notice", tone: "error", message });
    }
  }

  function setEffort(level: Effort) {
    effort.set(level);
    reportedEffort.set(undefined);
  }

  function chooseEffort() {
    const level = effortLevels[active()];
    if (level) {
      batch(() => {
        setEffort(level);
        addEntry({ kind: "command", prompt: "/effort", reply: `思考深度：${level.label}` });
        closePicker();
      });
    }
  }

  function selectModel(option: ModelOption | undefined) {
    const previous = model();
    batch(() => {
      model.set(option);
      if (previous?.model !== option?.model || previous?.provider !== option?.provider) setEffort(defaultEffort);
    });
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
    selectModel(selected.kind === "model" ? { ...selected.option, provider: selected.option.provider ?? "" } : undefined);
    addEntry({ kind: "command", prompt: "/models", reply: `模型：${currentModel()}` });
    closePicker();
  }

  function completeChoice() {
    const choice = selectedChoice();
    if (choice) edit(choice.value);
  }

  function chooseApproval(decision: ApprovalChoice | undefined) {
    const request = approval();
    if (request && decision && conversation.resolveApproval(request.id, decision.value !== "deny", decision.value === "prefix")) {
      batch(() => {
        approvals.update((requests) => requests.filter(({ id }) => id !== request.id));
        active.set(0);
      });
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

  function escapeDuringTurn() {
    if (approvalMenuOpen()) {
      approvalDismissed.set(true);
    } else {
      interrupt();
    }
  }

  effect(() => {
    const current = picker();
    if (busy()) {
      const options = approvalMenuOpen() ? approvalOptions() : [];
      keymap.bind(options.length ? {
        ...Object.fromEntries(options.flatMap((choice) => {
          const choose = () => chooseApproval(choice);
          return [[choice.key, choose], [`shift+${choice.key}`, choose]];
        })),
        enter: () => chooseApproval(options[active()]),
        up: () => move(-1, options.length),
        down: () => move(1, options.length),
        escape: escapeDuringTurn,
      } : {
        ...(approval() ? { enter: () => approvalDismissed.set(false) } : {}),
        escape: escapeDuringTurn,
      }, { when: "always", overFocused: true });
    } else if (current?.kind === "folder") {
      keymap.bind({
        enter: () => chooseFolder(current.path, current.restricted),
        up: () => move(-1, 2),
        down: () => move(1, 2),
        escape: () => Conversation.requestTerminalExit(),
      }, { when: "always", overFocused: true });
    } else if (current?.kind === "permissions" || current?.kind === "effort" || current?.kind === "resume" || current?.kind === "models") {
      const count = current.kind === "permissions" ? modes.length
        : current.kind === "effort" ? effortLevels.length
        : current.kind === "models" ? modelChoices().length
        : current.sessions.length;
      keymap.bind({
        enter: () => {
          if (current.kind === "permissions") chooseMode();
          else if (current.kind === "effort") chooseEffort();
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
        const sessionPrompts = messages.map(({ prompt }) => prompt);
        const inSession = new Set(sessionPrompts);
        submitted = [...promptHistory.filter((prompt) => !inSession.has(prompt)), ...sessionPrompts];
        historyIndex.set(undefined);
        history.set(messages.map(({ prompt, reply, reasoning, tools, context, usage }) => ({
          kind: "message", prompt, reply, reasoning: reasoning ?? undefined, tools, context, usage: usage ?? undefined,
        })));
        model.set(undefined);
        configuredModel.set(Conversation.configuredModel());
        setEffort(defaultEffort);
        permission.set(activePermission(readTerminalPermissions().mode));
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

  function statusSummary() {
    const label = reportedEffortLabel();
    const { totals, tokens, partial, context } = sessionUsage();
    const lines = [
      `模型：${currentModel()}`,
      `权限：${permission().label}`,
      `思考深度：${label ?? effort().label}`,
    ];
    if (label && label !== effort().label) lines.push(`思考设置：${effort().label}`);
    lines.push(`会话用量：${tokens === undefined ? "暂无数据" : `${partial ? "≥" : ""}${tokens.toLocaleString()} token`}`);
    for (const [key, name] of tokenUsageFields) {
      const count = totals[key];
      if (count != null) lines.push(`${name} ${count.toLocaleString()} token`);
    }
    if (context) {
      const capacity = context.windowTokens == null ? "" : ` / ${context.windowTokens.toLocaleString()}`;
      lines.push(`最近一轮上下文：${context.usedTokens.toLocaleString()}${capacity} token`);
    }
    return lines.join("\n");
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
        return args.length ? "用法：/status" : statusSummary();
      case "/effort":
      case "/reasoning": {
        if (!args.length) {
          active.set(effortLevels.indexOf(effort()));
          picker.set({ kind: "effort" });
          return;
        }
        const level = effortLevels.find(({ value }) => value === args[0]);
        if (args.length !== 1 || !level) return "用法：/effort [low|medium|high]";
        setEffort(level);
        return `思考深度：${level.label}`;
      }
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
          selectModel({ model: args[0], provider: model()?.provider });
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
          active.set(Math.max(0, modes.findIndex((mode) => mode.value === permission().value)));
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
    let historyWarning: string | undefined;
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

      try {
        promptHistory = Conversation.rememberPrompt(prompt);
      } catch (error: unknown) {
        if (promptHistory[promptHistory.length - 1] !== prompt) promptHistory.push(prompt);
        historyWarning = error instanceof Error ? error.message : String(error);
      }
      batch(() => {
        edit("");
        streamingReasoning.set("");
        streamingTools.set([]);
        status.set({ kind: "sending", prompt });
      });
      const task = skill ? skill[2] || `使用 ${skill[1]} 技能。` : prompt;
      const selected = model();
      const { reply, reasoning, reportedEffort: actualEffort, tools, warning, context, usage } = await conversation.send(task, selected?.model ?? "", permission().value, (request: Approval) => {
        if (status().kind === "sending") {
          batch(() => {
            if (!approval()) {
              active.set(0);
              approvalDismissed.set(false);
            }
            approvals.update((requests) => [...requests, request]);
          });
        }
      }, skill?.[1], prompt, selected?.provider ?? undefined, effort().value, undefined, (text) => {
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
        addEntry({ kind: "message", prompt, reply, reasoning: reasoning ?? undefined, tools, context, usage: usage ?? undefined });
        if (reply == null) {
          edit(prompt);
          historyIndex.set(submitted.length - 1);
        } else {
          reportedEffort.set(actualEffort ?? undefined);
        }
        const message = [warning, historyWarning].filter(Boolean).join(" · ");
        status.set(message ? { kind: "notice", tone: "warning", message } : { kind: "ready" });
      });
    } catch (error: unknown) {
      batch(() => {
        approvals.set([]);
        streamingReasoning.set("");
        streamingTools.set([]);
        draft.set(prompt);
        const message = error instanceof Error ? error.message : String(error);
        status.set({ kind: "notice", tone: "error", message: ["发送失败", message, historyWarning].filter(Boolean).join(" · ") });
      });
    } finally {
      composer?.focus();
    }
  }

  return (
    <View class="flex-1 bg-background px-2">
      <View class="w-full max-w-[880px] mx-auto flex-1">
        <SessionHeader directory={directory} />

        <Scroll ref={transcript} class="min-h-0 flex-1">
          <View selectable class="gap-4 py-4" onLayout={() => transcript?.scrollToEnd({ animated: false })}>
            <If when={history().length === 0 && !busy() && !folderPicker() && !shortTerminal()}>
              <Text class="px-2 text-muted-foreground">
                {configuredModel() || model() ? "试试：梳理这个项目。输入 / 查看命令。" : "先在 ~/.yoke/config.toml 配置模型服务。"}
              </Text>
            </If>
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

        <If when={folderPicker()}>
          {(folder) => (
            <View class="shrink-0 bg-card border-l border-primary px-3 py-2">
              <Text class="font-bold text-card-foreground">目录访问</Text>
              <Text class="truncate text-muted-foreground">{folder().path}</Text>
              <Text class="text-muted-foreground">
                {folder().restricted ? "此目录已标记为不受信任。运行 shell 命令前会请求批准。" : "信任后，Yoke 可以在工作区内读写和运行普通命令。此选择会保存。"}
              </Text>
              <Each of={[folder().restricted ? "以受限设置打开" : "信任并继续", "退出"]}>
                {(choice, index) => (
                  <Text class={index() === active() ? "bg-muted font-bold text-primary" : "text-card-foreground"}>
                    {index() === active() ? `› ${choice()}` : `  ${choice()}`}
                  </Text>
                )}
              </Each>
            </View>
          )}
        </If>
        <If when={approvalMenuOpen()}>
          <View class="shrink-0 border-t border-warning px-3 py-1" onLayout={() => transcript?.scrollToEnd({ animated: false })}>
            <Text class="font-bold text-warning">需要批准 · {approval()?.tool}</Text>
            <Text class="text-card-foreground">{approval()?.summary}</Text>
            <Each of={approvalOptions()} key={(decision) => decision.value}>
              {(decision, index) => (
                <Text class={index() === active() ? "bg-muted font-bold text-warning" : "text-foreground"}>
                  {`${index() === active() ? "›" : " "} [${decision().key.toUpperCase()}] ${decision().value === "prefix" ? approval()?.reuseLabel : decision().label}`}
                </Text>
              )}
            </Each>
          </View>
        </If>
        <If when={approval() && approvalDismissed()}>
          <Text class="px-2 text-warning">审批待确认 · Enter 返回 · Esc 中断</Text>
        </If>
        <If when={busy() && !approval()}>
          <Text class="px-2 text-muted-foreground">
            {status().kind === "stopping" ? "正在中断…" : streamingReasoning() ? "Esc 中断" : "Yoke 正在处理… · Esc 中断"}
          </Text>
        </If>
        <If when={notice() !== undefined}>
          <Text class={`px-2 ${noticeColor()}`}>{notice()?.message}</Text>
        </If>

        <If when={picker()?.kind === "effort"}>
          <View class="shrink-0 bg-card border-l border-primary px-3 py-2">
            <Text class="font-bold text-card-foreground">选择思考深度</Text>
            <Each of={effortLevels}>
              {(level, index) => (
                <View class={index() === active() ? "bg-muted" : ""}>
                  <Text class={index() === active() ? "font-bold text-primary" : "text-card-foreground"}>
                    {`${index() === active() ? "›" : " "} ${level().label}${level() === effort() ? "  当前" : ""}`}
                  </Text>
                </View>
              )}
            </Each>
          </View>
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
        <View selectable ref={(view) => { footer = view; }} class="shrink-0 flex-row gap-x-2 px-2">
          <View class="min-w-0 flex-1 flex-row">
            <Text class="min-w-0 shrink truncate text-primary">{modelId() || "模型未就绪"}</Text>
            <If when={modelId()}>
              <Text class="shrink-0 text-muted-foreground">{` · ${effort().value}`}</Text>
            </If>
          </View>
          <Text class="shrink-0 text-foreground">{narrowTerminal() ? permission().shortLabel : permission().label}</Text>
          <If when={footerUsage()}>
            {(usage) => <Text class="shrink-0 text-muted-foreground">{usage()}</Text>}
          </If>
        </View>
      </View>
    </View>
  );
}

setTheme(theme);
mount(Chat);
