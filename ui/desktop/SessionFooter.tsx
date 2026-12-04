import { Text, View } from "nsh";

import { SelectableContent } from "./SelectableContent";
import { Button } from "./shadcn/ui/button";
import { Clock, Icon, type IconNode } from "./shadcn/ui/lib/icons";
import { Popover, PopoverContent, PopoverTrigger } from "./shadcn/ui/popover";
import { desktopColors } from "./theme";
import { compactTokens, formatTokens, hasTokens, tokenFields, tokenTotal, type TurnUsage } from "./token-usage";
import type { Message } from "./Transcript";

type UsageCounters = Pick<TurnUsage, (typeof tokenFields)[number]["key"]>;
type Metrics = NonNullable<Message["metrics"]>;
export type StatsPopover = "session-stats" | "session-usage";

const UsageIcon: IconNode = [
  ["ellipse", { cx: "12", cy: "5", rx: "8", ry: "3" }],
  ["path", { d: "M4 5v14a8 3 0 0 0 16 0V5M4 12a8 3 0 0 0 16 0" }],
];

export function sessionStats(messages: Message[]) {
  let turns = 0;
  let measuredTurns = 0;
  let partial = false;
  let context: Message["context"];
  const usage: UsageCounters = {};
  const metrics: Metrics = {
    steps: 0, modelMs: 0, toolMs: 0, ttftMs: 0, ttftSteps: 0,
    decodeMs: 0, decodeTokens: 0, cacheInputTokens: 0, cacheReadTokens: 0,
  };
  const metricKeys = Object.keys(metrics).filter((key): key is keyof Metrics => key in metrics);
  for (const message of messages) {
    if (message.reply == null) continue;
    turns++;
    context = message.context;
    const sample = message.usage;
    if (sample?.inputTokens == null || sample.outputTokens == null || sample.partial) partial = true;
    if (sample) {
      for (const { key } of tokenFields) {
        const count = sample[key];
        if (count != null) usage[key] = (usage[key] ?? 0) + count;
      }
    }
    const recorded = message.metrics;
    if (recorded) {
      measuredTurns++;
      for (const key of metricKeys) metrics[key] += recorded[key];
    }
  }
  return { turns, measuredTurns, metrics, usage, partial, context };
}

function Row(props: { label: string; value: string; exact?: string; heading?: boolean }) {
  return (
    <View class="flex-row items-center justify-between gap-3">
      <Text role={props.heading ? "header" : undefined}
        class={`shrink text-xs ${props.heading ? "font-semibold text-foreground" : "text-muted-foreground"}`}>
        {props.label}
      </Text>
      <SelectableContent class="shrink-0" copyLabel="复制数值" copyText={props.exact ?? props.value}>
        <Text class="text-xs text-foreground" tooltip={props.exact === props.value ? undefined : props.exact}>{props.value}</Text>
      </SelectableContent>
    </View>
  );
}

function UsageRows(props: { usage: UsageCounters }) {
  return (
    <Each of={tokenFields} key={(field) => field.key}>
      {(field) => (
        <If when={props.usage[field().key] != null}>
          <Row label={field().label} value={formatTokens(props.usage[field().key])}
            exact={formatTokens(props.usage[field().key], "exact")} />
        </If>
      )}
    </Each>
  );
}

export function formatDuration(ms: number) {
  if (ms < 1_000) return `${Math.round(ms)} 毫秒`;
  if (ms < 60_000) return `${(ms / 1_000).toFixed(1).replace(/\.0$/, "")} 秒`;
  const seconds = Math.round(ms / 1_000);
  return `${Math.floor(seconds / 60)} 分 ${seconds % 60} 秒`;
}

