import { batch, cleanup, Clipboard, computed, effect, List, Scroll, signal, Text, View } from "nsh";
import { Editor } from "nsh/base";
import type { EditorRef } from "nsh/base";
import { Menu } from "nsh/desktop";
import type { Conversation } from "yoke/native";

import { GitBranch, GitDiffView, GitPane, WorkspaceRefresh } from "./GitPane";
import type { GitSelection } from "./GitPane";
import { searchWithGoogle, SelectableContent } from "./SelectableContent";
import { WebPreview } from "./WebPreview";
import type { WorkspaceFileTarget } from "./workspace-links";
import { colors } from "./shadcn/theme";
import { Button, IconButton } from "./shadcn/ui/button";
import { Input } from "./shadcn/ui/input";
import { ArrowLeft, Check, ChevronDown, ChevronRight, Copy, File, Folder, FolderOpen, Globe, Icon, X } from "./shadcn/ui/lib/icons";
import { Segmented, SegmentedItem, SegmentedList } from "./shadcn/ui/segmented";
import { Tabs, TabsList, TabsTrigger, TabTitle } from "./shadcn/ui/tabs";
import { TextView } from "./shadcn/ui/text-view";
import { desktopColors } from "./theme";

export type WorkspaceTab = "files" | "changes" | "web";

type WorkspaceListing = Awaited<ReturnType<Conversation["workspaceFiles"]>>;
type WorkspaceEntry = WorkspaceListing["entries"][number];
type FileContents = Awaited<ReturnType<Conversation["workspaceFilePreview"]>>;
type GitStatus = NonNullable<Awaited<ReturnType<Conversation["gitStatus"]>>>;

type DirectoryState = { kind: "loading" } | { kind: "error"; message: string } | { kind: "ready"; listing: WorkspaceListing };
type TreeRow = { key: string; depth: number } & ({ entry: WorkspaceEntry } | { notice: string; retry?: string });

const changeLabels: Record<string, string> = {
  A: "新增", D: "删除", M: "修改", R: "重命名", T: "类型变化", U: "未跟踪", "!": "冲突",
};

function leaf(path: string) {
  return path.slice(path.lastIndexOf("/") + 1);
}

function ancestorDirectories(path: string) {
  const parts = path.split("/");
  return parts.slice(0, -1).map((_, index) => parts.slice(0, index + 1).join("/"));
}

function fileChanges(status?: GitStatus | null) {
  const files = new Map<string, { code: string; selection: GitSelection }>();
  const directories = new Set<string>();
  if (status) {
    for (const { path, status: code } of status.changes) {
      if (!path.startsWith(status.projectPrefix)) continue;
      const relative = path.slice(status.projectPrefix.length);
      if (!relative) continue;
      const conflict = ["DD", "AU", "UD", "UA", "DU", "AA", "UU"].includes(code);
      const group = code === "??" ? "untracked" : conflict || code[1] !== "." ? "unstaged" : "staged";
      const mark = code === "??" ? "U" : conflict ? "!" : group === "staged" ? code[0] : code[1];
      files.set(relative, { code: mark, selection: { path, group } });
      for (const directory of ancestorDirectories(relative)) directories.add(directory);
    }
  }
  return { files, directories };
}

function SidebarEmpty(props: { label: string }) {
  return <Text class="px-3 py-3 text-xs text-muted-foreground" accessibilityLiveRegion="polite">{props.label}</Text>;
}

