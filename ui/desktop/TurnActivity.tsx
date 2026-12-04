import { Clipboard, computed, effect, signal, Text, View } from "nsh";
import { Collapsible } from "nsh/base";
import { Menu } from "nsh/desktop";

import { SelectableContent } from "./SelectableContent";
import { formatDuration } from "./SessionFooter";
import { colors } from "./shadcn/theme";
import { Button } from "./shadcn/ui/button";
import { ChevronDown, ChevronRight, Clock, File, Folder, Icon, Search, SquarePen, type IconNode } from "./shadcn/ui/lib/icons";
import { desktopColors } from "./theme";
import type { Message, TraceItem } from "./Transcript";

const Terminal: IconNode = [["path", { d: "m4 6 6 6-6 6m8 0h8" }]];
const toolKinds: Record<string, { summary: string; icon: IconNode; file?: boolean }> = {
  shell: { summary: "执行了命令", icon: Terminal },
  file_read: { summary: "读取了文件", icon: File, file: true },
  file_write: { summary: "写入了文件", icon: SquarePen, file: true },
  edit: { summary: "编辑了文件", icon: SquarePen, file: true },
  apply_patch: { summary: "应用了补丁", icon: SquarePen },
  grep: { summary: "搜索了代码", icon: Search },
  glob: { summary: "查找了文件", icon: Search },
  list: { summary: "浏览了目录", icon: Folder },
};

const toolStatuses = {
  preparing: "准备中",
  reviewing: "审查中",
  running: "运行中",
  completed: "已完成",
  failed: "失败",
  denied: "已拒绝",
  interrupted: "已中断",
} as const;

function activityItems(trace: TraceItem[], reasoning: string, tools: Message["tools"], interrupted: boolean): TraceItem[] {
  const entries = trace.filter((item) => item.kind === "tool"
    || ((item.kind === "reasoning" || item.kind === "assistant") && !!item.text.trim()));
  if (entries.length) return entries;
  const previous: TraceItem[] = reasoning ? [{ index: 0, kind: "reasoning", text: reasoning }] : [];
  for (const item of tools) {
    previous.push({
      index: previous.length,
      kind: "tool",
      text: item.target ?? "",
      tool: {
        name: item.name,
        stage: item.success == null ? interrupted ? "interrupted" : "running" : item.success ? "completed" : "failed",
        output: "", omittedLines: 0, clippedLine: false,
      },
    });
  }
  return previous;
}

function activitySummary(items: TraceItem[]) {
  const summaries = [...new Set(items.flatMap(({ tool }) => !tool ? [] : [toolKinds[tool.name]?.summary ?? "调用了工具"]))];
  if (!summaries.length) return items.some(({ kind }) => kind === "reasoning") ? "思考" : "阶段回复";
  return `${summaries.slice(0, 3).join("，")}${summaries.length > 3 ? "等" : ""}`;
}