export function SessionFooter(props: {
  stats: ReturnType<typeof sessionStats>;
  open: StatsPopover | undefined;
  onOpenChange: (popover: StatsPopover, open: boolean) => void;
}) {
  const timing = () => props.stats.metrics;
  const speed = () => {
    const { decodeMs, decodeTokens } = timing();
    if (decodeMs <= 0 || decodeTokens <= 0) return undefined;
    const rate = decodeTokens * 1_000 / decodeMs;
    return `${rate < 0.1 ? "<0.1" : rate >= 1_000 ? compactTokens(rate) : rate.toLocaleString(undefined, { maximumFractionDigits: 1 })} token/s`;
  };
  const steps = () => props.stats.measuredTurns === props.stats.turns ? "" : "≥";
  const counts = () => [
    `${props.stats.turns} 轮`, timing().steps ? `${steps()}${timing().steps} 步` : undefined,
  ].filter(Boolean).join(" ");
  const cache = () => timing().cacheInputTokens > 0
    ? `${Math.round(100 * timing().cacheReadTokens / timing().cacheInputTokens)}%`
    : undefined;
  const total = (display: "exact" | "compact") => `${props.stats.partial ? "≥" : ""}${formatTokens(tokenTotal(props.stats.usage), display)}`;

  return (
    <If when={props.stats.turns > 0}>
      <View testID="session-footer" class="min-w-0 flex-row flex-wrap items-center gap-x-2 gap-y-1">
        <Popover open={props.open === "session-stats"} onOpenChange={({ open }) => props.onOpenChange("session-stats", open)}>
          <PopoverTrigger>
            <Button testID="session-stats" accessibilityLabel="会话统计" variant="ghost" size="sm" icon={Clock}>
              <Text class="text-xs text-muted-foreground">{counts()}{speed() ? ` · ${speed()}` : ""}</Text>
            </Button>
          </PopoverTrigger>
          <PopoverContent placement="top" align="start" offset={6} width={272} compact>
            <View class="gap-2">
              <Row label="会话统计" value={counts()} heading />
              <View class="h-px" style={{ backgroundColor: desktopColors.rule }} />
              <If when={timing().steps > 0}>
                <Row label="模型用时" value={formatDuration(timing().modelMs)} />
                <Row label="工具运行用时" value={formatDuration(timing().toolMs)} />
                <If when={timing().ttftSteps > 0}>
                  <Row label="平均首 token 延迟" value={formatDuration(timing().ttftMs / timing().ttftSteps)} />
                </If>
                <If when={speed()}>{(value) => <Row label="输出速度" value={value()} />}</If>
              </If>
              <If when={props.stats.measuredTurns < props.stats.turns}>
                <Text class="text-xs text-muted-foreground">{props.stats.turns - props.stats.measuredTurns} 轮没有计时记录。</Text>
              </If>
            </View>
          </PopoverContent>
        </Popover>
        <If when={hasTokens(props.stats.usage)}>
          <Popover open={props.open === "session-usage"} onOpenChange={({ open }) => props.onOpenChange("session-usage", open)}>
            <PopoverTrigger>
              <Button testID="session-token-usage" accessibilityLabel="会话累计用量" variant="ghost" size="sm" icon={UsageIcon}>
                <Text class="text-xs text-muted-foreground">{total("compact")}{cache() ? ` · 缓存命中 ${cache()}` : ""}</Text>
              </Button>
            </PopoverTrigger>
            <PopoverContent placement="top" align="start" offset={6} width={252} compact>
              <View class="gap-2">
                <Row label="会话累计用量" value={total("compact")} exact={total("exact")} heading />
                <View class="h-px" style={{ backgroundColor: desktopColors.rule }} />
                <UsageRows usage={props.stats.usage} />
                <If when={cache()}>{(value) => <Row label="缓存命中率" value={value()} />}</If>
                <If when={cache() && timing().cacheInputTokens < (props.stats.usage.inputTokens ?? 0)}>
                  <Text class="text-xs text-muted-foreground">缓存统计覆盖 {formatTokens(timing().cacheInputTokens)} 输入用量。</Text>
                </If>
                <If when={props.stats.partial}><Text class="text-xs text-muted-foreground">累计值为已记录的用量。</Text></If>
              </View>
            </PopoverContent>
          </Popover>
        </If>
      </View>
    </If>
  );
}

export function TurnUsageDetails(props: { usage: TurnUsage }) {
  const label = () => hasTokens(props.usage)
    ? `用量 ${props.usage.partial || props.usage.inputTokens == null || props.usage.outputTokens == null ? "≥" : ""}${formatTokens(tokenTotal(props.usage), "compact")}`
    : "用量详情";
  return (
    <Popover>
      <PopoverTrigger>
        <Button variant="ghost" size="sm" testID="turn-usage" accessibilityLabel="本轮用量" icon={UsageIcon}>
          <Text class="text-xs text-muted-foreground">{label()}</Text>
        </Button>
      </PopoverTrigger>
      <PopoverContent placement="top" align="start" offset={6} width={218} compact>
        <View class="gap-2">
          <Text role="header" class="text-sm font-semibold text-foreground">本轮用量</Text>
          <UsageRows usage={props.usage} />
        </View>
      </PopoverContent>
    </Popover>
  );
}
