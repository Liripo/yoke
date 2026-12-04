import { Text, View } from "nsh";
import type { Conversation } from "yoke/native";

import { SelectableContent } from "./SelectableContent";
import { colors } from "./shadcn/theme";
import { Button, IconButton } from "./shadcn/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "./shadcn/ui/popover";
import { desktopColors } from "./theme";
import { compactTokens, formatCount, formatTokens } from "./token-usage";

type ContextUsage = Awaited<ReturnType<Conversation["send"]>>["context"];

export function ContextButton(props: {
  usage: ContextUsage;
  hasMessages: boolean;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  canCompact: boolean;
  compacting: boolean;
  compacted: boolean;
  compactionFeedback: string;
  onCompact: () => void;
}) {
  const percent = () => {
    const { usedTokens, windowTokens } = props.usage ?? {};
    return windowTokens && usedTokens !== undefined ? 100 * usedTokens / windowTokens : undefined;
  };
  const reading = () => {
    const used = percent();
    return used === undefined ? undefined : used > 0 && used < 1 ? "<1%" : `${Math.round(used)}%`;
  };
  const label = () => {
    const usage = props.usage;
    if (!usage) return "会话上下文";
    const share = reading();
    return `会话上下文已用 ${share ?? formatTokens(usage.usedTokens)}`;
  };
  const ring = () => {
    const used = percent();
    if (used === undefined) return "none";
    return `conic-gradient(${colors.primary} ${Math.min(used, 100)}%, ${colors.input} 0)`;
  };
  const parts = () => {
    const breakdown = props.usage?.breakdown;
    if (!breakdown) return [];
    return [
      { label: "系统提示词", count: breakdown.systemTokens, color: desktopColors.contextSystem },
      { label: "工具定义", count: breakdown.toolTokens, color: desktopColors.contextTools },
      { label: "对话消息", count: breakdown.messageTokens, color: desktopColors.contextMessages },
    ];
  };
  const total = (usage: NonNullable<ContextUsage>, display: "compact" | "exact" = "compact") => {
    const count = display === "exact" ? formatCount : compactTokens;
    const amount = usage.windowTokens
      ? `${count(usage.usedTokens)} / ${formatTokens(usage.windowTokens, display)}`
      : formatTokens(usage.usedTokens, display);
    return `${usage.estimated ? "≈" : ""}${amount}`;
  };

  return (
    <Popover
      open={props.open}
      onOpenChange={({ open }) => props.onOpenChange(open)}
    >
      <PopoverTrigger>
        <IconButton
          testID="context-usage"
          accessibilityLabel={label()}
          tooltip={label()}
          style={{ flexShrink: 0 }}
        >
          <View
            class="size-4 items-center justify-center rounded-full"
            style={{ backgroundColor: colors.input, backgroundImage: ring() }}
          >
            <View class="size-3 rounded-full bg-card" />
          </View>
        </IconButton>
      </PopoverTrigger>
      <PopoverContent placement="top" align="end" offset={8} width={276} compact>
        <View class="gap-2">
          <If when={props.usage} else={
            <Text class="text-xs text-muted-foreground">{props.hasMessages ? "暂未取得上下文用量。" : "发送消息后查看上下文用量。"}</Text>
          }>
            {(usage) => (
              <>
                <View class="flex-row items-center justify-between gap-2">
                  <Text role="header" class="text-xs font-semibold text-foreground">上下文已用{reading() ? ` ${reading()}` : ""}</Text>
                  <SelectableContent copyLabel="复制上下文用量" copyText={total(usage(), "exact")}>
                    <Text testID="context-usage-count" class="text-xs text-foreground" tooltip={total(usage(), "exact")}>{total(usage())}</Text>
                  </SelectableContent>
                </View>
                <If when={usage().windowTokens || parts().length}>
                  <View class="h-1.5 overflow-hidden rounded-full bg-muted" accessibilityElementsHidden>
                    <View class="h-full flex-row" style={{ width: `${Math.min(percent() ?? 100, 100)}%`, backgroundColor: desktopColors.contextMessages }}>
                      <Each of={parts().filter((part) => part.count > 0)} key={(part) => part.label}>
                        {(part) => <View style={{ flexBasis: 0, flexGrow: part().count, backgroundColor: part().color }} />}
                      </Each>
                    </View>
                  </View>
                </If>
                <Each of={parts()} key={(part) => part.label}>
                  {(part) => (
                    <View class="flex-row items-center justify-between gap-2">
                      <View class="flex-row items-center gap-2">
                        <View class="size-2 rounded-xs" style={{ backgroundColor: part().color }} />
                        <Text class="text-xs text-muted-foreground">{part().label}</Text>
                      </View>
                      <SelectableContent copyLabel="复制数值" copyText={`≈${formatTokens(part().count, "exact")}`}>
                        <Text class="text-xs text-foreground" tooltip={`约 ${formatTokens(part().count, "exact")}`}>≈{formatTokens(part().count)}</Text>
                      </SelectableContent>
                    </View>
                  )}
                </Each>
                <Text class="text-xs text-muted-foreground">
                  {props.compacted ? "压缩后估算" : `最近一次模型回复${parts().length ? " · 分类按文本估算" : ""}`}
                </Text>
              </>
            )}
          </If>
          <If when={props.hasMessages}>
            <Button
              testID="compact-context"
              variant="outline"
              size="sm"
              disabled={!props.canCompact}
              onPress={props.onCompact}
            >
              {props.compacting ? "正在压缩… · Esc 取消" : "立即压缩"}
            </Button>
          </If>
          <If when={props.compactionFeedback}>
            <Text class="text-xs text-muted-foreground">{props.compactionFeedback}</Text>
          </If>
        </View>
      </PopoverContent>
    </Popover>
  );
}