function ActivityRow(props: {
  item: TraceItem;
  open: boolean;
  onToggle: () => void;
  onOpenLink: (path: string) => void;
}) {
  const tool = () => props.item.tool;
  const category = () => toolKinds[tool()?.name ?? ""];
  const title = () => props.item.kind === "tool" ? tool()?.name || "工具" : props.item.kind === "reasoning" ? "思考" : "阶段回复";
  const icon = () => tool() ? category()?.icon ?? Terminal : props.item.kind === "reasoning" ? Clock : File;
  const status = () => {
    const stage = tool()?.stage;
    return stage ? toolStatuses[stage] : "";
  };
  const warning = () => tool()?.stage === "failed" || tool()?.stage === "denied";
  const summary = () => props.item.text.slice(0, 380).replace(/\s+/g, " ").trim();
  const detail = () => tool()?.output ?? props.item.text;
  const file = () => category()?.file ? props.item.text.trim() : "";
  const clipped = () => !!tool()?.clippedLine || !!tool()?.omittedLines;

  return (
    <Collapsible open={props.open}
      onContextMenu={({ pagePosition }) => {
        const target = file();
        const text = [title(), props.item.text, status(), tool()?.output].filter(Boolean).join("\n");
        void Menu.popup([
          { label: tool() ? "复制工具详情" : "复制全文", onSelect: () => { void Clipboard.writeText(text); } },
          !!target && { label: "打开文件", onSelect: () => props.onOpenLink(target) },
        ], pagePosition);
      }}
      content={
        <View class="gap-2 pb-2 pl-6 pr-1">
          <If when={file()}>
            {(path) => (
              <Button size="sm" variant="ghost" icon={File} class="self-start" onPress={() => props.onOpenLink(path())}>打开文件</Button>
            )}
          </If>
          <SelectableContent copyLabel={tool() ? "复制工具输出" : "复制全文"} copyText={detail()}>
            <Text class={tool() ? "text-xs leading-5 text-muted-foreground font-mono" : "text-sm leading-5 text-muted-foreground"}>{detail()}</Text>
          </SelectableContent>
          <If when={clipped()}>
            <Text class="text-xs text-muted-foreground">工具输出仅显示已记录的片段。</Text>
          </If>
        </View>
      }>
      <Button
        testID={`activity-step-${props.item.index}`}
        size="sm"
        variant="ghost"
        accessibilityLabel={[title(), summary(), status()].filter(Boolean).join("，")}
        accessibilityState={detail() ? { expanded: props.open } : undefined}
        disabled={!detail() && !file()}
        style={{ width: "100%", height: 26, borderWidth: 0, paddingHorizontal: 3 }}
        onPress={() => {
          if (detail()) props.onToggle();
          else if (file()) props.onOpenLink(file());
        }}
      >
        <View class="min-w-0 flex-1 flex-row items-center gap-2">
          <Icon icon={icon()} size={13} tint={desktopColors.quiet} />
          <Text class={`max-w-[45%] shrink-0 line-clamp-1 text-xs font-medium text-muted-foreground ${tool() ? "font-mono" : ""}`}>
            {title()}
          </Text>
          <Text class="min-w-0 flex-1 line-clamp-1 text-xs text-muted-foreground">{summary()}</Text>
          <If when={status() && tool()?.stage !== "completed"}>
            <Text class="shrink-0 text-xs" style={{ color: warning() ? colors.destructive : desktopColors.quiet }}>{status()}</Text>
          </If>
          <If when={detail()}>
            <Icon icon={props.open ? ChevronDown : ChevronRight} size={12} tint={desktopColors.quiet} />
          </If>
        </View>
      </Button>
    </Collapsible>
  );
}

export function TurnActivity(props: {
  trace: TraceItem[];
  reasoning?: string;
  tools?: Message["tools"];
  metrics?: Message["metrics"];
  live?: boolean;
  interrupted?: boolean;
  open: boolean;
  turn: number;
  onToggle?: () => void;
  onOpenLink: (path: string) => void;
}) {
  const openStep = signal<number | undefined>(undefined);
  const items = computed(() => activityItems(props.trace, props.reasoning ?? "", props.tools ?? [], !!props.interrupted));
  const elapsed = () => (props.metrics?.modelMs ?? 0) + (props.metrics?.toolMs ?? 0);
  const heading = () => {
    if (props.live) return "执行中";
    if (props.interrupted) return "已中断";
    return elapsed() > 0 ? `已完成 · 用时 ${formatDuration(elapsed())}` : "已完成";
  };

  effect(() => {
    props.turn;
    props.open;
    openStep.set(undefined);
  });

  return (
    <If when={items().length || props.interrupted}>
      <Collapsible
        class="min-w-0"
        open={props.open || props.live}
        content={
          <View class="min-w-0 border-t pt-2" style={{ borderColor: desktopColors.rule }}>
            <If when={items().length}>
              <Text class="pb-1 text-xs font-medium text-muted-foreground">{activitySummary(items())}</Text>
            </If>
            <Each of={items()} key={(item) => item.index}>
              {(item) => (
                <ActivityRow item={item()} open={openStep() === item().index}
                  onToggle={() => openStep.set(openStep() === item().index ? undefined : item().index)}
                  onOpenLink={props.onOpenLink} />
              )}
            </Each>
          </View>
        }
      >
        <If when={!props.live && items().length > 0}
          else={<Text class="py-1 text-xs text-muted-foreground">{heading()}</Text>}>
          <Button testID={`turn-process-${props.turn}`} size="sm" variant="ghost"
            accessibilityLabel={`${heading()}，执行过程`}
            accessibilityState={{ expanded: props.open }}
            class="self-start" style={{ borderWidth: 0, paddingHorizontal: 3 }}
            onPress={props.onToggle}>
            <View class="flex-row items-center gap-1.5">
              <Text class="text-xs text-muted-foreground">{heading()}</Text>
              <Icon icon={props.open ? ChevronDown : ChevronRight} size={12} tint={desktopColors.quiet} />
            </View>
          </Button>
        </If>
      </Collapsible>
    </If>
  );
}
