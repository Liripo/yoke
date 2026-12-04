import { cleanup, Clipboard, computed, effect, signal, Text, View, Scroll } from "nsh";
import { DiffView } from "nsh/base";
import { Menu } from "nsh/desktop";
import type { Conversation } from "yoke/native";

import { colors } from "./shadcn/theme";
import { Button, IconButton } from "./shadcn/ui/button";
import { ArrowLeft, ChevronDown, ChevronRight, File, Icon, X } from "./shadcn/ui/lib/icons";
import type { IconNode } from "./shadcn/ui/lib/icons";
import { desktopColors } from "./theme";

export const GitBranch: IconNode = [
  ["path", { d: "M6 6v12m0-3c0-4 12-1 12-9" }],
  ["circle", { cx: "6", cy: "4", r: "2" }],
  ["circle", { cx: "18", cy: "4", r: "2" }],
  ["circle", { cx: "6", cy: "20", r: "2" }],
];

export const WorkspaceRefresh: IconNode = [
  ["path", { d: "M20 7v5h-5M4 17v-5h5m-4-2a7 7 0 0 1 12-4l3 3M4 15l3 3a7 7 0 0 0 12-4" }],
];

type GitStatus = NonNullable<Awaited<ReturnType<Conversation["gitStatus"]>>>;
type State = { kind: "loading" | "empty" } | { kind: "error"; message: string } | { kind: "ready"; status: GitStatus };

const groupLabels = { staged: "已暂存", unstaged: "未暂存", untracked: "未跟踪" } as const;
type GitGroup = keyof typeof groupLabels;
export type GitSelection = { path: string; group: GitGroup };
type ChangeRow = { path: string; code: string };

function groupChanges(changes: GitStatus["changes"]) {
  const groups: Record<GitGroup, ChangeRow[]> = { staged: [], unstaged: [], untracked: [] };
  for (const { path, status } of changes) {
    if (status === "??") {
      groups.untracked.push({ path, code: "?" });
    } else if (["DD", "AU", "UD", "UA", "DU", "AA", "UU"].includes(status)) {
      groups.unstaged.push({ path, code: "U" });
    } else {
      if (status[0] !== ".") groups.staged.push({ path, code: status[0] });
      if (status[1] !== ".") groups.unstaged.push({ path, code: status[1] });
    }
  }
  return groups;
}

const changeLabels: Record<string, string> = { A: "新增", M: "修改", D: "删除", T: "类型变化", U: "冲突", "?": "新文件" };

function ChangeGroup(props: {
  group: GitGroup;
  changes: ChangeRow[];
  selected?: GitSelection;
  onSelect: (selection: GitSelection) => void;
}) {
  const open = signal(true);
  return (
    <View class="gap-0.5">
      <Button
        testID={`git-group-${props.group}`}
        accessibilityState={{ expanded: open() }}
        accessibilityLabel={`${groupLabels[props.group]}，${props.changes.length} 项`}
        variant="ghost"
        size="sm"
        style={{ justifyContent: "flex-start", paddingHorizontal: 8 }}
        onPress={() => open.update((value) => !value)}
      >
        <Icon icon={open() ? ChevronDown : ChevronRight} size={12} tint={desktopColors.quiet} />
        <Text class="flex-1 text-xs font-semibold" style={{ color: desktopColors.quiet }}>{groupLabels[props.group]}</Text>
        <Text class="shrink-0 font-mono text-xs" style={{ color: desktopColors.quiet }}>{props.changes.length}</Text>
      </Button>
      <If when={open()}>
        <Each of={props.changes} key={(item) => item.path}>
          {(item) => {
            const separator = () => item().path.lastIndexOf("/");
            const selected = () => props.selected?.group === props.group && props.selected.path === item().path;
            return (
              <Button
                testID={`git-file-${props.group}-${item().path}`}
                variant="ghost"
                size="sm"
                selected={selected()}
                accessibilityLabel={`${item().path}，${groupLabels[props.group]}，${changeLabels[item().code] ?? item().code}`}
                tooltip={item().path}
                style={{ height: separator() < 0 ? 30 : 39, borderWidth: 0, paddingHorizontal: 9, backgroundColor: selected() ? desktopColors.selected : "transparent" }}
                onPress={() => props.onSelect({ group: props.group, path: item().path })}
                onContextMenu={({ pagePosition }) => {
                  const { path } = item();
                  void Menu.popup([
                    { label: "查看差异", onSelect: () => props.onSelect({ group: props.group, path }) },
                    { label: "复制路径", onSelect: () => { void Clipboard.writeText(path); } },
                  ], pagePosition);
                }}
              >
                <Icon icon={File} size={14} tint={desktopColors.quiet} />
                <View class="min-w-0 flex-1">
                  <Text class="truncate text-sm text-foreground">{item().path.slice(separator() + 1)}</Text>
                  <If when={separator() >= 0}>
                    <Text class="truncate text-xs text-muted-foreground">{item().path.slice(0, separator())}</Text>
                  </If>
                </View>
                <Text class="shrink-0 font-mono text-xs" style={{ color: item().code === "?" || item().code === "A" ? colors.success : item().code === "D" || item().code === "U" ? colors.destructive : desktopColors.quiet }}>{item().code}</Text>
              </Button>
            );
          }}
        </Each>
      </If>
    </View>
  );
}

