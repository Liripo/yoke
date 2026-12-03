import { computed, signal, Text, View } from "nsh";
import type { Conversation } from "yoke/native";

import { colors } from "./shadcn/theme";
import { Button } from "./shadcn/ui/button";
import { Card } from "./shadcn/ui/card";
import { Popover, PopoverContent, PopoverTrigger } from "./shadcn/ui/popover";
import { Segmented, SegmentedItem, SegmentedList } from "./shadcn/ui/segmented";
import { desktopColors } from "./theme";

type LoadUsage = Conversation["usageByDay"];
type UsageDay = Awaited<ReturnType<LoadUsage>>[number];
type TurnUsage = UsageDay["usage"];
type UsageState = { kind: "loading" } | { kind: "ready"; days: UsageDay[] } | { kind: "error"; message: string };

const ranges = [
  { days: 1, title: "今天" },
  { days: 7, title: "最近 7 天" },
  { days: 30, title: "最近 30 天" },
];

const tokenFields = [
  { key: "inputTokens", label: "输入 token" },
  { key: "outputTokens", label: "输出 token" },
  { key: "cachedInputTokens", label: "缓存输入 token" },
  { key: "reasoningTokens", label: "思考 token" },
] as const;

function dayBoundaries() {
  const today = new Date();
  return Array.from({ length: 31 }, (_, index) =>
    new Date(today.getFullYear(), today.getMonth(), today.getDate() + index - 29).getTime()
  );
}

function formatCount(count: number | null | undefined) {
  return count == null ? "—" : count.toLocaleString();
}

function dateLabel(ms: number) {
  const date = new Date(ms);
  return `${date.getMonth() + 1}/${date.getDate()}`;
}

function sumTokens(days: UsageDay[], field: keyof TurnUsage): number | undefined {
  return days.reduce<number | undefined>((total, day) => {
    const count = day.usage[field];
    return count == null ? total : (total ?? 0) + count;
  }, undefined);
}

function tokenTotal(usage: TurnUsage) {
  return (usage.inputTokens ?? 0) + (usage.outputTokens ?? 0);
}

function Metric(props: { label: string; count: number | null | undefined }) {
  return (
    <View class="min-w-[94px] flex-1 gap-1">
      <Text class="text-sm text-muted-foreground">{props.label}</Text>
      <Text class="font-mono text-2xl leading-8 font-semibold text-foreground">{formatCount(props.count)}</Text>
    </View>
  );
}

function DailyUsage(props: { days: UsageDay[] }) {
  const peak = computed(() => Math.max(1, ...props.days.map(({ usage }) => tokenTotal(usage))));
  const noTokens = () => props.days.every(({ usage }) => usage.inputTokens == null && usage.outputTokens == null);
  const dateMarks = computed(() => [...new Set([
    props.days[0]?.startMs, props.days[Math.floor(props.days.length / 2)]?.startMs, props.days.at(-1)?.startMs,
  ])].filter((day) => day !== undefined));

  return (
    <View class="gap-3">
      <Text role="header" class="text-lg font-semibold text-foreground">每日 token 用量</Text>
      <If when={!noTokens()} else={
        <Text class="text-sm leading-6 text-muted-foreground">这段时间还没有 token 记录。</Text>
      }>
        <View class="h-24 flex-row items-end gap-1 border-b" style={{ borderColor: colors.line }} accessibilityLabel="每日已记录的输入和输出 token">
          <Each of={props.days} key={(day) => day.startMs}>
            {(day) => {
              const label = () => `${dateLabel(day().startMs)} · 输入 ${formatCount(day().usage.inputTokens)} · 输出 ${formatCount(day().usage.outputTokens)}`;
              return (
                <View
                  class="h-full min-w-0 flex-1 items-center justify-end"
                  tooltip={label()}
                  accessibilityLabel={label()}
                >
                  <View
                    class="w-full rounded-t-sm bg-primary"
                    style={{ height: 92 * tokenTotal(day().usage) / peak(), maxWidth: 44 }}
                  />
                </View>
              );
            }}
          </Each>
        </View>
        <View class="flex-row justify-between">
          <Each of={dateMarks()}>{(day) => <Text class="text-sm text-muted-foreground">{dateLabel(day())}</Text>}</Each>
        </View>
      </If>
    </View>
  );
}

