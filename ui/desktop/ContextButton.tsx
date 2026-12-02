import { Text, View } from "nsh";
import type { Conversation } from "yoke/native";

import { colors } from "./shadcn/theme";
import { IconButton } from "./shadcn/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "./shadcn/ui/popover";

type ContextUsage = Awaited<ReturnType<Conversation["send"]>>["context"];

export function ContextButton(props: {
  usage: ContextUsage;
  hasMessages: boolean;
  open: boolean;
  onOpenChange: (open: boolean) => void;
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
    return share ? `会话上下文已用 ${share}` : `会话上下文已用 ${usage.usedTokens} token`;
  };
  const ring = () => {
    const used = percent();
    if (used === undefined) return "none";
    return `conic-gradient(${colors.primary} ${Math.min(used, 100)}%, ${colors.input} 0)`;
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
      <PopoverContent placement="top" align="end" offset={8} width={216} compact>
        <View class="gap-2">
          <View class="flex-row items-center justify-between gap-3">
            <Text class="text-xs font-semibold text-foreground">会话上下文</Text>
            <Text class="text-xs font-semibold text-primary">{reading()}</Text>
          </View>
          <Text class="text-xs text-muted-foreground" testID="context-usage-count">
            {props.usage
              ? `${props.usage.usedTokens.toLocaleString()}${props.usage.windowTokens
                  ? ` / ${props.usage.windowTokens.toLocaleString()}`
                  : ""} token`
              : props.hasMessages ? "暂未取得会话用量。" : "发送消息后查看用量。"}
          </Text>
        </View>
      </PopoverContent>
    </Popover>
  );
}