export function GitPane(props: {
  projectPath: string;
  running: boolean;
  active?: boolean;
  load: Conversation["gitStatus"];
  selected?: GitSelection;
  onSelect: (selection: GitSelection) => void;
  onRefresh: () => void;
}) {
  const state = signal<State>({ kind: "loading" });
  const refresh = signal(0);
  let currentPath = "";
  const status = () => {
    const current = state();
    return current.kind === "ready" ? current.status : undefined;
  };
  const error = () => {
    const current = state();
    return current.kind === "error" ? current.message : undefined;
  };
  const groups = computed(() => groupChanges(status()?.changes ?? []));

  effect(() => {
    const path = props.projectPath;
    const running = props.running;
    refresh();
    let current = true;
    cleanup(() => { current = false; });
    if (!path) {
      currentPath = "";
      state.set({ kind: "empty" });
      return;
    }
    if (path !== currentPath) {
      currentPath = path;
      state.set({ kind: "loading" });
    }
    if (running || props.active === false) return;
    void props.load().then((value) => {
      if (current) state.set(value ? { kind: "ready", status: value } : { kind: "empty" });
    }, (err) => {
      if (current) state.set({ kind: "error", message: String(err) });
    });
  });

  return (
    <View
      testID="git-pane"
      accessibilityLabel="Git 变更"
      class="min-h-0 min-w-0 flex-1"
    >
      <View class="min-w-0 shrink-0 flex-row items-center gap-2 border-b px-3 py-2" style={{ borderColor: desktopColors.rule, backgroundColor: desktopColors.sidebar }}>
        <Icon icon={GitBranch} size={15} tint={desktopColors.quiet} />
        <View class="min-w-0 flex-1">
          <Text role="header" class="truncate text-xs font-semibold text-foreground" tooltip={status()?.branch}>{status()?.branch || "工作区变更"}</Text>
          <If when={status()}>
            {(repo) => <Text class="text-xs text-muted-foreground">{repo().total ? `${repo().total} 项变更` : "工作区干净"}</Text>}
          </If>
        </View>
        <IconButton testID="workspace-refresh-git" size="sm" icon={WorkspaceRefresh} accessibilityLabel="刷新 Git 状态" tooltip="刷新 Git 状态" disabled={props.running} onPress={() => { refresh.update((n) => n + 1); props.onRefresh(); }} />
      </View>
      <If when={state().kind === "loading"}><Text class="px-4 py-4 text-sm text-muted-foreground" accessibilityLiveRegion="polite">正在读取 Git…</Text></If>
      <If when={state().kind === "empty"}><Text class="px-4 py-4 text-sm text-muted-foreground">{props.projectPath ? "当前项目不在 Git 仓库中。" : "打开项目后即可查看 Git 变更。"}</Text></If>
      <If when={error()}>{(message) => <Text role="alert" class="px-4 py-4 text-sm text-destructive">{message()}</Text>}</If>
      <If when={status()}>
        {(repo) => (
          <Scroll class="min-h-0 flex-1" contentClass="gap-2 px-2 py-2">
            <Each of={["staged", "unstaged", "untracked"] as const}>
              {(group) => (
                <If when={groups()[group()].length > 0}>
                  <ChangeGroup group={group()} changes={groups()[group()]} selected={props.selected} onSelect={props.onSelect} />
                </If>
              )}
            </Each>
            <If when={repo().total > repo().changes.length}>
              <Text class="px-4 py-2 text-xs text-muted-foreground">另有 {repo().total - repo().changes.length} 项变更</Text>
            </If>
          </Scroll>
        )}
      </If>
    </View>
  );
}

