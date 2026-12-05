import { batch, cleanup, Clipboard, computed, effect, host, keymap, mount, Scroll, setTheme, signal, Text, View, windowSize } from "nsh";
import type { GestureResponderEvent, Point, ScrollEvent, ScrollRef, ViewRef } from "nsh";
import { Button, Command, Dialog, Editor, Input, TextView } from "nsh/base";
import type { CommandItem, CommandRef, EditorPosition, EditorRef } from "nsh/base";
import { Conversation, reportProgramStatus } from "yoke/native";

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
      "picker-search": "#FFFFFF1F",
      "composer-prompt": "#F2D083",
      "transcript-prompt": "#5A5F69",
      "transcript-code": "#ABCEF8",
      border: "#655A50",
      input: "#655A50",
      ring: "#E8A989",
      destructive: "#F5A29B",
      success: "#8CDC9A",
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
      "picker-search": "#0000000A",
      "composer-prompt": "#8D5900",
      "transcript-prompt": "#EEE9DF",
      "transcript-code": "#305E94",
      border: "#AD9D88",
      input: "#AD9D88",
      ring: "#874411",
      destructive: "#9C302D",
      success: "#286B3A",
      warning: "#754711",
    },
  },
};

type Status =
  | { kind: "ready" }
  | { kind: "sending" | "stopping"; prompt: string; permission: ActivePermission }
  | { kind: "notice"; tone: "neutral" | "warning" | "error"; message: string };
type TurnResult = Awaited<ReturnType<Conversation["send"]>>;
type Attachment = Awaited<ReturnType<Conversation["selectAttachmentFiles"]>>[number];


type TraceItem = TurnResult["trace"][number];
type TraceTool = NonNullable<TraceItem["tool"]>;
type Entry =
  | { kind: "command"; prompt: string; reply: string }
  | {
    kind: "message";
    prompt: string;
    reply: TurnResult["reply"];
    reasoning?: string;
    tools: TurnResult["tools"];
    trace: TraceItem[];
    pending?: boolean;
    context?: TurnResult["context"];
    usage?: TurnResult["usage"];
  };

type TurnUsage = NonNullable<TurnResult["usage"]>;
type Approval = Parameters<Parameters<Conversation["send"]>[3]>[0];
type SavedSessions = Awaited<ReturnType<Conversation["listSessions"]>>;
type TerminalPermissions = ReturnType<Conversation["terminalPermissions"]>;
type ModelCatalog = ReturnType<typeof Conversation.modelCatalog>;
type ModelOption = ModelCatalog["models"][number];
type Skills = ReturnType<Conversation["listSkills"]>;
type ModelPicker = {
  kind: "models";
  catalog: ModelCatalog;
  discovered: ModelOption[];
  pending: number;
  warnings: string[];
};
type PickerItem = CommandItem & { detail?: string; badge?: string };
type ModelChoice = PickerItem & { option?: ModelOption };
type Picker =
  | { kind: "permissions" }
  | { kind: "folder"; path: string; restricted: boolean }
  | { kind: "effort" }
  | { kind: "skills" }
  | { kind: "manage-skills"; skills: Skills }
  | { kind: "loading-session"; action: "new" | "list" | "open" }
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

const skillActions = [
  { label: "列出技能", detail: "输入 $ 可直接打开" },
  { label: "启用或禁用技能", detail: "" },
];

const tokenUsageFields = [
  ["inputTokens", "输入"],
  ["outputTokens", "输出"],
  ["cachedInputTokens", "缓存输入"],
  ["reasoningTokens", "思考输出"],
] as const;

function compactTokens(count: number) {
  if (count < 1_000) return String(count);
  const [unit, suffix]: [number, string] = count >= 1_000_000_000 ? [1_000_000_000, "B"]
    : count >= 1_000_000 ? [1_000_000, "M"] : [1_000, "K"];
  const precision = count < unit * 10 ? 100 : 10;
  return `${Math.floor(count / (unit / precision)) / precision}${suffix}`;
}

const commands = [
  { name: "/help", args: "", description: "查看命令" },
  { name: "/status", args: "", description: "查看会话状态和 token 用量" },
  { name: "/compact", args: "", description: "压缩旧消息的模型上下文" },
  { name: "/new", args: "", description: "新建会话" },
  { name: "/resume", args: "[ID]", description: "恢复会话" },
  { name: "/skills", args: "", description: "选择或管理技能" },
  { name: "/models", args: "[ID]", description: "查看或切换模型" },
  { name: "/effort", args: "[档位]", description: "选择思考深度" },
  { name: "/permissions", args: "[模式]", description: "选择工具权限" },
];
const help = [
  ...commands.map(({ name, args, description }) => [name, args, description].filter(Boolean).join("  ")),
  "",
  "图片：Ctrl+V 粘贴，Alt+V 直接读取本机剪贴板；也可粘贴图片文件路径。",
  "空输入框按 Backspace 移除最后一张图片。",
].join("\n");

const terminalColumnWidth = 8;
const terminalRowHeight = 16;
const pickerDialogClass = "m-auto w-[768px] max-w-[92%] bg-card px-3 py-2";
const pickerListHeight = () => Math.max(terminalRowHeight, windowSize().height - 8 * terminalRowHeight);
const skillListRows = () => Math.min(12, Math.floor(pickerListHeight() / terminalRowHeight));

function SearchPickerDialog(props: {
  items: PickerItem[];
  title: string;
  placeholder: string;
  empty: string;
  action: string;
  loading: boolean;
  message: string;
  showSelectedId?: boolean;
  onSelect: (event: { id: string }) => void;
  onClose: () => void;
}) {
  const query = signal("");
  const highlighted = signal<string | null>(null);
  const inlineId = () => props.showSelectedId && windowSize().width >= 100 * terminalColumnWidth;
  const listHeight = () => {
    const reservedRows = props.showSelectedId && !inlineId() ? 3 : 2;
    return Math.max(terminalRowHeight, pickerListHeight() - reservedRows * terminalRowHeight);
  };
  const matches = computed(() => {
    const words = query().trim().toLowerCase().split(/\s+/).filter(Boolean);
    return props.items.filter((item) => {
      const label = [item.label, ...(item.keywords ?? [])].join(" ").toLowerCase();
      return words.every((word) => label.includes(word));
    });
  });
  const itemById = computed(() => new Map(props.items.map((item) => [item.id, item])));
  const hasBadges = computed(() => props.items.some(({ badge }) => Boolean(badge)));
  const selected = () => matches().find(({ id }) => id === highlighted()) ?? matches()[0];
  const showId = () => props.showSelectedId && selected() !== undefined;
  const footerHint = () => {
    if (!props.items.length) return "Esc 关闭";
    const paging = narrowTerminal() ? "" : inlineId() ? " · PgUp/PgDn" : " · PgUp/PgDn 翻页";
    return `↑↓ 选择${paging} · Enter ${props.action} · Esc 返回`;
  };
  let command: CommandRef | undefined;
  let search: EditorRef | undefined;

  function move(direction: -1 | 1, page = false) {
    const items = matches();
    if (!items.length) return;
    const current = Math.max(0, items.findIndex(({ id }) => id === highlighted()));
    const rows = Math.floor(listHeight() / terminalRowHeight);
    const next = page
      ? Math.max(0, Math.min(items.length - 1, current + direction * rows))
      : (current + direction + items.length) % items.length;
    command?.highlight(items[next].id);
  }

  keymap.bind({
    up: () => move(-1),
    down: () => move(1),
    pageup: () => move(-1, true),
    pagedown: () => move(1, true),
  }, { when: "always", overFocused: true, repeat: true });
  keymap.bind({
    enter: () => {
      const item = selected();
      if (item) props.onSelect({ id: item.id });
    },
    escape: () => {
      if (query()) {
        query.set("");
        search?.setValue("");
      } else {
        props.onClose();
      }
    },
  }, { when: "always", overFocused: true });

  return (
    <Dialog accessibilityLabel={props.title} animation="none" class={pickerDialogClass} onOpenChange={({ open }) => {
      if (!open) props.onClose();
    }}>
      <Text class="mb-4 px-2 font-bold text-card-foreground">{props.title}</Text>
      <If when={props.items.length > 0}>
        <View class="mb-4 bg-picker-search px-2" onStartShouldSetResponder={() => true} onResponderGrant={(event) => {
          const editor = search;
          if (editor) {
            editor.focus();
            void composerPositionAt(editor, { x: event.pageX, y: event.pageY }).then((position) => {
              if (search === editor) editor.setSelections([{ anchor: position, head: position }]);
            });
          }
          return true;
        }}>
          <Editor
            autoFocus
            ref={(ref) => { search = ref; }}
            accessibilityLabel={props.placeholder}
            placeholder={props.placeholder}
            onChange={({ value }) => query.set(value)}
            minRows={1}
            maxRows={1}
            lineNumbers={false}
            folding={false}
            activeLine={false}
            autoClose={false}
            highlighting={false}
            classes={{ content: "pointer-events-none" }}
          />
        </View>
      </If>
      <Command
        ref={(ref) => { command = ref; }}
        accessibilityLabel={props.title}
        searchable={false}
        filterable={false}
        query={query()}
        listStyle={{ maxHeight: listHeight() }}
        items={matches()}
        loading={props.loading}
        onSelect={props.onSelect}
        onHighlightChange={({ highlighted: id }) => highlighted.set(id)}
        empty={<Text class="px-2 text-muted-foreground">{props.empty}</Text>}
        renderItem={(item) => (
          <View class="flex-row gap-x-2 px-2">
            <Text class="min-w-0 grow truncate text-card-foreground">{item.label}</Text>
            <Text class="max-w-[33%] shrink-0 truncate text-muted-foreground">{itemById().get(item.id)?.detail ?? ""}</Text>
            <If when={hasBadges()}>
              <Text class={`w-10 shrink-0 ${item.checked ? "text-primary" : "text-muted-foreground"}`}>
                {itemById().get(item.id)?.badge ?? ""}
              </Text>
            </If>
          </View>
        )}
      />
      <If when={props.message}>
        <Text class={`truncate px-2 ${props.loading ? "text-muted-foreground" : "text-warning"}`}>{props.message}</Text>
      </If>
      <View class={showId() && inlineId() ? "flex-row gap-x-2 px-2" : "px-2"}>
        <Text class="min-w-0 grow truncate text-muted-foreground">{footerHint()}</Text>
        <If when={showId()}>
          <Text class="shrink-0 truncate text-muted-foreground">{`ID ${selected()?.id ?? ""}`}</Text>
        </If>
      </View>
    </Dialog>
  );
}
const shortTerminal = () => windowSize().height <= 15 * terminalRowHeight;
const narrowTerminal = () => windowSize().width < 60 * terminalColumnWidth;

