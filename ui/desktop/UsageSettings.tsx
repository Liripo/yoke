import { computed, signal, Text, View } from "nsh";
import type { Conversation } from "yoke/native";

import { colors } from "./shadcn/theme";
import { Button } from "./shadcn/ui/button";
import { Card } from "./shadcn/ui/card";
import { Segmented, SegmentedItem, SegmentedList } from "./shadcn/ui/segmented";
import { desktopColors } from "./theme";
import { compactTokens, formatCount, formatTokens, hasTokens, tokenFields, tokenTotal } from "./token-usage";

type LoadUsage = Conversation["usageByDay"];
type UsageDay = Awaited<ReturnType<LoadUsage>>[number];
type UsageState = { kind: "loading" } | { kind: "ready"; days: UsageDay[] } | { kind: "error"; message: string };

const activityWeeks = 52;
const daysPerWeek = 7;
const cellGap = 2;
const monthLabelWidth = 28;
const metricOptions = [{ id: "tokens", title: "Token" }, { id: "turns", title: "完成轮数" }] as const;
const activityKeys = ["left", "right", "up", "down"] as const;

const ranges = [
  { days: 1, title: "今天" },
  { days: 7, title: "最近 7 天" },
  { days: 30, title: "最近 30 天" },
];

function dayBoundaries() {
  const today = new Date();
  const weekday = (today.getDay() + daysPerWeek - 1) % daysPerWeek;
  const daysSinceStart = (activityWeeks - 1) * daysPerWeek + weekday;
  return Array.from({ length: daysSinceStart + 2 }, (_, index) =>
    new Date(today.getFullYear(), today.getMonth(), today.getDate() - daysSinceStart + index).getTime()
  );
}

function dateLabel(ms: number) {
  const date = new Date(ms);
  return `${date.getMonth() + 1}/${date.getDate()}`;
}

function sumTokens(days: UsageDay[], field: (typeof tokenFields)[number]["key"]): number | undefined {
  return days.reduce<number | undefined>((total, day) => {
    const count = day.usage[field];
    return count == null ? total : (total ?? 0) + count;
  }, undefined);
}