type PatchState = { kind: "loading" } | { kind: "error"; message: string } | { kind: "ready"; value: Awaited<ReturnType<Conversation["gitDiff"]>> };

export function GitDiffView(props: {
  selection: GitSelection;
  revision: number;
  compact: boolean;
  load: Conversation["gitDiff"];
  onClose: () => void;
}) {
  const state = signal<PatchState>({ kind: "loading" });
  const stats = signal<{ added: number; deleted: number } | undefined>(undefined);
  const result = () => { const current = state(); return current.kind === "ready" ? current.value : undefined; };
  const message = () => { const current = state(); return current.kind === "error" ? current.message : undefined; };

  effect(() => {
    const { path, group } = props.selection;
    props.revision;
    let current = true;
    cleanup(() => { current = false; });
    state.set({ kind: "loading" });
    stats.set(undefined);
    void props.load(path, group).then((value) => {
      if (current) state.set({ kind: "ready", value });
    }, (error) => {
      if (current) state.set({ kind: "error", message: String(error) });
    });
  });

  return (
    <View testID="git-diff-view" class="min-h-0 min-w-0 flex-1" style={{ backgroundColor: desktopColors.paper }}>
      <View class="min-w-0 shrink-0 flex-row items-center gap-2 border-b px-2.5 py-2" style={{ borderColor: desktopColors.rule, backgroundColor: desktopColors.sidebar }}>
        <If when={props.compact}>
          <IconButton icon={ArrowLeft} size="sm" accessibilityLabel="返回变更列表" tooltip="返回变更列表" onPress={props.onClose} />
        </If>
        <View class="min-w-0 flex-1">
          <Text role="header" class="truncate text-sm font-semibold text-foreground" tooltip={props.selection.path}>{props.selection.path}</Text>
          <Text class="text-xs text-muted-foreground">{groupLabels[props.selection.group]}</Text>
        </View>
        <If when={stats()}>
          {(value) => <Text class="shrink-0 font-mono text-xs text-muted-foreground">+{value().added} −{value().deleted}</Text>}
        </If>
        <If when={!props.compact}>
          <IconButton icon={X} size="sm" accessibilityLabel="关闭差异预览" tooltip="关闭差异预览" onPress={props.onClose} />
        </If>
      </View>
      <If when={state().kind === "loading"}>
        <Text class="p-5 text-sm text-muted-foreground" accessibilityLiveRegion="polite">正在读取文件变更…</Text>
      </If>
      <If when={message()}>
        {(error) => <Text role="alert" class="p-5 text-sm text-destructive">{error()}</Text>}
      </If>
      <If when={result()?.notice}>
        {(notice) => <Text class="px-5 py-3 text-sm text-muted-foreground">{notice()}</Text>}
      </If>
      <If when={result()?.patch}>
        {(patch) => (
          <DiffView patch={patch()} layout="unified" indicators="classic" softWrap class="min-h-0 flex-1"
            onStatsChange={({ stats: next }) => stats.set(next)} />
        )}
      </If>
    </View>
  );
}