function sessionActivity(timestamp: number | null | undefined, today: Date, yesterday: Date) {
  if (timestamp == null) return undefined;
  const date = new Date(timestamp);
  const pair = (value: number) => String(value).padStart(2, "0");
  const time = `${pair(date.getHours())}:${pair(date.getMinutes())}`;
  if (date.toDateString() === today.toDateString()) return `今天 ${time}`;
  if (date.toDateString() === yesterday.toDateString()) return `昨天 ${time}`;
  const day = `${pair(date.getMonth() + 1)}-${pair(date.getDate())}`;
  return date.getFullYear() === today.getFullYear() ? `${day} ${time}` : `${date.getFullYear()}-${day}`;
}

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

async function composerPositionAt(editor: EditorRef, point: Point): Promise<EditorPosition> {
  const { start, end } = await editor.visibleRange();
  let [left, right] = await Promise.all([
    editor.positionToOffset(start),
    editor.positionToOffset(end),
  ]);
  let position = start;
  while (left <= right) {
    const middle = Math.floor((left + right) / 2);
    const candidate = await editor.offsetToPosition(middle);
    const [caret] = await editor.rangeBounds({ start: candidate, end: candidate });
    if (!caret) break;
    const { origin, size } = caret.pageBounds;
    if (point.y >= origin.y + size.height || (point.y >= origin.y && point.x >= origin.x)) {
      position = candidate;
      left = middle + 1;
    } else {
      right = middle - 1;
    }
  }
  return position;
}

type ComposerDrag = {
  editor: EditorRef;
  value: string;
  anchor: Promise<EditorPosition>;
  start: { point: Point; position: Promise<EditorPosition> };
  point: Point;
  clicks: number;
  ended: boolean;
  updating: boolean;
};

function Composer(props: {
  value: string;
  locked: boolean;
  showJumpToLatest: boolean;
  onJumpToLatest: () => void;
  onEdit: (value: string) => void;
  onCaret: (position: number | undefined) => void;
  onFocusChange: (focused: boolean) => void;
  onSelectionChange: (selected: boolean) => void;
  onMultilineChange: (multiline: boolean) => void;
  editorRef: (editor: EditorRef) => void;
}) {
  const columns = signal(0);
  const divider = () => "─".repeat(columns());
  let editor: EditorRef | undefined;
  let drag: ComposerDrag | undefined;
  let lastClick: { point: Point; time: number; count: number } | undefined;

  async function selectTo(pointer: ComposerDrag) {
    if (pointer.updating) return;
    pointer.updating = true;
    try {
      const anchor = await pointer.anchor;
      while (drag === pointer && props.value === pointer.value) {
        const point = pointer.point;
        const head = point === pointer.start.point
          ? await pointer.start.position
          : await composerPositionAt(pointer.editor, point);
        if (drag !== pointer || props.value !== pointer.value) return;
        if (point !== pointer.point) continue;
        pointer.editor.setSelections([{ anchor, head }]);
        if (pointer.ended && point === pointer.start.point) {
          if (pointer.clicks === 2) pointer.editor.run("selectWord");
          if (pointer.clicks >= 3) pointer.editor.run("selectLine");
        }
        if (pointer.ended && (anchor.line !== head.line || anchor.column !== head.column)) {
          pointer.editor.run("copy");
        }
        return;
      }
    } finally {
      pointer.updating = false;
      if (drag === pointer && pointer.ended) drag = undefined;
    }
  }

  function startSelection(event: GestureResponderEvent) {
    if (!editor) return;
    const point = { x: event.pageX, y: event.pageY };
    const position = composerPositionAt(editor, point);
    const anchor = event.modifiers.shift
      ? editor.selections().then((selections) => selections.at(-1)?.anchor ?? position)
      : position;
    const time = Date.now();
    const clicks = !event.modifiers.shift && lastClick && lastClick.point.x === point.x
      && lastClick.point.y === point.y && time - lastClick.time <= 500 ? lastClick.count + 1 : 1;
    lastClick = { point, time, count: clicks };
    drag = { editor, value: props.value, anchor, start: { point, position }, point, clicks, ended: false, updating: false };
    if (!props.locked) editor.focus();
    void selectTo(drag);
  }

  function moveSelection(event: GestureResponderEvent, ended = false) {
    if (!drag) return;
    if (event.pageX !== drag.point.x || event.pageY !== drag.point.y) {
      drag.point = { x: event.pageX, y: event.pageY };
      lastClick = undefined;
    }
    drag.ended = ended;
    void selectTo(drag);
  }

  return (
    <View class="shrink-0" onLayout={({ bounds }) => columns.set(Math.floor(bounds.size.width / terminalColumnWidth))}>
      <View class="h-4 shrink-0 flex-row justify-center">
        <If when={props.showJumpToLatest}>
          <Button class="min-w-0 px-2 hover:bg-muted focus-visible:bg-muted" onPress={props.onJumpToLatest}>
            <Text class="truncate text-muted-foreground">↓ 回到最新</Text>
          </Button>
        </If>
      </View>
      <Text class="h-4 text-border">{divider()}</Text>
      <View
        class="mx-2 flex-row items-start"
        onLayout={({ bounds }) => props.onMultilineChange(bounds.size.height > terminalRowHeight)}
        onStartShouldSetResponder={() => true}
        onResponderGrant={(event) => { startSelection(event); return true; }}
        onResponderMove={(event) => moveSelection(event)}
        onResponderRelease={(event) => moveSelection(event, true)}
        onResponderTerminate={() => { drag = undefined; lastClick = undefined; }}
      >
        <Text class="w-4 shrink-0 font-bold text-composer-prompt">›</Text>
        <Editor
          ref={(ref) => { editor = ref; props.editorRef(ref); }}
          autoFocus
          accessibilityLabel="消息"
          testID="composer"
          defaultValue={props.value}
          onChange={({ value }) => props.onEdit(value)}
          onFocus={() => props.onFocusChange(true)}
          onBlur={() => props.onFocusChange(false)}
          onSelectionChange={({ selections }) => {
            const selected = selections.some(({ anchor, head }) => anchor.line !== head.line || anchor.column !== head.column);
            props.onSelectionChange(selected);
            const head = selections.length === 1 && !selected ? selections[0].head : undefined;
            const lines = props.value.split("\n");
            props.onCaret(head && head.line < lines.length
              ? lines.slice(0, head.line).reduce((offset, line) => offset + line.length + 1, head.column)
              : undefined);
          }}
          readOnly={props.locked}
          minRows={1}
          maxRows={shortTerminal() ? 2 : 3}
          cursorSurroundingLines={0}
          softWrap
          lineNumbers={false}
          folding={false}
          autoClose={false}
          autoIndent={false}
          activeLine={false}
          indentGuides={false}
          highlighting={false}
          placeholder="输入消息"
          // The terminal gives the editor's pressable text area a hover band.
          // The responder above places the caret using the editor's layout.
          classes={{ content: "pointer-events-none" }}
          class="min-w-0 flex-1"
        />
      </View>
      <Text class="h-4 text-border">{divider()}</Text>
    </View>
  );
}

const toolVerbs: Record<string, readonly [string, string]> = {
  shell: ["正在运行", "已运行"],
  file_read: ["正在读取", "已读取"],
  file_write: ["正在写入", "已写入"],
  grep: ["正在搜索", "已搜索"],
  glob: ["正在搜索文件", "已搜索文件"],
  list: ["正在列出目录", "已列出目录"],
  apply_patch: ["正在修改", "已修改"],
  edit: ["正在修改", "已修改"],
};