function ActivityHeatmap(props: { days: UsageDay[] }) {
  const metric = signal<(typeof metricOptions)[number]["id"]>("tokens");
  const selection = signal<number | undefined>(undefined);
  const width = signal(0);
  const cell = () => Math.max(1, Math.floor((width() + cellGap) / activityWeeks) - cellGap);
  const stride = () => cell() + cellGap;
  const count = (day: UsageDay) => metric() === "turns" ? day.turns : tokenTotal(day.usage);
  const peak = computed(() => Math.max(1, ...props.days.map(count)));
  const selected = () => selection() ?? props.days.length - 1;
  const selectedDay = () => props.days[selected()];
  const weeks = computed(() => Array.from({ length: activityWeeks }, (_, week) =>
    props.days.slice(week * daysPerWeek, (week + 1) * daysPerWeek)
  ));
  const months = computed(() => {
    const labels: { startMs: number; offset: number; month: number }[] = [];
    const lastOffset = Math.min(width(), activityWeeks * stride() - cellGap) - monthLabelWidth;
    let nextOffset = lastOffset + monthLabelWidth;
    for (let index = props.days.length - 1; index >= 0; index--) {
      const { startMs } = props.days[index];
      const date = new Date(startMs);
      const offset = Math.min(Math.floor(index / daysPerWeek) * stride(), lastOffset);
      if (date.getDate() === 1 && offset >= 0 && offset + monthLabelWidth <= nextOffset) {
        labels.push({ startMs, offset, month: date.getMonth() + 1 });
        nextOffset = offset;
      }
    }
    return labels.reverse();
  });
  const missing = (day: UsageDay) => day.turns > 0 && !hasTokens(day.usage);
  const showMissing = computed(() => metric() === "tokens" && props.days.some(missing));

  function moveSelection(key: string) {
    const index = selected();
    const weekday = index % daysPerWeek;
    if (key === "ArrowLeft" && index >= daysPerWeek) selection.set(index - daysPerWeek);
    if (key === "ArrowRight" && index + daysPerWeek < props.days.length) selection.set(index + daysPerWeek);
    if (key === "ArrowUp" && weekday > 0) selection.set(index - 1);
    if (key === "ArrowDown" && weekday < daysPerWeek - 1 && index + 1 < props.days.length) selection.set(index + 1);
  }

  return (
    <Card class="px-4 py-3" style={{ gap: 12, borderColor: desktopColors.rule, boxShadow: "none" }}>
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <View class="gap-1">
          <Text role="header" class="text-base font-semibold text-foreground">活动热力图</Text>
          <Text class="text-xs text-muted-foreground">最近 52 周 · 每格一天</Text>
        </View>
        <Segmented value={metric()}>
          <SegmentedList accessibilityLabel="热力图指标" orientation="horizontal">
            <Each of={metricOptions} key={(option) => option.id}>
              {(option) => <SegmentedItem testID={`activity-${option().id}`} value={option().id} onPress={() => metric.set(option().id)}>{option().title}</SegmentedItem>}
            </Each>
          </SegmentedList>
        </Segmented>
      </View>
      <View class="flex-row gap-2">
        <View class="w-3 shrink-0" accessibilityElementsHidden>
          <Each of={[{ row: 0, text: "一" }, { row: 2, text: "三" }, { row: 4, text: "五" }]} key={(label) => label.row}>
            {(label) => <Text class="absolute text-xs text-muted-foreground" style={{ top: label().row * stride() + cell() / 2 - 7 }}>{label().text}</Text>}
          </Each>
        </View>
        <View class="min-w-0 flex-1 gap-1" onLayout={({ bounds }) => width.set(bounds.size.width)}>
          <View testID="usage-heatmap" role="group" focusable captureKeys={activityKeys}
            accessibilityLabel="每日活动" accessibilityHint="使用方向键查看日期"
            onKeyDown={({ key }) => moveSelection(key)}
            class="self-start flex-row rounded-sm"
            style={{ gap: cellGap, height: daysPerWeek * stride() - cellGap }}
            focusVisibleStyle={{ outlineWidth: 2, outlineOffset: 2, outlineColor: desktopColors.focus }}>
            <Each of={weeks()}>
              {(week, column) => (
                <View class="shrink-0" accessibilityElementsHidden style={{ width: cell(), gap: cellGap }}>
                  <Each of={week()} key={(day) => day.startMs}>
                    {(day, row) => {
                      const index = () => column() * daysPerWeek + row();
                      const active = () => index() === selected();
                      const level = () => Math.ceil(4 * Math.sqrt(count(day()) / peak()));
                      return (
                        <View testID={`activity-day-${index()}`} class="rounded-xs"
                          onMouseEnter={() => selection.set(index())}
                          style={{
                            height: cell(),
                            backgroundColor: desktopColors.activity[level()],
                            borderWidth: active() || (metric() === "tokens" && missing(day())) ? 1 : 0,
                            borderColor: active() ? desktopColors.ink : desktopColors.quiet,
                          }} />
                      );
                    }}
                  </Each>
                </View>
              )}
            </Each>
          </View>
          <View class="h-4" accessibilityElementsHidden>
            <Each of={months()} key={(month) => month.startMs}>
              {(month) => <Text class="absolute text-xs text-muted-foreground" style={{ left: month().offset, width: monthLabelWidth }}>{`${month().month}月`}</Text>}
            </Each>
          </View>
        </View>
      </View>
      <View class="min-h-6 flex-row flex-wrap items-center justify-between gap-2">
        <If when={selectedDay()}>
          {(day) => (
            <Text testID="activity-day-detail" accessibilityLiveRegion="polite" class="text-xs text-muted-foreground"
              tooltip={hasTokens(day().usage) ? formatTokens(tokenTotal(day().usage), "exact") : undefined}>
              {new Date(day().startMs).getFullYear()}/{dateLabel(day().startMs)} · {formatCount(day().turns)} 轮
              {hasTokens(day().usage) ? ` · ${formatTokens(tokenTotal(day().usage))}${day().meteredTurns < day().turns ? "（部分记录）" : ""}` : day().turns ? " · 无 token 记录" : ""}
            </Text>
          )}
        </If>
        <View class="shrink-0 flex-row items-center gap-1" accessibilityLabel={showMissing() ? "用量色阶从少到多，描边表示缺记录" : "活动色阶从少到多"}>
          <If when={showMissing()}>
            <View class="h-2 w-2 rounded-xs border" style={{ backgroundColor: desktopColors.activity[0], borderColor: desktopColors.quiet }} />
            <Text class="mr-2 text-xs text-muted-foreground">缺记录</Text>
          </If>
          <Text class="text-xs text-muted-foreground">少</Text>
          <Each of={desktopColors.activity}>
            {(color) => <View class="h-2 w-2 rounded-xs" style={{ backgroundColor: color() }} />}
          </Each>
          <Text class="text-xs text-muted-foreground">多</Text>
        </View>
      </View>
    </Card>
  );
}