export function UsageSettings(props: { load: LoadUsage }) {
  const range = signal(7);
  const state = signal<UsageState>({ kind: "loading" });
  const days = computed(() => {
    const current = state();
    return current.kind === "ready" ? current.days.slice(-range()) : [];
  });
  const turns = computed(() => days().reduce((total, day) => total + day.turns, 0));
  const metered = computed(() => days().reduce((total, day) => total + day.meteredTurns, 0));
  const input = computed(() => sumTokens(days(), "inputTokens"));
  const output = computed(() => sumTokens(days(), "outputTokens"));
  const cached = computed(() => sumTokens(days(), "cachedInputTokens"));
  const reasoning = computed(() => sumTokens(days(), "reasoningTokens"));
  const error = () => {
    const current = state();
    return current.kind === "error" ? current.message : undefined;
  };

  async function refresh() {
    state.set({ kind: "loading" });
    try {
      state.set({ kind: "ready", days: await props.load(dayBoundaries()) });
    } catch (error: unknown) {
      state.set({ kind: "error", message: error instanceof Error ? error.message : String(error) });
    }
  }
  void refresh();

  return (
    <View class="gap-5">
      <Segmented class="self-start" value={String(range())}>
        <SegmentedList accessibilityLabel="统计周期" orientation="horizontal">
          <Each of={ranges}>
            {(option) => (
              <SegmentedItem
                testID={`usage-range-${option().days}`}
                value={String(option().days)}
                onPress={() => range.set(option().days)}
              >
                {option().title}
              </SegmentedItem>
            )}
          </Each>
        </SegmentedList>
      </Segmented>
      <If when={state().kind === "loading"}>
        <Text accessibilityLiveRegion="polite" class="text-sm text-muted-foreground">正在读取用量…</Text>
      </If>
      <If when={error()}>
        {(message) => (
          <View class="items-start gap-2">
            <Text role="alert" class="text-sm text-destructive">{message()}</Text>
            <Button size="lg" variant="outline" onPress={() => { void refresh(); }}>重试</Button>
          </View>
        )}
      </If>
      <If when={state().kind === "ready"}>
        <Card class="px-4" style={{ gap: 16, borderColor: desktopColors.rule, boxShadow: "none" }}>
          <View class="flex-row flex-wrap gap-4">
            <Metric label="完成轮数" count={turns()} />
            <Metric label="输入 token" count={input()} />
            <Metric label="输出 token" count={output()} />
          </View>
          <If when={cached() !== undefined || reasoning() !== undefined}>
            <View class="flex-row flex-wrap gap-x-4 gap-y-1">
              <If when={cached() !== undefined}>
                <Text class="text-sm text-muted-foreground">其中缓存输入 {formatCount(cached())}</Text>
              </If>
              <If when={reasoning() !== undefined}>
                <Text class="text-sm text-muted-foreground">其中思考输出 {formatCount(reasoning())}</Text>
              </If>
            </View>
          </If>
          <If when={turns() > 0 && metered() < turns()}>
            <Text class="text-sm leading-5 text-muted-foreground">
              {turns() - metered()} 轮缺少完整 token 记录，合计只包含已有数据。
            </Text>
          </If>
        </Card>
        <DailyUsage days={days()} />
        <Text class="text-sm leading-5 text-muted-foreground">
          来自本机保留的桌面和 TUI 会话。按当地日期统计。
        </Text>
      </If>
    </View>
  );
}

export function TurnUsageDetails(props: { usage: TurnUsage }) {
  const tokens = () => props.usage.inputTokens != null && props.usage.outputTokens != null
    ? `${formatCount(tokenTotal(props.usage))} token`
    : "用量详情";
  return (
    <View class="self-start">
      <Popover>
        <PopoverTrigger>
          <Button variant="ghost" size="sm" testID="turn-usage" accessibilityLabel="本轮用量">{tokens()}</Button>
        </PopoverTrigger>
        <PopoverContent placement="top" align="start" offset={6} width={218} compact>
          <View class="gap-2">
            <Text class="text-sm font-semibold" style={{ color: colors.foreground }}>本轮用量</Text>
            <Each of={tokenFields}>
              {(field) => (
                <If when={props.usage[field().key] != null}>
                  <View class="flex-row justify-between gap-2">
                    <Text class="text-xs text-muted-foreground">{field().label}</Text>
                    <Text class="text-xs text-foreground">{formatCount(props.usage[field().key])}</Text>
                  </View>
                </If>
              )}
            </Each>
          </View>
        </PopoverContent>
      </Popover>
    </View>
  );
}