function FilePreview(props: {
  path: string;
  line?: number;
  compact: boolean;
  revision: number;
  load: Conversation["workspaceFilePreview"];
  onClose: () => void;
}) {
  const contents = signal<FileContents | undefined>(undefined);
  const error = signal("");
  const copied = signal<"yes" | "failed" | undefined>(undefined);
  const previewMarkdown = signal(true);
  const markdown = () => /\.(md|markdown)$/i.test(props.path) && contents()?.kind === "text";
  let editor: EditorRef | undefined;

  effect(() => {
    props.path;
    const line = props.line;
    previewMarkdown.set(line === undefined);
    if (line !== undefined) editor?.goToLine(line - 1);
  });

  effect(() => {
    const path = props.path;
    props.revision;
    let current = true;
    cleanup(() => { current = false; });
    editor = undefined;
    batch(() => { contents.set(undefined); error.set(""); copied.set(undefined); });
    void props.load(path).then((value) => {
      if (current) contents.set(value);
    }, (reason) => {
      if (current) error.set(String(reason));
    });
  });

  async function copyPath() {
    const path = props.path;
    try {
      const result = await Clipboard.writeText(path);
      if (props.path === path) copied.set(result === "failed" ? "failed" : "yes");
    } catch {
      if (props.path === path) copied.set("failed");
    }
  }

  async function previewMenu(x: number, y: number) {
    const preview = editor;
    if (!preview) return;
    const selected = await preview.selectedText();
    if (preview !== editor) return;
    await Menu.popup([
      { label: "复制", disabled: !selected, onSelect: () => preview.run("copy") },
      { label: "全选", onSelect: () => preview.run("selectAll") },
      { label: "复制相对路径", onSelect: () => { void copyPath(); } },
      !!selected.trim() && { label: "用 Google 搜索", onSelect: () => searchWithGoogle(selected) },
    ], { x, y });
  }

  return (
    <View testID="workspace-file-preview" class="min-h-0 min-w-0 flex-1">
      <View class="min-w-0 shrink-0 flex-row items-center gap-2 border-b px-2.5 py-2" style={{ borderColor: desktopColors.rule, backgroundColor: desktopColors.sidebar }}>
        <If when={props.compact}>
          <IconButton testID="workspace-back-to-files" icon={ArrowLeft} size="sm" accessibilityLabel="返回文件列表" tooltip="返回文件列表" onPress={props.onClose} />
        </If>
        <View class="min-w-0 flex-1">
          <Text role="header" class="truncate text-sm font-semibold text-foreground" tooltip={props.path}>{leaf(props.path)}</Text>
          <If when={leaf(props.path) !== props.path}>
            <Text class="truncate text-xs text-muted-foreground" tooltip={props.path}>{props.path}</Text>
          </If>
        </View>
        <IconButton size="sm" icon={copied() === "yes" ? Check : Copy} accessibilityLabel="复制文件相对路径" tooltip={copied() === "yes" ? "已复制相对路径" : "复制文件相对路径"} onPress={() => { void copyPath(); }} />
        <If when={!props.compact}>
          <IconButton icon={X} size="sm" accessibilityLabel="关闭文件预览" tooltip="关闭文件预览" onPress={props.onClose} />
        </If>
      </View>
      <If when={markdown()}>
        <View class="shrink-0 self-start px-3 pt-2">
          <Segmented value={previewMarkdown() ? "preview" : "source"}>
            <SegmentedList accessibilityLabel="Markdown 显示方式" orientation="horizontal">
              <SegmentedItem testID="markdown-rendered" value="preview" onPress={() => previewMarkdown.set(true)}>预览</SegmentedItem>
              <SegmentedItem testID="markdown-source" value="source" onPress={() => previewMarkdown.set(false)}>源码</SegmentedItem>
            </SegmentedList>
          </Segmented>
        </View>
      </If>
      <If when={error()}>
        <Text role="alert" class="px-4 py-3 text-sm text-destructive">{error()}</Text>
      </If>
      <If when={copied() === "failed"}>
        <Text role="alert" class="px-4 py-2 text-xs text-destructive">无法写入剪贴板。</Text>
      </If>
      <If when={contents()} else={<If when={!error()}><SidebarEmpty label="正在读取文件…" /></If>}>
        {(result) => (
          <If when={result().kind === "text"} else={<SidebarEmpty label={result().kind === "binary" ? "此文件不是可预览的 UTF-8 文本。" : "此文件太大，无法在此预览。"} />}>
            <If when={markdown() && previewMarkdown()} else={<Editor
              ref={(node) => {
                editor = node;
                if (props.line !== undefined) node.goToLine(props.line - 1);
              }}
              testID="workspace-preview-editor"
              class="min-h-0 min-w-0 flex-1"
              accessibilityLabel={`${props.path}，只读文件预览`}
              value={result().text ?? ""}
              language={leaf(props.path)}
              placeholder="空文件"
              readOnly lineNumbers softWrap
              folding={false}
              activeLine={props.line !== undefined}
              scrollBeyondLastLine={false}
              fontSize={12}
              lineHeight={19}
              onContextMenu={({ x, y }) => { void previewMenu(x, y); }}
            />}>
              <Scroll testID="workspace-markdown-preview" class="min-h-0 min-w-0 flex-1" contentClass="px-4 py-3">
                <SelectableContent copyLabel="复制 Markdown" copyText={result().text ?? ""}>
                  <TextView markdown={result().text ?? ""} selectable renderImage={({ alt }) => <Text class="text-muted-foreground">{alt || "图片"}</Text>} />
                </SelectableContent>
              </Scroll>
            </If>
          </If>
        )}
      </If>
    </View>
  );
}