function Metric(props: { label: string; count: number | null | undefined; tokens?: boolean }) {
  return (
    <View class="min-w-[94px] flex-1 gap-1">
      <Text class="text-sm text-muted-foreground">{props.label}</Text>
      <Text class="font-mono text-2xl leading-8 font-semibold text-foreground"
        tooltip={props.tokens && props.count != null ? formatTokens(props.count, "exact") : undefined}>
        {props.tokens && props.count != null ? compactTokens(props.count) : formatCount(props.count)}
      </Text>
    </View>
  );
}

function DailyUsage(props: { days: UsageDay[] }) {
  const peak = computed(() => Math.max(1, ...props.days.map(({ usage }) => tokenTotal(usage))));
  const noTokens = () => props.days.every(({ usage }) => !hasTokens(usage));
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
              const label = () => `${dateLabel(day().startMs)} · 输入 ${formatTokens(day().usage.inputTokens, "exact")} · 输出 ${formatTokens(day().usage.outputTokens, "exact")}`;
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
  const history = computed(() => {
    const current = state();
    return current.kind === "ready" ? current.days : [];
  });
  const days = computed(() => history().slice(-range()));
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
        <ActivityHeatmap days={history()} />
        <Segmented class="self-start" value={String(range())}>
          <SegmentedList accessibilityLabel="统计周期" orientation="horizontal">
            <Each of={ranges}>
              {(option) => (
                <SegmentedItem testID={`usage-range-${option().days}`} value={String(option().days)} onPress={() => range.set(option().days)}>
                  {option().title}
                </SegmentedItem>
              )}
            </Each>
          </SegmentedList>
        </Segmented>
        <Card class="px-4" style={{ gap: 16, borderColor: desktopColors.rule, boxShadow: "none" }}>
          <View class="flex-row flex-wrap gap-4">
            <Metric label="完成轮数" count={turns()} />
            <Metric label="输入 token" count={input()} tokens />
            <Metric label="输出 token" count={output()} tokens />
          </View>
          <If when={cached() !== undefined || reasoning() !== undefined}>
            <View class="flex-row flex-wrap gap-x-4 gap-y-1">
              <If when={cached() !== undefined}>
                <Text class="text-sm text-muted-foreground" tooltip={formatTokens(cached(), "exact")}>其中缓存输入 {formatTokens(cached())}</Text>
              </If>
              <If when={reasoning() !== undefined}>
                <Text class="text-sm text-muted-foreground" tooltip={formatTokens(reasoning(), "exact")}>其中思考输出 {formatTokens(reasoning())}</Text>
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
