import type { Conversation } from "yoke/native";

export type TurnUsage = NonNullable<Awaited<ReturnType<Conversation["send"]>>["usage"]>;

export const tokenFields = [
  { key: "inputTokens", label: "输入" },
  { key: "outputTokens", label: "输出" },
  { key: "cachedInputTokens", label: "缓存输入" },
  { key: "reasoningTokens", label: "思考输出" },
] as const;

export function formatCount(count: number | null | undefined) {
  return count == null ? "—" : count.toLocaleString();
}

export function compactTokens(count: number) {
  if (count < 1_000) return String(count);
  const [unit, suffix]: [number, string] = count >= 1_000_000_000 ? [1_000_000_000, "B"]
    : count >= 1_000_000 ? [1_000_000, "M"] : [1_000, "K"];
  const precision = count < unit * 10 ? 100 : 10;
  return `${Math.floor(count / (unit / precision)) / precision}${suffix}`;
}

export function formatTokens(count: number | null | undefined, display: "exact" | "compact" = "compact") {
  return count == null ? "—" : `${display === "compact" ? compactTokens(count) : formatCount(count)} token`;
}

export function tokenTotal(usage: Pick<TurnUsage, "inputTokens" | "outputTokens">) {
  return (usage.inputTokens ?? 0) + (usage.outputTokens ?? 0);
}

export function hasTokens(usage: Pick<TurnUsage, "inputTokens" | "outputTokens">) {
  return usage.inputTokens != null || usage.outputTokens != null;
}