function toolLabel(tool: Pick<TraceTool, "name" | "stage">, target: string) {
  const verbs = toolVerbs[tool.name];
  const status = tool.stage === "running" ? verbs?.[0] ?? "正在调用"
    : tool.stage === "completed" ? verbs?.[1] ?? "已完成"
    : tool.stage === "denied" ? "已拒绝"
    : tool.stage === "failed" ? "失败"
    : tool.stage === "interrupted" ? "已中断"
    : tool.stage === "reviewing" ? "正在审查"
    : "准备执行";
  return `${status} · ${target || tool.name}`;
}

type DisclosureProps = { detailRevision: () => number; preservePosition: () => void };

function disclosureState(props: DisclosureProps) {
  const openedAt = signal<number | undefined>(undefined);
  const open = () => openedAt() === props.detailRevision();
  const toggle = () => {
    props.preservePosition();
    openedAt.set(open() ? undefined : props.detailRevision());
  };
  return { open, toggle };
}

function Disclosure(props: { open: boolean; label: string; onToggle: () => void }) {
  return (
    <Button onPress={props.onToggle} selected={props.open} class="self-start min-w-0 focus-visible:bg-muted">
      <Text style={{ userSelect: "none" }} class="text-muted-foreground">{props.label}</Text>
    </Button>
  );
}

function Thinking(props: DisclosureProps & { text: string }) {
  const { open, toggle } = disclosureState(props);
  const shortText = () => props.text.split("\n", 3).slice(0, 2).join("\n").slice(0, 160);
  const canExpand = () => props.text !== shortText();

  return (
    <View class="text-muted-foreground">
      <Text class="font-bold text-muted-foreground">思考</Text>
      <Text class="text-muted-foreground">{open() || !canExpand() ? props.text : `${shortText().trimEnd()}…`}</Text>
      <If when={canExpand()}>
        <Disclosure open={open()} label={open() ? "− 收起思考" : "+ 展开思考"} onToggle={toggle} />
      </If>
    </View>
  );
}

function ToolRow(props: DisclosureProps & { tool: TraceTool; target: string }) {
  const { open, toggle } = disclosureState(props);
  const lines = () => props.tool.output ? props.tool.output.split("\n") : [];
  const hiddenLines = () => Math.max(0, lines().length - 2);
  const canExpand = () => hiddenLines() > 0 || lines().slice(0, 2).some((line) => line.length > 100);
  const color = () => props.tool.stage === "failed" ? "text-destructive"
    : props.tool.stage === "denied" || props.tool.stage === "reviewing" ? "text-warning"
    : props.tool.stage === "interrupted" ? "text-muted-foreground" : "text-foreground";
  const disclosureLabel = () => open() ? "− 收起输出"
    : hiddenLines() ? `+ 展开 ${hiddenLines()} 行` : "+ 展开输出";

  return (
    <View>
      <Text class="min-w-0" classList={{ [color()]: true }}>
        <Text class={props.tool.stage === "completed" ? "text-success" : color()}>• </Text>
        {toolLabel(props.tool, props.target)}
      </Text>
      <If when={lines().length > 0}>
        <View class="pl-4">
          <Text class="text-muted-foreground">{open() ? props.tool.output : lines().slice(0, 2).map((line) => line.length > 100 ? `${line.slice(0, 100)}…` : line).join("\n")}</Text>
          <If when={canExpand()}>
            <Disclosure open={open()} label={disclosureLabel()} onToggle={toggle} />
          </If>
          <If when={props.tool.omittedLines > 0 || props.tool.clippedLine}>
            <Text class="text-muted-foreground">{props.tool.omittedLines ? `另有 ${props.tool.omittedLines} 行未保留` : "部分长行已截断"}</Text>
          </If>
        </View>
      </If>
    </View>
  );
}

function AssistantText(props: { text: string; answer?: boolean }) {
  return (
    <View>
      <If when={props.answer}>
        <Text class="font-bold text-primary">Yoke</Text>
      </If>
      <TextView
        markdown={props.text}
        classes={{ code: "text-transcript-code", codeBlock: "bg-card" }}
        styles={{ code: { backgroundColor: "transparent" } }}
      />
    </View>
  );
}

function UserMessage(props: { text: string; label: string }) {
  return (
    <View class="flex-row items-start bg-transcript-prompt px-4 py-4" accessibilityLabel={props.label}>
      <View class="w-4 shrink-0" selectable={false} accessible={false}>
        <Text class="font-bold text-muted-foreground">›</Text>
      </View>
      <Text class="min-w-0 flex-1 text-foreground">{props.text}</Text>
    </View>
  );
}

function EntryBlock(props: DisclosureProps & { entry: Entry }) {
  const message = () => props.entry.kind === "message" ? props.entry : undefined;
  return (
    <If when={message()} else={
      <View class="px-3">
        <Text class="font-bold text-primary">{props.entry.prompt}</Text>
        <Text class="text-muted-foreground">{props.entry.reply}</Text>
      </View>
    }>
      {(entry) => (
        <View class="gap-4">
          <UserMessage text={entry().prompt} label="用户消息" />
          <View class="gap-1">
            <Each of={entry().trace} key={(item) => item.index}>
              {(item) => (
                <If when={item().kind === "user"} else={
                  <View class="px-3">
                    <If when={item().kind === "reasoning"} else={
                      <If when={item().tool} else={<AssistantText text={item().text} answer={item().kind === "answer"} />}>
                        {(tool) => <ToolRow tool={tool()} target={item().text} detailRevision={props.detailRevision} preservePosition={props.preservePosition} />}
                      </If>
                    }>
                      <Thinking text={item().text} detailRevision={props.detailRevision} preservePosition={props.preservePosition} />
                    </If>
                  </View>
                }>
                  <UserMessage text={item().text} label="补充消息" />
                </If>
              )}
            </Each>
            <View class="px-3 gap-1">
              <If when={!entry().trace.length}>
                <If when={entry().reasoning}>
                  {(text) => <Thinking text={text()} detailRevision={props.detailRevision} preservePosition={props.preservePosition} />}
                </If>
                <Each of={entry().tools} key={(tool) => tool.index}>
                  {(tool) => (
                    <Text class={tool().success === false ? "text-destructive" : "text-muted-foreground"}>
                      {`• ${toolLabel({ name: tool().name, stage: tool().success == null ? "interrupted" : tool().success ? "completed" : "failed" }, tool().target ?? "")}`}
                    </Text>
                  )}
                </Each>
              </If>
              <If when={entry().reply && !entry().trace.some(({ kind }) => kind === "answer" || kind === "assistant") ? entry().reply : undefined}>
                {(reply) => <AssistantText text={reply()} answer />}
              </If>
              <If when={!entry().pending && entry().reply == null}>
                <Text class="text-muted-foreground">已中断</Text>
              </If>
            </View>
          </View>
        </View>
      )}
    </If>
  );
}