function WorkspaceFiles(props: {
  projectPath: string;
  showChanges: boolean;
  file?: WorkspaceFileTarget;
  onFileChange: (file: WorkspaceFileTarget | undefined) => void;
  active: boolean;
  split: boolean;
  running: boolean;
  loadFiles: Conversation["workspaceFiles"];
  loadPreview: Conversation["workspaceFilePreview"];
  loadGit: Conversation["gitStatus"];
  onOpenChange: (selection: GitSelection) => void;
}) {
  const directories = signal(new Map<string, DirectoryState>());
  const expanded = signal(new Set<string>());
  const query = signal("");
  const changedOnly = signal(false);
  const selected = () => props.file?.path;
  const revision = signal(0);
  const gitStatus = signal<GitStatus | null | undefined>(undefined);
  const changes = computed(() => fileChanges(gitStatus()));
  const filtering = () => changedOnly() || query().trim() !== "";
  let project = "";
  let generation = 0;
  let rootRequested = false;
  const requests = new Map<string, number>();

  function directoryState(path: string, state: DirectoryState) {
    directories.update((current) => new Map(current).set(path, state));
  }

  async function readDirectory(path: string) {
    const requestedGeneration = generation;
    const request = (requests.get(path) ?? 0) + 1;
    requests.set(path, request);
    const current = () => requestedGeneration === generation && requests.get(path) === request;
    directoryState(path, { kind: "loading" });
    try {
      const listing = await props.loadFiles(path || undefined);
      if (current()) directoryState(path, { kind: "ready", listing });
    } catch (reason) {
      if (current()) directoryState(path, { kind: "error", message: String(reason) });
    }
  }

  effect(() => {
    const next = props.projectPath;
    const active = props.active;
    if (project !== next) {
      project = next;
      generation++;
      rootRequested = false;
      requests.clear();
      batch(() => {
        directories.set(new Map()); expanded.set(new Set());
        gitStatus.set(undefined); changedOnly.set(false); query.set("");
      });
    }
    if (active && next && !rootRequested) {
      rootRequested = true;
      void readDirectory("");
    }
  });

  effect(() => {
    const path = props.projectPath;
    const active = props.active;
    const running = props.running;
    revision();
    if (!props.showChanges || !path || !active || running) return;
    let current = true;
    cleanup(() => { current = false; });
    void props.loadGit().then((value) => {
      if (current) gitStatus.set(value);
    }, () => {
      if (current) batch(() => { gitStatus.set(undefined); changedOnly.set(false); });
    });
  });

  cleanup(() => { generation++; });

  function refresh() {
    revision.update((value) => value + 1);
    const paths = ["", ...expanded()];
    const requestedGeneration = generation;
    void (async () => {
      for (const path of paths) {
        if (requestedGeneration !== generation) break;
        await readDirectory(path);
      }
    })();
  }

  function reveal(entry: WorkspaceEntry) {
    if (entry.kind === "file") {
      const gitChange = changes().files.get(entry.path);
      if (changedOnly() && gitChange?.code === "D") props.onOpenChange(gitChange.selection);
      else props.onFileChange({ path: entry.path });
      return;
    }

    const old = expanded();
    const expandedNext = new Set(old);
    if (query().trim() !== "") {
      for (const parent of ancestorDirectories(entry.path)) expandedNext.add(parent);
      expandedNext.add(entry.path);
      query.set("");
    } else if (old.has(entry.path)) {
      expandedNext.delete(entry.path);
    } else {
      expandedNext.add(entry.path);
    }
    expanded.set(expandedNext);
    if (expandedNext.has(entry.path) && !directories().has(entry.path)) void readDirectory(entry.path);
  }

  const rows = computed((): TreeRow[] => {
    const current = directories();
    const queryText = query().trim().toLowerCase();
    if (changedOnly()) {
      return Array.from(changes().files.keys())
        .filter((path) => path.toLowerCase().includes(queryText))
        .map((path) => ({ key: `entry:${path}`, entry: { name: leaf(path), path, kind: "file" }, depth: 0 }));
    }
    if (queryText) {
      const matching: TreeRow[] = [];
      for (const state of current.values()) {
        if (state.kind !== "ready") continue;
        for (const entry of state.listing.entries) {
          if (entry.path.toLowerCase().includes(queryText)) matching.push({ key: `entry:${entry.path}`, entry, depth: 0 });
        }
      }
      return matching;
    }

    const revealed = expanded();
    const tree: TreeRow[] = [];
    function append(path: string, depth: number) {
      const state = current.get(path);
      if (!state || state.kind === "loading") {
        tree.push({ key: `loading:${path}`, depth, notice: "正在读取目录…" });
        return;
      }
      if (state.kind === "error") {
        tree.push({ key: `error:${path}`, depth, notice: state.message, retry: path });
        return;
      }
      for (const entry of state.listing.entries) {
        tree.push({ key: `entry:${entry.path}`, depth, entry });
        if (entry.kind === "directory" && revealed.has(entry.path)) append(entry.path, depth + 1);
      }
      if (state.listing.truncated) tree.push({ key: `limit:${path}`, depth, notice: "此目录仅显示部分文件。" });
      else if (!state.listing.entries.length) tree.push({ key: `empty:${path}`, depth, notice: "这个目录是空的。" });
    }
    append("", 0);
    return tree;
  });

  return (
    <View class="min-h-0 min-w-0 flex-1 flex-row" accessibilityElementsHidden={!props.active} style={{ display: props.active ? "flex" : "none" }}>
      <View
        class="min-h-0 min-w-0 flex-col"
        style={{
          display: !props.split && selected() ? "none" : "flex",
          ...(props.split ? { width: 182, flexShrink: 0, borderRightWidth: 1, borderColor: desktopColors.rule } : { flex: 1 }),
        }}
        accessibilityElementsHidden={!props.split && selected() !== undefined}
      >
        <View class="min-w-0 shrink-0 gap-1.5 border-b p-2" style={{ borderColor: desktopColors.rule, backgroundColor: desktopColors.sidebar }}>
          <View class="min-w-0 flex-row items-center gap-1">
            <Icon icon={FolderOpen} size={15} tint={desktopColors.quiet} />
            <Text role="header" class="min-w-0 flex-1 truncate text-xs font-semibold text-foreground" tooltip={props.showChanges ? props.projectPath : undefined}>{props.showChanges ? "项目文件" : "聊天文件"}</Text>
            <If when={gitStatus()}>
              <IconButton testID="workspace-changes-only" size="sm" icon={GitBranch} accessibilityLabel={changedOnly() ? "显示全部文件" : "仅显示有变更的文件"} tooltip={changedOnly() ? "显示全部文件" : "仅显示有变更的文件"} accessibilityState={{ selected: changedOnly() }} selected={changedOnly()} onPress={() => changedOnly.update((value) => !value)} />
            </If>
            <IconButton testID="workspace-refresh-files" size="sm" icon={WorkspaceRefresh} accessibilityLabel="刷新项目文件" tooltip="刷新项目文件" onPress={refresh} />
          </View>
          <Input testID="workspace-file-filter" accessibilityLabel="筛选已浏览的文件" placeholder="筛选文件" value={query()} onChange={({ value }) => query.set(value)} style={{ height: 28, fontSize: 12 }} />
        </View>
        <List
          testID="workspace-file-tree"
          accessibilityLabel={changedOnly() ? "有变更的文件" : "工作区文件树"}
          class="min-h-0 flex-1"
          contentClass="px-1 py-1"
          each={rows()}
          keyExtractor={({ key }) => key}
          estimatedItemSize={29}
          empty={<SidebarEmpty label={filtering() ? "没有匹配的文件。" : "这个目录是空的。"} />}
        >
          {(row) => {
            const entry = () => { const item = row(); return "entry" in item ? item.entry : undefined; };
            const notice = () => { const item = row(); return "notice" in item ? item : undefined; };
            const indentation = () => 7 + Math.min(row().depth, 8) * 12;
            return (
              <View>
                <If when={entry()}>
                  {(item) => {
                    const directory = () => item().kind === "directory";
                    const open = () => expanded().has(item().path);
                    const marked = () => changes().files.get(item().path)?.code;
                    return (
                      <Button
                        testID={`workspace-entry-${item().path}`}
                        accessibilityLabel={`${item().path}${directory() ? "，文件夹" : marked() ? `，${changeLabels[marked()!] ?? "有变更"}` : ""}`}
                        accessibilityState={directory() ? { expanded: open() } : { selected: selected() === item().path }}
                        tooltip={item().path}
                        variant="ghost"
                        size="sm"
                        selected={selected() === item().path}
                        style={{ height: 29, justifyContent: "flex-start", paddingLeft: indentation(), paddingRight: 7, borderWidth: 0, backgroundImage: "none", backgroundColor: selected() === item().path ? desktopColors.selected : "transparent" }}
                        onPress={() => reveal(item())}
                        onContextMenu={({ pagePosition }) => {
                          const entry = item();
                          void Menu.popup([
                            { label: directory() ? open() ? "收起文件夹" : "展开文件夹" : "打开预览", onSelect: () => reveal(entry) },
                            { label: "复制相对路径", onSelect: () => { void Clipboard.writeText(entry.path); } },
                          ], pagePosition);
                        }}
                      >
                        <If when={directory()} else={<View style={{ width: 12 }} />}>
                          <Icon icon={open() ? ChevronDown : ChevronRight} size={12} tint={desktopColors.quiet} />
                        </If>
                        <Icon icon={directory() ? open() ? FolderOpen : Folder : File} size={14} tint={desktopColors.quiet} />
                        <Text class="min-w-0 flex-1 truncate text-xs text-foreground">{filtering() ? item().path : item().name}</Text>
                        <If when={marked()}>
                          {(mark) => (
                            <Text class="shrink-0 text-xs" style={{ color: mark() === "A" || mark() === "U" ? colors.success : mark() === "D" || mark() === "!" ? colors.destructive : desktopColors.quiet }}>{mark()}</Text>
                          )}
                        </If>
                        <If when={directory() && changes().directories.has(item().path)}>
                          <View accessibilityLabel="文件夹内有变更" style={{ height: 5, width: 5, borderRadius: 3, backgroundColor: desktopColors.brand }} />
                        </If>
                      </Button>
                    );
                  }}
                </If>
                <If when={notice()}>
                  {(info) => (
                    <View class="min-w-0 flex-row items-center gap-1 py-1 pr-1" style={{ paddingLeft: indentation() }}>
                      <Text class="min-w-0 flex-1 truncate text-xs text-muted-foreground" tooltip={info().notice}>{info().notice}</Text>
                      <If when={info().retry !== undefined}>
                        <IconButton icon={WorkspaceRefresh} size="sm" accessibilityLabel="重新读取目录" tooltip="重新读取目录" onPress={() => { void readDirectory(info().retry ?? ""); }} />
                      </If>
                    </View>
                  )}
                </If>
              </View>
            );
          }}
        </List>
        <If when={changedOnly() && (gitStatus()?.total ?? 0) > (gitStatus()?.changes.length ?? 0)}>
          <SidebarEmpty label="Git 仅返回部分变更。" />
        </If>
      </View>
      <If when={selected()} else={<If when={props.split}><View class="min-w-0 flex-1"><SidebarEmpty label="选择文件以预览内容。" /></View></If>}>
        {(path) => (
          <FilePreview path={path()} line={props.file?.line} compact={!props.split} revision={revision()}
            load={props.loadPreview} onClose={() => props.onFileChange(undefined)} />
        )}
      </If>
    </View>
  );
}

export function WorkspacePane(props: {
  projectPath: string;
  showFiles: boolean;
  showChanges: boolean;
  frameWidth: number;
  width: number;
  overlay: boolean;
  running: boolean;
  tab: WorkspaceTab;
  onTabChange: (tab: WorkspaceTab) => void;
  file?: WorkspaceFileTarget;
  onFileChange: (file: WorkspaceFileTarget | undefined) => void;
  webUrl?: string;
  onOpenUrl: (url: string) => void;
  loadFiles: Conversation["workspaceFiles"];
  loadPreview: Conversation["workspaceFilePreview"];
  loadGit: Conversation["gitStatus"];
  loadDiff: Conversation["gitDiff"];
  onClose: () => void;
}) {
  const activeTab = () => props.tab;
  const webVisited = signal(false);
  const review = signal<GitSelection | undefined>(undefined);
  const revision = signal(0);
  const hasSplit = computed(() => props.width >= 460 && (!props.overlay || props.frameWidth >= 840));
  let wasRunning = false;

  effect(() => { props.projectPath; review.set(undefined); });
  effect(() => { if (activeTab() === "web") webVisited.set(true); });
  effect(() => {
    const running = props.running;
    if (wasRunning && !running) revision.update((value) => value + 1);
    wasRunning = running;
  });

  function selectTab(value: string) {
    if (value === "files" || value === "changes" || value === "web") props.onTabChange(value);
  }

  function showChange(selection: GitSelection) {
    review.set(selection);
    selectTab("changes");
  }

  return (
    <View
      testID="workspace-pane"
      accessibilityLabel="工作区右侧栏"
      class={`absolute bottom-0 right-0 min-h-0 min-w-0 ${props.overlay ? "top-14" : "top-0"}`}
      style={{
        width: props.width, backgroundColor: desktopColors.paper,
        ...(props.overlay ? {
          zIndex: 2, borderLeftWidth: 1, borderColor: desktopColors.rule, boxShadow: "-5px 0px 18px #18243b1a",
        } : {}),
      }}
    >
      <View class={`${props.overlay ? "h-12" : "h-14"} shrink-0 flex-row items-center justify-between gap-2 border-b px-2`} style={{ borderColor: desktopColors.rule }}>
        <If when={props.showFiles} else={<Text role="header" class="px-1 text-sm font-medium text-foreground">网页</Text>}>
          <Tabs value={activeTab()} onValueChange={selectTab}>
            <TabsList>
              <TabsTrigger testID="workspace-tab-files" value="files" accessibilityLabel="文件">
                <TabTitle icon={Folder} name="文件" selected={activeTab() === "files"} />
              </TabsTrigger>
              <If when={props.showChanges}>
                <TabsTrigger testID="workspace-tab-changes" value="changes" accessibilityLabel="审阅">
                  <TabTitle icon={GitBranch} name="审阅" selected={activeTab() === "changes"} />
                </TabsTrigger>
              </If>
              <TabsTrigger testID="workspace-tab-web" value="web" accessibilityLabel="网页">
                <TabTitle icon={Globe} name="网页" selected={activeTab() === "web"} />
              </TabsTrigger>
            </TabsList>
          </Tabs>
        </If>
        <IconButton testID="close-workspace-pane" icon={X} size="sm" accessibilityLabel="收起右侧栏" tooltip="收起右侧栏" onPress={props.onClose} />
      </View>
      <If when={props.showFiles}>
        <WorkspaceFiles projectPath={props.projectPath} showChanges={props.showChanges} active={activeTab() === "files"} split={hasSplit()} running={props.running}
          file={props.file} onFileChange={props.onFileChange}
          loadFiles={props.loadFiles} loadPreview={props.loadPreview} loadGit={props.loadGit} onOpenChange={showChange} />
      </If>
      <View class="min-h-0 min-w-0 flex-1 flex-row" accessibilityElementsHidden={activeTab() !== "changes"} style={{ display: activeTab() === "changes" ? "flex" : "none" }}>
        <View
          class="min-h-0 min-w-0 flex-col"
          accessibilityElementsHidden={!hasSplit() && review() !== undefined}
          style={{
            display: !hasSplit() && review() ? "none" : "flex",
            ...(hasSplit() ? { width: 182, flexShrink: 0, borderRightWidth: 1, borderColor: desktopColors.rule } : { flex: 1 }),
          }}
        >
          <GitPane projectPath={props.projectPath} running={props.running} active={activeTab() === "changes"} load={props.loadGit}
            selected={review()} onSelect={review.set} onRefresh={() => revision.update((value) => value + 1)} />
        </View>
        <If when={review()} else={<If when={hasSplit()}><View class="min-w-0 flex-1"><SidebarEmpty label="选择文件以查看差异。" /></View></If>}>
          {(selection) => <GitDiffView selection={selection()} revision={revision()} compact={!hasSplit()} load={props.loadDiff} onClose={() => review.set(undefined)} />}
        </If>
      </View>
      <If when={webVisited()}>
        <View class="min-h-0 min-w-0 flex-1" accessibilityElementsHidden={activeTab() !== "web"} style={{ display: activeTab() === "web" ? "flex" : "none" }}>
          <WebPreview url={props.webUrl} onOpenUrl={props.onOpenUrl} />
        </View>
      </If>
    </View>
  );
}