function Chat() {
  const conversation = new Conversation();
  const directory = Conversation.workingDirectory();
  const draft = signal("");
  const draftImages = signal<Attachment[]>([]);
  const pastingImages = signal(0);
  let sendingImages: readonly Attachment[] = [];
  const caret = signal<number | undefined>(0);
  const dismissedCompletion = signal<number | "command" | undefined>(undefined);
  const skillSearch = signal("");
  const streamingTrace = signal<TraceItem[]>([]);
  const waitingFollowUps = signal<string[]>([]);
  const turnCommands = signal<Extract<Entry, { kind: "command" }>[]>([]);
  const draftHint = signal<string | undefined>(undefined);
  const detailRevision = signal(0);
  const status = signal<Status>({ kind: "ready" });
  reportProgramStatus("idle");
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
  const compacting = signal(false);
  const compactedContext = signal<TurnResult["context"]>(undefined);
  const sessionUsage = computed(() => {
    const totals: Pick<TurnUsage, (typeof tokenUsageFields)[number][0]> = {};
    let partial = false;
    let context: TurnResult["context"];
    for (const entry of history()) {
      if (entry.kind !== "message" || entry.reply == null) continue;
      const { usage } = entry;
      context = entry.context;
      if (usage?.inputTokens == null || usage.outputTokens == null || usage.partial) partial = true;
      for (const [key] of tokenUsageFields) {
        const count = usage?.[key];
        if (count != null) totals[key] = (totals[key] ?? 0) + count;
      }
    }
    const { inputTokens, outputTokens } = totals;
    const tokens = inputTokens == null && outputTokens == null ? undefined : (inputTokens ?? 0) + (outputTokens ?? 0);
    return { totals, tokens, partial, context: compactedContext() ?? context };
  });
  const footerUsage = () => {
    const { tokens, partial } = sessionUsage();
    if (tokens === undefined) return "";
    return `${narrowTerminal() ? "" : "会话 "}${partial ? "≥" : ""}${compactTokens(tokens)} token`;
  };
  const model = signal<ModelOption | undefined>(undefined);
  const configuredModel = signal(Conversation.configuredModel());
  const selectedEffort = signal("default");
  const reportedEffort = signal<string | undefined>(undefined);
  const modelId = () => model()?.model || configuredModel();
  const modelListingRevision = signal(0);
  const reasoningInfo = computed(() => {
    modelListingRevision();
    return Conversation.modelReasoning(modelId() ?? "", model()?.provider);
  });
  const effortLevels = () => reasoningInfo().levels;
  const effort = () => effortLevels().includes(selectedEffort()) ? selectedEffort() : "default";
  const effortCaption = () => effort() === "default"
    ? reasoningInfo().defaultLevel ?? (effortLevels().length ? "Default" : undefined)
    : effort();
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
  const approvalActive = signal(0);
  const approval = () => approvals()[0];
  const approvalOptions = computed(() => {
    const request = approval();
    return request ? approvalDecisions.filter(({ value }) => value !== "prefix" || request.reuseLabel !== undefined) : [];
  });
  const picker = signal<Picker | undefined>(initialPermissions.reviewFolder ? {
    kind: "folder",
    path: initialPermissions.reviewFolder,
    restricted: initialPermissions.mode === "untrusted",
  } : undefined);
  const approvalMenuOpen = () => approval() !== undefined && !approvalDismissed() && picker() === undefined;
  const folderPicker = () => {
    const current = picker();
    return current?.kind === "folder" ? current : undefined;
  };
  const active = signal(0);
  let composer: EditorRef | undefined;
  const composerFocused = signal(false);
  const composerSelected = signal(false);
  const composerMultiline = signal(false);
  let transcript: ScrollRef | undefined;
  let footer: ViewRef | undefined;
  let followTranscript = true;
  const transcriptAtEnd = signal(true);
  const selection = signal<"transcript" | "footer" | undefined>(undefined);
  let copyTimer: number | undefined;
  cleanup(() => clearTimeout(copyTimer));
  const transcriptLayout = { content: 0, viewport: 0, offset: 0 };

  function transcriptEnd() {
    return Math.max(0, transcriptLayout.content - transcriptLayout.viewport);
  }

  function followLatest() {
    if (followTranscript && !selection()) transcript?.scrollToEnd({ animated: false });
  }

  function trackScroll(event: ScrollEvent) {
    transcriptLayout.content = event.contentSize.height;
    transcriptLayout.viewport = event.size.height;
    const atEnd = transcriptEnd() - event.offset.y < terminalRowHeight / 2;
    if (atEnd || event.offset.y !== transcriptLayout.offset) followTranscript = atEnd;
    transcriptLayout.offset = event.offset.y;
    trackTranscriptLayout();
    if (!atEnd) followLatest();
  }

  function trackTranscriptLayout() {
    const atEnd = transcriptEnd() - transcriptLayout.offset < terminalRowHeight / 2;
    transcriptAtEnd.set(atEnd || (followTranscript && !selection()));
  }

  function scrollPage(direction: -1 | 1) {
    const end = transcriptEnd();
    const page = Math.max(terminalRowHeight, transcriptLayout.viewport - terminalRowHeight);
    const target = Math.max(0, Math.min(end, transcriptLayout.offset + direction * page));
    followTranscript = target === end;
    transcript?.scrollTo({ y: target, animated: false });
  }

  function preservePosition() {
    followTranscript = false;
  }

  effect(() => {
    const current = picker();
    if (current?.kind === "models" || current?.kind === "resume" || current?.kind === "loading-session") return;
    keymap.bind({
      pageup: () => scrollPage(-1),
      pagedown: () => scrollPage(1),
    }, { when: "always", overFocused: true, repeat: true });
  });

  const runningTurn = () => {
    const current = status();
    return current.kind === "sending" || current.kind === "stopping" ? current : undefined;
  };
  const busy = () => runningTurn() !== undefined;
  const nextPermission = () => {
    const current = runningTurn();
    return current !== undefined && current.permission.value !== permission().value;
  };
  const locked = () => picker() !== undefined || approvalMenuOpen();

  function trackSelection(area: "transcript" | "footer", text: string) {
    if (text) {
      selection.set(area);
      if (host.params.copyOnMouseRelease === true) return;
      // The NSH development host reports the selection but consumes its mouse release.
      clearTimeout(copyTimer);
      copyTimer = setTimeout(() => {
        if (selection() !== area) return;
        void Clipboard.writeText(text).catch(() => {
          if (!busy()) status.set({ kind: "notice", tone: "warning", message: "无法复制选中文字。" });
        });
      }, 75);
    } else if (selection() === area) {
      clearTimeout(copyTimer);
      selection.set(undefined);
    }
  }

  function clearSelection() {
    clearTimeout(copyTimer);
    transcript?.clearSelection();
    footer?.clearSelection();
    selection.set(undefined);
  }

  function jumpToLatest() {
    clearSelection();
    followTranscript = true;
    followLatest();
  }

  effect(() => {
    if (locked()) return;
    if (!composerFocused()) {
      composer?.focus();
      return;
    }
    keymap.bind({
      enter: () => { void submitDraft(); },
      "ctrl+u": () => replaceDraft(""),
    }, { when: "always", overFocused: true });
  });

  host.on("yoke.composer-input", (text) => {
    if (!composer || locked() || typeof text !== "string") return;
    clearSelection();
    composer.insert(text);
    composer.focus();
  });
  function discardImages(files: readonly Attachment[]) {
    const retained = new Set([...draftImages(), ...sendingImages].map(({ path }) => path));
    const paths = files.map(({ path }) => path).filter((path) => !retained.has(path));
    if (paths.length) void conversation.discardPastedImages(paths).catch(() => {});
  }

  function appendImages(files: readonly Attachment[]) {
    draftImages.update((current) => {
      const known = new Set(current.map(({ path }) => path));
      const next = [...current];
      for (const file of files) {
        if (known.has(file.path)) continue;
        known.add(file.path);
        next.push(file);
      }
      return next;
    });
  }

  function restoreImages(files: readonly Attachment[]) {
    draftImages.update((current) => {
      const known = new Set(files.map(({ path }) => path));
      const next = [...files];
      for (const file of current) {
        if (known.has(file.path)) continue;
        known.add(file.path);
        next.push(file);
      }
      return next;
    });
  }

  function removeImage(path: string) {
    const file = draftImages().find((file) => file.path === path);
    if (!file) return;
    draftImages.update((files) => files.filter((file) => file.path !== path));
    discardImages([file]);
    composer?.focus();
  }

  async function pasteImage(imageOnly = false) {
    if (!composer || locked() || compacting() || pastingImages()) return;
    if (host.params.systemClipboardImages === false) {
      if (!imageOnly) composer.run("paste");
      else composer.run("movePageUp");
      return;
    }
    clearSelection();
    pastingImages.update((count) => count + 1);
    try {
      const image = await conversation.pasteClipboardImage();
      if (image) {
        appendImages([image]);
      } else {
        // A copied image file can be represented as a path rather than a bitmap.
        // This native Editor paste command does not pass through src/tui.rs.
        const text = await Clipboard.readText();
        const files = await conversation.importPastedImagePaths(text);
        if (files.length) appendImages(files);
        else composer.run(imageOnly ? "movePageUp" : "paste");
      }
    } catch (error: unknown) {
      draftHint.set(`无法粘贴图片。 ${error instanceof Error ? error.message : String(error)}`);
      // Preserve native text paste when the platform image clipboard is unavailable.
      if (!imageOnly) composer.run("paste");
    } finally {
      pastingImages.update((count) => count - 1);
    }
  }

  function editorOffset(value: string, position: EditorPosition) {
    const lines = value.split("\n");
    if (position.line < 0 || position.line >= lines.length || position.column < 0 || position.column > lines[position.line].length) return;
    return lines.slice(0, position.line).reduce((offset, line) => offset + line.length + 1, position.column);
  }

  function editorPosition(value: string, offset: number): EditorPosition {
    const lines = value.slice(0, offset).split("\n");
    return { line: lines.length - 1, column: lines.at(-1)?.length ?? 0 };
  }

  async function importPastedPaths(text: string) {
    if (!composer || !composerFocused() || locked() || compacting()) return;
    const editor = composer;
    try {
      // Native paste has already inserted this text. Capture its exact span;
      // remove only that unchanged prefix/span, preserving any text typed after it.
      const value = await editor.value();
      const selections = await editor.selections();
      const selected = selections.length === 1 ? selections[0] : undefined;
      const caretEnd = selected && selected.anchor.line === selected.head.line
        && selected.anchor.column === selected.head.column ? editorOffset(value, selected.head) : undefined;
      const variants = [text, text.replace(/\r\n?/g, "\n")];
      let pasted = caretEnd === undefined ? undefined : variants
        .find((candidate) => value.slice(Math.max(0, caretEnd - candidate.length), caretEnd) === candidate);
      let end = pasted === undefined ? undefined : caretEnd;
      if (pasted === undefined) {
        // Typing can reach the native editor before this host callback's first
        // query. A unique unchanged pasted path still identifies its own span.
        for (const candidate of variants) {
          const start = value.indexOf(candidate);
          if (candidate && start >= 0 && value.indexOf(candidate, start + 1) < 0) {
            pasted = candidate;
            end = start + candidate.length;
            break;
          }
        }
      }
      // Focus/modal gates keep native search-field pastes out of this handler.
      if (end === undefined || pasted === undefined) return;
      const files = await conversation.importPastedImagePaths(text);
      if (!files.length) return;
      appendImages(files);
      const current = await editor.value();
      if (current.startsWith(value.slice(0, end))) {
        // Native edits carry the current caret/selection, including newly typed
        // text after this range. Never replace the full editor value here.
        editor.edit([{ range: { start: editorPosition(value, end - pasted.length), end: editorPosition(value, end) }, text: "" }]);
      }
    } catch (error: unknown) {
      draftHint.set(`无法添加图片。 ${error instanceof Error ? error.message : String(error)}`);
    }
  }

  let pastedPathsQueue: Promise<void> = Promise.resolve();
  cleanup(host.on("yoke.composer-paste", (text) => {
    if (typeof text !== "string" || !composerFocused() || locked() || compacting()) return;
    pastingImages.update((count) => count + 1);
    pastedPathsQueue = pastedPathsQueue.then(() => importPastedPaths(text))
      .catch(() => {})
      .finally(() => pastingImages.update((count) => count - 1));
  }));

  effect(() => {
    if (!composerFocused() || locked() || compacting()) return;
    keymap.bind({
      "ctrl+v": () => { void pasteImage(); },
      "ctrl+shift+v": () => { void pasteImage(); },
      "alt+v": () => { void pasteImage(true); },
    }, { when: "always", overFocused: true });
  });

  effect(() => {
    if (!composerFocused() || locked() || compacting() || draft() || !draftImages().length || pastingImages()) return;
    keymap.bind("backspace", () => {
      const last = draftImages().at(-1);
      if (last) removeImage(last.path);
    }, { when: "always", overFocused: true });
  });

  const mention = computed(() => {
    const position = caret();
    if (position === undefined || draft().startsWith("/")) return;
    const value = draft();
    const prefix = /(?:^|[^A-Za-z0-9_$\\-])\$([A-Za-z0-9_-]*)$/.exec(value.slice(0, position));
    if (!prefix) return;
    const start = position - prefix[1].length - 1;
    if (dismissedCompletion() === start) return;
    const suffix = /^[A-Za-z0-9_-]*/.exec(value.slice(position))?.[0] ?? "";
    return { start, end: position + suffix.length, query: prefix[1].toLowerCase() };
  });
  const skillInput = computed(() => mention() !== undefined || /^\/skills\s+\S*$/.test(draft()));
  const catalog = computed(() => {
    if (!skillInput()) return [];
    try {
      return conversation.listSkills().filter((skill) => skill.enabled);
    } catch {
      return [];
    }
  });
  const filteredSkills = computed(() => {
    const current = picker();
    if (current?.kind !== "manage-skills") return [];
    const query = skillSearch().trim().toLowerCase();
    return current.skills.filter(({ name, description }) =>
      name.toLowerCase().includes(query) || description.toLowerCase().includes(query));
  });
  const choices = computed(() => {
    const value = draft();
    if (historyIndex() !== undefined || locked()) return [];
    const target = mention();
    if (target) {
      return catalog().filter(({ name }) => /^[A-Za-z0-9_-]+$/.test(name) && name.toLowerCase().includes(target.query))
        .map(({ name, source, description }) => ({ value: `$${name}`, description: [description, source].filter(Boolean).join(" · ") }));
    }
    if (!value.startsWith("/") || dismissedCompletion() === "command") return [];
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
      return effortLevels().filter((level) => level.startsWith(prefix)).map((level) => ({
        value: `/effort ${level}`,
        description: "",
      }));
    }
    return catalog().filter((skill) => skill.name.startsWith(prefix)).map((skill) => ({
      value: `/skills ${skill.name} `,
      description: skill.description,
    }));
  });
  const menuOpen = computed(() => choices().length > 0);
  const selectedChoice = () => choices()[active()];
  const firstVisible = (rows = 4) => Math.max(0, active() - rows + 1);
  const completionRows = () => mention() ? skillListRows() : 4;
  const completionStart = () => firstVisible(completionRows());
  const visibleChoices = () => choices().slice(completionStart(), completionStart() + completionRows());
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
    const defaults: ModelChoice = {
      id: "default",
      label: catalog.current?.model ?? "默认模型",
      keywords: catalog.current?.provider ? [catalog.current.provider, "默认模型"] : ["默认模型"],
      detail: catalog.current?.provider ?? undefined,
      badge: selected ? "默认" : "当前",
      checked: !selected,
    };
    const items = [defaults];
    const options = new Map([...catalog.models, ...discovered].map((option) => [modelKey(option), option]));
    if (selectedOption && selectedKey) options.set(selectedKey, selectedOption);
    for (const [key, option] of options) {
      if (key !== defaultKey || key === selectedKey) {
        const item: ModelChoice = {
          id: key,
          option,
          label: option.model,
          keywords: option.provider ? [option.provider] : [],
          detail: option.provider ?? undefined,
          badge: key === selectedKey ? "当前" : undefined,
          checked: key === selectedKey,
        };
        if (item.checked) items.unshift(item);
        else items.push(item);
      }
    }
    return items;
  });
  const modelDiscoveryMessage = () => {
    const current = modelPicker();
    if (!current) return "";
    if (current.pending) return "正在读取模型列表…";
    if (current.warnings.length > 1) return `${current.warnings.length} 个提供商的模型列表读取失败`;
    return current.warnings[0] ?? "";
  };
  const sessions = () => {
    const current = picker();
    return current?.kind === "resume" ? current.sessions : [];
  };
  const sessionChoices = computed<PickerItem[]>(() => {
    const today = new Date();
    const yesterday = new Date(today.getFullYear(), today.getMonth(), today.getDate() - 1);
    return sessions().map((session) => ({
      id: session.id,
      label: session.title,
      keywords: [session.id],
      detail: sessionActivity(session.updatedAtMs, today, yesterday),
    }));
  });
  const sessionLoadingMessage = () => {
    const current = picker();
    if (current?.kind === "loading-session") {
      return current.action === "new" ? "正在新建会话…" : "正在读取会话…";
    }
    return "";
  };
  const resumePickerOpen = () => {
    const current = picker();
    return current?.kind === "resume" || (current?.kind === "loading-session" && current.action === "list");
  };
  const displayedTrace = computed(() => {
    const trace = streamingTrace();
    return [...trace, ...waitingFollowUps().map((text, index): TraceItem => ({
      kind: "user",
      index: trace.length + index,
      text,
    }))];
  });
  const visibleEntries = computed<Entry[]>(() => {
    const current = runningTurn();
    return current
      ? [
        ...history(),
        { kind: "message", prompt: current.prompt, reply: undefined, tools: [], trace: displayedTrace(), pending: true },
        ...turnCommands(),
      ]
      : history();
  });
  const workStatus = computed(() => {
    if (status().kind === "stopping") return "正在中断…";
    const interruptHint = picker() || menuOpen() ? "" : " · Esc 中断";
    if (approval()) {
      if (approvalMenuOpen()) return "等待你批准 · Esc 收起";
      return picker() ? "审批待确认" : `审批待确认 · Enter 返回${interruptHint}`;
    }
    const latest = streamingTrace().at(-1);
    const tool = latest?.tool;
    if (tool?.stage === "reviewing") return `正在自动审查${interruptHint}`;
    if (tool?.stage === "running" || tool?.stage === "preparing") return `${toolLabel(tool, latest?.text ?? "")}${interruptHint}`;
    if (latest?.kind === "reasoning") return `正在思考…${interruptHint}`;
    if (latest?.kind === "assistant" || latest?.kind === "answer") return `正在接收回复…${interruptHint}`;
    return `正在等待模型…${interruptHint}`;
  });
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
      dismissedCompletion.set(undefined);
      draftHint.set(undefined);
      active.set(0);
      draft.set(value);
    });
  }

  function writeComposer(text: string, offset = text.length) {
    composer?.setValue(text);
    const lines = text.slice(0, offset).split("\n");
    const position = { line: lines.length - 1, column: lines.at(-1)?.length ?? 0 };
    composer?.setSelections([{ anchor: position, head: position }]);
    caret.set(offset);
  }

  function replaceDraft(text: string, offset?: number) {
    edit(text);
    writeComposer(text, offset);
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
    writeComposer(text);
  }

  function move(by: number, count: number) {
    if (count) active.set((active() + by + count) % count);
  }

  function closePicker() {
    picker.set(undefined);
    active.set(0);
    composer?.focus();
  }

  function chooseSkillAction() {
    try {
      const skills = conversation.listSkills();
      if (active() === 1 && skills.length) {
        batch(() => {
          skillSearch.set("");
          active.set(0);
          picker.set({ kind: "manage-skills", skills });
        });
        return;
      }
      const list = active() === 0 && skills.some((skill) => skill.enabled);
      closePicker();
      if (list) {
        replaceDraft("$");
      } else {
        status.set({ kind: "notice", tone: "neutral", message: "没有可用技能。" });
      }
    } catch (error: unknown) {
      closePicker();
      status.set({ kind: "notice", tone: "error", message: error instanceof Error ? error.message : String(error) });
    }
  }

  function toggleSkill() {
    const current = picker();
    const selected = filteredSkills()[active()];
    if (current?.kind !== "manage-skills" || !selected) return;
    try {
      const enabled = !selected.enabled;
      conversation.setSkillEnabled(selected.path, enabled);
      picker.set({ ...current, skills: current.skills.map((skill) => skill.path === selected.path ? { ...skill, enabled } : skill) });
      status.set({ kind: "ready" });
    } catch (error: unknown) {
      status.set({ kind: "notice", tone: "error", message: error instanceof Error ? error.message : String(error) });
    }
  }

  function setPermission(mode: Mode) {
    permission.set(mode);
    return `权限：${mode.label}${busy() ? " · 下一轮生效" : ""}`;
  }

  function chooseMode() {
    const selected = modes[active()];
    if (selected) {
      addEntry({ kind: "command", prompt: "/permissions", reply: setPermission(selected) });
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

  function setEffort(level: string) {
    selectedEffort.set(level);
    reportedEffort.set(undefined);
  }

  function chooseEffort() {
    const level = effortLevels()[active()];
    if (level) {
      batch(() => {
        setEffort(level);
        addEntry({ kind: "command", prompt: "/effort", reply: `Reasoning effort: ${level}` });
        closePicker();
      });
    }
  }

  function selectModel(option: ModelOption | undefined) {
    const previous = model();
    batch(() => {
      model.set(option);
      if (previous?.model !== option?.model || previous?.provider !== option?.provider) setEffort("default");
    });
  }

  async function discoverModels(catalog: ModelCatalog, provider: string) {
    let result: Awaited<ReturnType<Conversation["fetchModels"]>>;
    try {
      result = await conversation.fetchModels(provider);
    } catch (error: unknown) {
      const message = error instanceof Error ? error.message : String(error);
      result = { models: [], warning: `无法获取模型目录。${message}` };
    }
    modelListingRevision.set(modelListingRevision() + 1);
    const current = modelPicker();
    if (current?.catalog !== catalog) return;
    const warning = [provider, result.warning].filter(Boolean).join(" · ");
    picker.set({
      ...current,
      discovered: [...current.discovered, ...result.models],
      pending: current.pending - 1,
      warnings: result.warning ? [...current.warnings, warning] : current.warnings,
    });
  }

  function chooseModel({ id }: { id: string }) {
    const selected = modelChoices().find((choice) => choice.id === id);
    if (!selected) return;
    const option = selected.option;
    selectModel(option ? { ...option, provider: option.provider ?? "" } : undefined);
    addEntry({ kind: "command", prompt: "/models", reply: `模型：${currentModel()}` });
    closePicker();
  }

  function completeChoice() {
    const choice = selectedChoice();
    if (!choice) return;
    const target = mention();
    if (target) {
      const suffix = draft().slice(target.end);
      const prefix = draft().slice(0, target.start) + choice.value;
      const space = /^\s/.test(suffix) ? "" : " ";
      replaceDraft(prefix + space + suffix, prefix.length + space.length);
      dismissedCompletion.set(target.start);
    } else if (choice.value === "/skills") {
      void send(choice.value);
    } else {
      replaceDraft(choice.value);
    }
  }

  function chooseApproval(decision: ApprovalChoice | undefined) {
    const request = approval();
    if (request && decision && conversation.resolveApproval(request.id, decision.value !== "deny", decision.value === "prefix")) {
      batch(() => {
        approvals.update((requests) => requests.filter(({ id }) => id !== request.id));
        approvalActive.set(0);
      });
    }
  }

  effect(() => {
    const current = status();
    if (current.kind === "sending") reportProgramStatus(approval() ? "blocked" : "working");
    else if (current.kind === "stopping") reportProgramStatus("idle");
  });

  function interrupt() {
    const current = status();
    if (current.kind === "sending" && conversation.interrupt()) {
      batch(() => {
        status.set({ ...current, kind: "stopping" });
        approvals.set([]);
      });
    }
  }

  effect(() => {
    const current = picker();
    if (approvalMenuOpen()) {
      const options = approvalOptions();
      keymap.bind({
        ...Object.fromEntries(options.flatMap((choice) => {
          const choose = () => chooseApproval(choice);
          return [[choice.key, choose], [`shift+${choice.key}`, choose]];
        })),
        enter: () => chooseApproval(options[approvalActive()]),
        up: () => approvalActive.update((index) => (index + options.length - 1) % options.length),
        down: () => approvalActive.update((index) => (index + 1) % options.length),
        escape: () => approvalDismissed.set(true),
      }, { when: "always", overFocused: true });
    } else if (current?.kind === "folder") {
      keymap.bind({
        enter: () => chooseFolder(current.path, current.restricted),
        up: () => move(-1, 2),
        down: () => move(1, 2),
        escape: () => Conversation.requestTerminalExit(),
      }, { when: "always", overFocused: true });
    } else if (current?.kind === "manage-skills") {
      keymap.bind({
        enter: toggleSkill,
        space: toggleSkill,
        up: () => move(-1, filteredSkills().length),
        down: () => move(1, filteredSkills().length),
        escape: closePicker,
      }, { when: "always", overFocused: true });
    } else if (current?.kind === "permissions" || current?.kind === "effort" || current?.kind === "skills") {
      const count = current.kind === "permissions" ? modes.length
        : current.kind === "effort" ? effortLevels().length
        : skillActions.length;
      keymap.bind({
        enter: () => {
          if (current.kind === "permissions") chooseMode();
          else if (current.kind === "effort") chooseEffort();
          else chooseSkillAction();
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
        escape: () => dismissedCompletion.set(mention()?.start ?? "command"),
      }, { when: "always", overFocused: true });
    } else if (!current && (historyIndex() !== undefined || !draft())) {
      keymap.bind({
        up: () => recall(-1),
        down: () => recall(1),
      }, { when: "always", overFocused: true, repeat: true });
    } else if (!current && composerFocused() && !composerMultiline()) {
      keymap.bind({ up: () => {}, down: () => {} }, { when: "always", overFocused: true });
    }
  });

  effect(() => {
    if (!busy() || locked() || menuOpen()) return;
    keymap.bind("escape", interrupt, { when: "always", overFocused: true });
  });

  effect(() => {
    if (!compacting()) return;
    keymap.bind("escape", () => { conversation.interrupt(); }, { when: "always", overFocused: true });
  });

  effect(() => {
    if (!composerFocused() || composerSelected()) return;
    keymap.bind("ctrl+c", () => {}, { when: "always", overFocused: true, passThrough: true });
  });

  function addEntry(entry: Entry) {
    if (entry.kind === "command" && busy()) turnCommands.update((entries) => [...entries, entry]);
    else history.update((entries) => [...entries, entry]);
  }

  function settleEntries(entry?: Entry) {
    history.update((entries) => [...entries, ...(entry ? [entry] : []), ...turnCommands()]);
    turnCommands.set([]);
    waitingFollowUps.set([]);
    draftHint.set(undefined);
  }

  async function changeSession(request: "list" | "new" | { id: string }) {
    const previous = picker();
    if (previous?.kind === "loading-session") return;
    const creating = request === "new";
    const pending: Picker = { kind: "loading-session", action: typeof request === "string" ? request : "open" };
    batch(() => {
      picker.set(pending);
      status.set({ kind: "ready" });
    });
    try {
      if (request === "list") {
        const saved = await conversation.listSessions();
        if (picker() === pending) picker.set({ kind: "resume", sessions: saved });
        return;
      }
      const { messages, context } = await (request === "new"
        ? conversation.openSession()
        : conversation.openSession(request.id));
      followTranscript = true;
      clearSelection();
      batch(() => {
        const sessionPrompts = messages.map(({ prompt }) => prompt);
        const inSession = new Set(sessionPrompts);
        submitted = [...promptHistory.filter((prompt) => !inSession.has(prompt)), ...sessionPrompts];
        historyIndex.set(undefined);
        compactedContext.set(context);
        history.set(messages.map(({ prompt, reply, reasoning, tools, trace, context, usage }) => ({
          kind: "message", prompt, reply, reasoning: reasoning ?? undefined, tools, trace, context, usage: usage ?? undefined,
        })));
        detailRevision.update((revision) => revision + 1);
        model.set(undefined);
        configuredModel.set(Conversation.configuredModel());
        setEffort("default");
        permission.set(activePermission(readTerminalPermissions().mode));
        closePicker();
      });
      followLatest();
    } catch (error: unknown) {
      if (picker() !== pending) return;
      batch(() => {
        picker.set(previous);
        const message = error instanceof Error ? error.message : String(error);
        status.set({ kind: "notice", tone: "error", message: `${creating ? "新建会话失败" : "恢复会话失败"} · ${message}` });
      });
      composer?.focus();
    }
  }

  function statusSummary() {
    const actualEffort = reportedEffort();
    const selectedEffort = effortCaption();
    const { totals, tokens, partial, context } = sessionUsage();
    const lines = [
      `模型：${currentModel()}`,
      `权限：${permission().label}${nextPermission() ? " · 下一轮生效" : ""}`,
    ];
    if (nextPermission()) lines.push(`当前轮权限：${runningTurn()?.permission.label}`);
    if (actualEffort ?? selectedEffort) lines.push(`Reasoning effort: ${actualEffort ?? selectedEffort}`);
    if (actualEffort && selectedEffort && actualEffort !== selectedEffort) lines.push(`Selected effort: ${selectedEffort}`);
    lines.push(`会话用量：${tokens === undefined ? "暂无数据" : `${partial ? "≥" : ""}${compactTokens(tokens)} token`}`);
    for (const [key, name] of tokenUsageFields) {
      const count = totals[key];
      if (count != null) lines.push(`${name} ${compactTokens(count)} token`);
    }
    if (context) {
      const capacity = context.windowTokens == null ? "" : ` / ${compactTokens(context.windowTokens)}`;
      const label = compactedContext() ? "压缩后上下文" : "最近一轮上下文";
      lines.push(`${label}：${context.estimated ? "≈" : ""}${compactTokens(context.usedTokens)}${capacity} token`);
    }
    return lines.join("\n");
  }

  function runCommand(line: string): string | undefined {
    const [command, ...args] = line.split(/\s+/);
    switch (command) {
      case "/help":
        return args.length ? "用法：/help" : help;
      case "/skills": {
        active.set(0);
        picker.set({ kind: "skills" });
        return;
      }
      case "/status":
        return args.length ? "用法：/status" : statusSummary();
      case "/compact":
        if (args.length) return "用法：/compact";
        void compactContext();
        return;
      case "/effort":
      case "/reasoning": {
        if (!args.length) {
          if (!effortLevels().length) return effortCaption() ? `Reasoning effort: ${effortCaption()}` : "当前模型没有可选的思考档位。";
          active.set(Math.max(0, effortLevels().indexOf(effortCaption() ?? "")));
          picker.set({ kind: "effort" });
          return;
        }
        const level = args[0] === "default" ? "default" : effortLevels().find((level) => level === args[0]);
        if (args.length !== 1 || !level) return `用法：/effort [${["default", ...effortLevels()].join("|")}]`;
        setEffort(level);
        return effortCaption() ? `Reasoning effort: ${effortCaption()}` : "当前模型没有可选的思考档位。";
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
          const providers = new Set([model()?.provider ?? catalog.configuredProvider ?? "", ...catalog.providers]);
          picker.set({ kind: "models", catalog, discovered: [], pending: providers.size, warnings: [] });
          for (const provider of providers) void discoverModels(catalog, provider);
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
        return setPermission(selected);
      }
      default:
        return `未知命令 ${command}。输入 /help 查看可用命令。`;
    }
  }

  async function compactContext() {
    const selected = model();
    const turnEffort = effort();
    compacting.set(true);
    try {
      const context = await conversation.compact(
        selected?.model ?? "", permission().value, selected?.provider ?? undefined,
        turnEffort === "default" ? undefined : turnEffort,
      );
      if (context) compactedContext.set(context);
      addEntry({
        kind: "command", prompt: "/compact",
        reply: context ? "已压缩上下文。" : "未生成新的上下文摘要。",
      });
    } catch (error: unknown) {
      const message = error instanceof Error ? error.message : String(error);
      status.set({ kind: "notice", tone: "error", message: `压缩上下文失败 · ${message}` });
    } finally {
      compacting.set(false);
    }
  }

  async function submitDraft() {
    const submittedDuringTurn = busy();
    const text = await composer?.value();
    if (text === undefined || locked() || compacting()) return;
    if (pastingImages()) { draftHint.set("正在读取图片，请稍候再发送。"); return; }
    edit(text);
    if (mention() && selectedChoice()) {
      completeChoice();
      return;
    }
    await send(selectedChoice()?.value.trimEnd() ?? text, submittedDuringTurn);
  }

  function rememberPrompt(prompt: string): string | undefined {
    try {
      promptHistory = Conversation.rememberPrompt(prompt);
    } catch (error: unknown) {
      if (promptHistory[promptHistory.length - 1] !== prompt) promptHistory.push(prompt);
      return error instanceof Error ? error.message : String(error);
    }
  }

  function steer(prompt: string, task: string, skill?: string) {
    try {
      if (!conversation.steer(task, skill, prompt)) {
        draftHint.set("本轮正在结束，草稿已保留");
        return;
      }
      if (submitted[submitted.length - 1] !== prompt) submitted.push(prompt);
      const warning = rememberPrompt(prompt);
      batch(() => {
        replaceDraft("");
        waitingFollowUps.update((messages) => [...messages, prompt]);
        if (warning) draftHint.set(warning);
      });
    } catch (error: unknown) {
      draftHint.set(error instanceof Error ? error.message : String(error));
    }
  }

  async function send(prompt: string, submittedDuringTurn = busy()) {
    const line = prompt.trim();
    if (locked() || compacting()) return;
    if (pastingImages()) { draftHint.set("正在读取图片，请稍候再发送。"); return; }
    const images = draftImages().slice();
    const skill = /^\/skills\s+(\S+)(?:\s+([\s\S]*))?$/.exec(line);
    const localCommand = line.startsWith("/") && !skill;
    const task = skill ? skill[2] || `使用 ${skill[1]} 技能。` : prompt;
    if (busy()) {
      const name = line.split(/\s+/, 1)[0];
      const available = ["/permissions", "/models", "/effort", "/reasoning", "/status", "/help"].includes(name);
      if (!localCommand && approval()) {
        approvalDismissed.set(false);
        return;
      }
      if (!available) {
        if (images.length) {
          draftHint.set("图片已保留，本轮结束后按 Enter 发送。");
        } else if (line && !localCommand && status().kind === "sending" && submittedDuringTurn) {
          steer(prompt, task, skill?.[1]);
        } else if (line) {
          draftHint.set("本轮结束后按 Enter 提交草稿");
        }
        return;
      }
    }
    if (!line && !images.length) return;

    if (line && submitted[submitted.length - 1] !== prompt) submitted.push(prompt);
    if (localCommand) {
      batch(() => {
        replaceDraft("");
        if (!busy()) status.set({ kind: "ready" });
        try {
          const result = runCommand(line);
          if (result !== undefined) addEntry({ kind: "command", prompt: line, reply: result });
        } catch (error: unknown) {
          const message = error instanceof Error ? error.message : String(error);
          addEntry({ kind: "command", prompt: line, reply: `命令执行失败 · ${message}` });
        }
      });
      return;
    }

    const submittedIndex = submitted.length - 1;
    const historyWarning = line ? rememberPrompt(prompt) : undefined;
    const displayPrompt = images.length
      ? [line ? prompt : "", `附件：${images.map(({ name }) => name).join("、")}`].filter(Boolean).join("\n\n")
      : prompt;
    sendingImages = images;
    try {
      const turnPermission = permission();
      const selected = model();
      const turnEffort = effort();
      batch(() => {
        replaceDraft("");
        draftImages.set([]);
        streamingTrace.set([]);
        status.set({ kind: "sending", prompt: displayPrompt, permission: turnPermission });
      });
      reportProgramStatus("working");
      const { reply, reasoning, reportedEffort: actualEffort, tools, trace, warning, context, usage } = await conversation.send(task, selected?.model ?? "", turnPermission.value, (request: Approval) => {
        if (status().kind === "sending") {
          batch(() => {
            if (!approval()) {
              approvalActive.set(0);
              approvalDismissed.set(Boolean(draft()) || picker() !== undefined);
            }
            approvals.update((requests) => [...requests, request]);
          });
        }
      }, skill?.[1], displayPrompt, selected?.provider ?? undefined, turnEffort === "default" ? undefined : turnEffort, images.map(({ path }) => path), undefined, undefined, (item) => {
        if (status().kind === "sending") {
          batch(() => {
            streamingTrace.update((previous) => {
              const next = previous.slice();
              next[item.index] = item;
              return next;
            });
            if (item.kind === "user") waitingFollowUps.update((messages) => messages.slice(1));
          });
        }
      });
      batch(() => {
        approvals.set([]);
        streamingTrace.set([]);
        settleEntries({ kind: "message", prompt: displayPrompt, reply, reasoning: reasoning ?? undefined, tools, trace, context, usage: usage ?? undefined });
        if (reply == null) {
          restoreImages(images);
          if (!draft()) {
            replaceDraft(prompt);
            if (line) historyIndex.set(submittedIndex);
          }
        } else if (selected === model() && turnEffort === effort()) {
          reportedEffort.set(actualEffort ?? undefined);
        }
        const message = [warning, historyWarning].filter(Boolean).join(" · ");
        if (reply != null) compactedContext.set(undefined);
        status.set(message ? { kind: "notice", tone: "warning", message } : { kind: "ready" });
      });
      sendingImages = [];
      if (reply != null) discardImages(images);
      reportProgramStatus(reply == null ? "idle" : "done");
    } catch (error: unknown) {
      reportProgramStatus(status().kind === "stopping" ? "idle" : "error");
      batch(() => {
        const trace = displayedTrace();
        const interrupted: Entry | undefined = trace.some(({ kind }) => kind === "user") ? {
          kind: "message", prompt: displayPrompt, reply: undefined, tools: [], trace,
        } : undefined;
        approvals.set([]);
        streamingTrace.set([]);
        settleEntries(interrupted);
        restoreImages(images);
        if (!draft()) replaceDraft(prompt);
        const message = error instanceof Error ? error.message : String(error);
        status.set({ kind: "notice", tone: "error", message: ["发送失败", message, historyWarning].filter(Boolean).join(" · ") });
      });
    } finally {
      sendingImages = [];
    }
  }

  return (
    <View class="flex-1 bg-background px-2">
      <View class="w-full max-w-[880px] mx-auto flex-1">
        <SessionHeader directory={directory} />

        <Scroll ref={(view) => { transcript = view; }} class="min-h-0 flex-1" onScroll={trackScroll} onLayout={({ bounds }) => {
          transcriptLayout.viewport = bounds.size.height;
          trackTranscriptLayout();
          followLatest();
        }}>
          <View selectable class="gap-4 py-4" onLayout={({ bounds }) => {
            transcriptLayout.content = bounds.size.height;
            trackTranscriptLayout();
            followLatest();
          }} onSelectionChange={({ text }) => trackSelection("transcript", text)}>
            <If when={history().length === 0 && !busy() && !folderPicker() && !shortTerminal()}>
              <Text class="px-2 text-muted-foreground">
                {configuredModel() || model() ? "试试：梳理这个项目。输入 / 查看命令。" : "先在 ~/.yoke/config.toml 配置模型服务。"}
              </Text>
            </If>
            <Each of={visibleEntries()} key="index">
              {(entry) => <EntryBlock entry={entry()} detailRevision={detailRevision} preservePosition={preservePosition} />}
            </Each>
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
          <View class="shrink-0 border-t border-warning px-3 py-1">
            <Text class="font-bold text-warning">需要批准 · {approval()?.tool}</Text>
            <Text class="text-card-foreground">{approval()?.summary}</Text>
            <Each of={approvalOptions()} key={(decision) => decision.value}>
              {(decision, index) => (
                <Text class={index() === approvalActive() ? "bg-muted font-bold text-warning" : "text-foreground"}>
                  {`${index() === approvalActive() ? "›" : " "} [${decision().key.toUpperCase()}] ${decision().value === "prefix" ? approval()?.reuseLabel : decision().label}`}
                </Text>
              )}
            </Each>
          </View>
        </If>
        <If when={busy()}>
          <Text class={approval() ? "px-2 shrink-0 truncate text-warning" : "px-2 shrink-0 truncate text-muted-foreground"}>
            {[workStatus(), draftHint() ?? (waitingFollowUps().length ? "补充消息待处理" : "")].filter(Boolean).join(" · ")}
          </Text>
        </If>
        <If when={compacting()}>
          <Text class="px-2 shrink-0 text-muted-foreground">正在压缩上下文… · Esc 取消</Text>
        </If>
        <If when={notice() !== undefined}>
          <Text class={`px-2 ${noticeColor()}`}>{notice()?.message}</Text>
        </If>

        <If when={picker()?.kind === "skills" || picker()?.kind === "manage-skills"}>
          <Dialog
            accessibilityLabel={picker()?.kind === "skills" ? "技能" : "启用或禁用技能"}
            animation="none"
            class={pickerDialogClass}
            onOpenChange={({ open }) => { if (!open) closePicker(); }}
          >
            <If when={picker()?.kind === "skills"}>
              <Text class="font-bold text-card-foreground">技能</Text>
              <Each of={skillActions}>
                {(action, index) => (
                  <View class={index() === active() ? "flex-row gap-x-2 bg-muted" : "flex-row gap-x-2"}>
                    <Text class={index() === active() ? "font-bold text-primary" : "text-card-foreground"}>
                      {`${index() === active() ? "›" : " "} ${action().label}`}
                    </Text>
                    <Text class="min-w-0 flex-1 truncate text-muted-foreground">{action().detail}</Text>
                  </View>
                )}
              </Each>
            </If>
            <If when={picker()?.kind === "manage-skills"}>
              <Text class="font-bold text-card-foreground">启用或禁用技能</Text>
              <Input
                autoFocus
                accessibilityLabel="搜索技能"
                placeholder="搜索技能"
                value={skillSearch()}
                onChange={({ value }) => batch(() => { skillSearch.set(value); active.set(0); })}
                class="h-4 bg-card text-card-foreground"
              />
              <If when={!filteredSkills().length}>
                <Text class="text-muted-foreground">没有匹配的技能。</Text>
              </If>
              <Each of={filteredSkills().slice(firstVisible(skillListRows()), firstVisible(skillListRows()) + skillListRows())} key={(skill) => skill.path}>
                {(skill, index) => {
                  const selected = () => firstVisible(skillListRows()) + index() === active();
                  return (
                    <View class={selected() ? "flex-row gap-x-2 bg-muted" : "flex-row gap-x-2"}>
                      <Text class={selected() ? "max-w-[55%] shrink-0 truncate font-bold text-primary" : "max-w-[55%] shrink-0 truncate text-card-foreground"}>
                        {`${selected() ? "›" : " "} [${skill().enabled ? "x" : " "}] ${skill().name}`}
                      </Text>
                      <Text class="min-w-0 flex-1 truncate text-muted-foreground">{skill().description}</Text>
                    </View>
                  );
                }}
              </Each>
            </If>
          </Dialog>
        </If>
        <If when={picker()?.kind === "effort"}>
          <View class="shrink-0 bg-card border-l border-primary px-3 py-2">
            <Text class="font-bold text-card-foreground">Reasoning effort</Text>
            <Each of={effortLevels()}>
              {(level, index) => (
                <View class={index() === active() ? "bg-muted" : ""}>
                  <Text class={index() === active() ? "font-bold text-primary" : "text-card-foreground"}>
                    {`${index() === active() ? "›" : " "} ${level()}${level() === effortCaption() ? "  当前" : ""}`}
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
          <SearchPickerDialog
            items={modelChoices()}
            title="选择模型"
            placeholder="搜索模型或提供商"
            empty="没有匹配的模型"
            action="应用"
            loading={Boolean(modelPicker()?.pending)}
            message={modelDiscoveryMessage()}
            onSelect={chooseModel}
            onClose={closePicker}
          />
        </If>
        <If when={picker()?.kind === "loading-session" && !resumePickerOpen()}>
          <Text class="px-2 text-muted-foreground">{sessionLoadingMessage()}</Text>
        </If>
        <If when={resumePickerOpen()}>
          <SearchPickerDialog
            items={sessionChoices()}
            title="恢复会话"
            placeholder="搜索会话标题或 ID"
            empty={sessions().length ? "没有匹配的会话" : "当前目录没有可恢复的会话。"}
            action="恢复"
            loading={picker()?.kind === "loading-session"}
            message={sessionLoadingMessage()}
            showSelectedId
            onSelect={({ id }) => { void changeSession({ id }); }}
            onClose={closePicker}
          />
        </If>
        <If when={menuOpen()}>
          <View class={mention() ? "mx-2 shrink-0 bg-card border border-border px-2 py-1" : "shrink-0 bg-card border-l border-primary px-3"}>
            <If when={mention()}>
              <Text class="font-bold text-card-foreground">选择技能</Text>
            </If>
            <Each of={visibleChoices()} key={(choice) => choice.value}>
              {(choice, index) => (
                <View class={completionStart() + index() === active() ? "flex-row gap-3 bg-muted" : "flex-row gap-3"}>
                  <Text class={`${completionStart() + index() === active() ? "font-bold text-primary" : "text-card-foreground"} ${mention() ? "max-w-[55%] shrink-0 truncate" : ""}`}>
                    {`${completionStart() + index() === active() ? "›" : " "} ${choice().value.trimEnd()}`}
                  </Text>
                  <Text class="min-w-0 flex-1 truncate text-muted-foreground">{choice().description}</Text>
                </View>
              )}
            </Each>
          </View>
        </If>

        <If when={draftImages().length > 0 || pastingImages() > 0}>
          <View class="mx-2 shrink-0 flex-row flex-wrap items-center gap-x-3">
            <Each of={draftImages()} key={(file) => file.path}>
              {(file, index) => (
                <View class="shrink-0 flex-row items-center gap-1">
                  <Text testID="tui-attachment-marker" class="text-primary">{`[Image #${index() + 1}]`}</Text>
                  <Button testID="remove-tui-attachment" accessibilityLabel={`移除 Image #${index() + 1}`}
                    class="shrink-0 px-1 hover:bg-muted focus-visible:bg-muted"
                    disabled={locked() || compacting()}
                    onPress={() => removeImage(file().path)}>
                    <Text class="text-muted-foreground">移除</Text>
                  </Button>
                </View>
              )}
            </Each>
            <If when={pastingImages() > 0}><Text class="text-muted-foreground">正在读取图片…</Text></If>
          </View>
        </If>

        <Composer
          value={draft()}
          locked={locked()}
          showJumpToLatest={!transcriptAtEnd()}
          onJumpToLatest={jumpToLatest}
          onEdit={(value) => {
            if (selection()) clearSelection();
            edit(value);
          }}
          onCaret={caret.set}
          onFocusChange={composerFocused.set}
          onSelectionChange={composerSelected.set}
          onMultilineChange={composerMultiline.set}
          editorRef={(editor) => { composer = editor; }}
        />
        <View selectable ref={(view) => { footer = view; }} class="shrink-0 flex-row gap-x-2 px-2" onSelectionChange={({ text }) => trackSelection("footer", text)}>
          <View class="min-w-0 flex-1 flex-row">
            <Text class="min-w-0 shrink truncate text-primary">{modelId() || "模型未就绪"}</Text>
            <If when={modelId() && effortCaption()}>
              {(caption) => <Text class="shrink-0 text-muted-foreground">{` · ${caption()}`}</Text>}
            </If>
          </View>
          <Text class="shrink-0 text-foreground">
            {narrowTerminal() ? permission().shortLabel : permission().label}{nextPermission() ? " · 下一轮" : ""}
          </Text>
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
