import { batch, cleanup, Clipboard, computed, effect, host, keymap, LayoutAnimation, List, mount, platform, reduceMotion, Scroll, setColorScheme, signal, Storage, Text, View } from "nsh";
import type { InputRef, ListRef, ViewRef } from "nsh";
import { Command, ResizablePanel, ResizablePanelGroup } from "nsh/base";
import { Window } from "nsh/desktop";
import { Conversation } from "yoke/native";

import { ContextButton } from "./ContextButton";
import { ProjectSidebar } from "./ProjectSidebar";
import type { ArchivedProject, ProjectAction, Projects } from "./ProjectSidebar";
import { SettingsPage } from "./SettingsPage";
import type { SettingsSection } from "./SettingsPage";
import { ChatTurn, Prompt, TurnActivity } from "./Transcript";
import type { Message, ToolActivity } from "./Transcript";
import { WorkspacePane } from "./WorkspacePane";
import type { WorkspaceTab } from "./WorkspacePane";
import { colors, motion, selectTheme } from "./shadcn/theme";
import { desktopColors, desktopTheme } from "./theme";
import type { DesktopAppearance } from "./theme";
import { Button, IconButton, RoundButton } from "./shadcn/ui/button";
import { Card } from "./shadcn/ui/card";
import { Dialog, DialogContent, DialogFooter, DialogTitle } from "./shadcn/ui/dialog";
import { Input } from "./shadcn/ui/input";
import { ArrowUp, Check, ChevronDown, File, Folder, Icon, PanelLeft, Plus, Search, Settings, SquarePen, TriangleAlert, X } from "./shadcn/ui/lib/icons";
import type { IconNode } from "./shadcn/ui/lib/icons";
import { ListboxEmpty, ListboxHeader, listboxProps, listboxSearch } from "./shadcn/ui/lib/listbox";
import { Popover, PopoverContent, PopoverTrigger } from "./shadcn/ui/popover";
import { Select, SelectContent, SelectItem, SelectTrigger } from "./shadcn/ui/select";
import { Slider } from "./shadcn/ui/slider";
import { Spinner } from "./shadcn/ui/spinner";

setColorScheme("system");
selectTheme(desktopTheme);

const appearanceKey = "desktop.appearance";
const addProjectValue = "add-project";
const independentChatValue = "independent-chat";
const minConversationWidth = 320;
const minWorkspaceWidth = 320;
const maxWorkspaceWidth = 880;
const PanelRight: IconNode = [
  ["rect", { x: "3", y: "4", width: "18", height: "16", rx: "2" }],
  ["path", { d: "M15 4v16" }],
];

type Session = Awaited<ReturnType<Conversation["listSessions"]>>[number];
type RecentSession = Awaited<ReturnType<Conversation["listRecentSessions"]>>[number];
type Project = ReturnType<Conversation["project"]>;
type ModelCatalog = ReturnType<typeof Conversation.modelCatalog>;
type ModelOption = ModelCatalog["models"][number];
type ModelSelection = { option: ModelOption; route: "configured" | "explicit" };
type ModelDiscovery =
  | { kind: "loading"; models: ModelOption[]; explicit: boolean }
  | { kind: "ready"; models: ModelOption[] }
  | { kind: "warning"; models: ModelOption[]; message: string };
type Approval = Parameters<Parameters<Conversation["send"]>[3]>[0];
type Attachment = Awaited<ReturnType<Conversation["selectAttachmentFiles"]>>[number];
type Draft = { text: string; files: readonly Attachment[] };

type Notice = { kind: "stopped" } | { kind: "error"; message: string };

type ComposerPopup = "model" | "context";

type Activity =
  | { kind: "idle" }
  | { kind: "opening" }
  | { kind: "switching-project" | "managing-project" }
  | { kind: "picking-attachments" }
  | { kind: "sending" | "stopping"; prompt: string; approvals: Approval[] };

const permissions = [
  { value: "ask", title: "请求批准", detail: "受限操作需要你批准。" },
  { value: "approve-for-me", title: "帮我批准", detail: "使用工作区沙箱，由模型审核需要审批的操作。" },
  { value: "full-access", title: "完全访问", detail: "以 Yoke 进程权限访问文件和网络。" },
  { value: "read-only", title: "只读", detail: "在只读沙箱内操作。写入和额外访问由你批准。" },
] as const;

const defaultReasoning = { value: "default", title: "默认" } as const;
const reasoningLevels = [
  { value: "low", title: "低" },
  { value: "medium", title: "中" },
  { value: "high", title: "高" },
] as const;

type ReasoningOption = typeof defaultReasoning | (typeof reasoningLevels)[number];

const customModelValue = "custom";
const modelListLook = listboxProps();
const modelSearchLook = listboxSearch();
const emptyDraft: Draft = { text: "", files: [] };
const emptyProjects: Projects = { active: [], archived: [] };
const composerPickerStyle = {
  backgroundColor: "transparent",
  backgroundImage: "none",
  boxShadow: "none",
  borderColor: "transparent",
  borderTopColor: "transparent",
  borderBottomColor: "transparent",
  borderLeftColor: "transparent",
  borderRightColor: "transparent",
  paddingStart: 7,
  paddingEnd: 7,
  gap: 5,
};

function ReasoningSlider(props: { option: ReasoningOption; onChange: (option: ReasoningOption) => void }) {
  return (
    <View>
      <View class="flex-row items-center justify-between gap-2">
        <View class="flex-row items-center gap-2">
          <Text class="text-xs font-semibold text-foreground">思考深度</Text>
          <Text class="text-xs text-muted-foreground">{props.option.title}</Text>
        </View>
        <Button
          testID="reasoning-reset"
          variant="ghost"
          size="sm"
          disabled={props.option.value === "default"}
          onPress={() => props.onChange(defaultReasoning)}
        >
          恢复默认
        </Button>
      </View>
      <Slider
        testID="reasoning-depth"
        accessibilityLabel={`思考深度：${props.option.title}`}
        value={props.option.value === "default" ? 0 : reasoningLevels.indexOf(props.option)}
        min={0}
        max={reasoningLevels.length - 1}
        step={1}
        onChangeEnd={({ value }) => {
          if (typeof value !== "number") return;
          const level = reasoningLevels[value];
          if (level) props.onChange(level);
        }}
      />
      <View class="flex-row justify-between">
        <Each of={reasoningLevels} key={(level) => level.value}>
          {(level) => (
            <Button
              testID={`reasoning-${level().value}`}
              variant="ghost"
              size="sm"
              selected={props.option.value === level().value}
              accessibilityLabel={`思考深度：${level().title}`}
              style={{ paddingHorizontal: 6 }}
              onPress={() => props.onChange(level())}
            >
              {level().title}
            </Button>
          )}
        </Each>
      </View>
    </View>
  );
}

function modelKey(option: ModelOption) {
  return JSON.stringify([option.provider, option.model]);
}

function modelLabel(option: ModelOption) {
  return option.provider ? `${option.model} · ${option.provider}` : option.model;
}

function loadModelCatalog() {
  try {
    return Conversation.modelCatalog();
  } catch {
    return undefined;
  }
}

function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

function Chat() {
  let conversation = new Conversation(undefined, undefined, {});

  const projects = signal(emptyProjects);
  const project = signal<Project | undefined>(undefined);
  const sidebarCollapsed = signal(false);
  const frameWidth = signal(0);
  const workspaceOpen = signal(false);
  const preferredWorkspaceWidth = signal<number | undefined>(undefined);
  const inlineWorkspaceWidth = signal(0);
  const workspaceTab = signal<WorkspaceTab>("files");
  const appearance = signal<DesktopAppearance>("system");
  const projectExpanded = signal(true);
  const settingsOpen = signal(false);
  const compactSettings = signal(false);
  const projectMenu = signal<string | undefined>(undefined);
  const deleteTarget = signal<ArchivedProject | undefined>(undefined);
  const projectError = signal("");
  const sessions = signal<Session[]>([]);
  const recentSessions = signal<RecentSession[]>([]);
  const activeId = signal<string | undefined>(undefined);
  const messages = signal<Message[]>([]);
  const streamingReasoning = signal("");
  const streamingTools = signal<ToolActivity[]>([]);
  const draft = signal(emptyDraft);
  const composerFocused = signal(false);
  const drafts = new Map<string, Map<string | undefined, Draft>>();
  const activity = signal<Activity>({ kind: "switching-project" });
  const notice = signal<Notice | undefined>(undefined);
  const warning = signal("");
  const historyError = signal("");
  const recentError = signal("");
  const catalog = signal(loadModelCatalog());
  const model = signal<ModelSelection | undefined>(undefined);
  const discovered = signal(new Map<string, ModelDiscovery>());
  const discoveryFeedback = signal<{ provider: string; explicit: boolean } | undefined>(undefined);
  const modelDraft = signal("");
  const editingModel = signal(false);
  const composerPopup = signal<ComposerPopup | undefined>(undefined);
  const permission = signal<(typeof permissions)[number]>(permissions[0]);
  const reasoning = signal<ReasoningOption>(defaultReasoning);
  let refreshId = 0;
  let recentRefreshId = 0;
  let composer: InputRef | undefined;
  let transcript: ListRef | undefined;
  let denyButton: ViewRef | undefined;
  let addProjectButton: ViewRef | undefined;
  let sidebarToggle: ViewRef | undefined;
  let workspaceToggle: ViewRef | undefined;
  let settingsBackButton: ViewRef | undefined;
  let initialSettingsSection: SettingsSection = "general";
  let focusOnSettingsOpen = false;
  let cancelDeleteButton: ViewRef | undefined;
  let attachmentButton: ViewRef | undefined;
  let appearanceChanged = false;

  const title = computed(() =>
    sessions().find(({ id }) => id === activeId())?.title ||
    messages()[0]?.prompt.trim().split("\n", 1)[0] ||
    "新建聊天"
  );
  const busy = () => activity().kind !== "idle";
  const locked = () => busy() || deleteTarget() !== undefined;
  const runningTurn = () => {
    const turn = activity();
    return turn.kind === "sending" || turn.kind === "stopping" ? turn : undefined;
  };
  const approval = () => runningTurn()?.approvals[0];
  const landing = () => !activeId() && !messages().length && !runningTurn() && activity().kind !== "opening";
  const narrowFrame = () => frameWidth() < 1080;
  const independentChat = () => project() === undefined;
  const draftScope = () => project()?.path ?? independentChatValue;
  const sidebarWidth = () => sidebarCollapsed() ? 56 : 224;
  const workspaceVisible = () => !!project() && !settingsOpen() && workspaceOpen();
  const workspaceInline = () => workspaceVisible() && !narrowFrame();
  const workspaceMax = () => Math.max(minWorkspaceWidth,
    Math.min(maxWorkspaceWidth, frameWidth() - sidebarWidth() - minConversationWidth));

  function toggleWorkspace() {
    if (!project() || settingsOpen()) return;
    workspaceOpen.update((open) => !open);
  }

  function applyAppearance(value: DesktopAppearance) {
    setColorScheme(value);
    appearance.set(value);
  }

  async function changeAppearance(value: DesktopAppearance) {
    appearanceChanged = true;
    await Storage.setItem(appearanceKey, value);
    applyAppearance(value);
  }

  effect(() => {
    let active = true;
    cleanup(() => { active = false; });
    void Storage.getItem(appearanceKey).then((value) => {
      if (active && !appearanceChanged && (value === "light" || value === "dark" || value === "system")) {
        applyAppearance(value);
      }
    }).catch(() => {});
  });

  const turnStatus = () => {
    const turn = runningTurn();
    if (!turn || approval()) return undefined;
    if (turn.kind === "stopping") return "正在停止…";
    const tools = streamingTools();
    if (tools.some((tool) => tool.success == null)) return "正在调用工具…";
    return !tools.length && streamingReasoning() ? "正在思考…" : "正在处理…";
  };
  const currentModel = () => model()?.option ?? catalog()?.current;
  const currentModelKey = () => {
    const current = currentModel();
    return current ? modelKey(current) : undefined;
  };
  const modelProviderOverride = () => {
    const selection = model();
    return selection?.route === "explicit" ? selection.option.provider ?? "" : undefined;
  };
  const usesGlobalModelCatalog = () => !(modelProviderOverride() ?? catalog()?.configuredProvider);
  const modelOptions = computed(() => {
    const options = new Map<string, ModelOption>();
    const configured = catalog()?.current;
    if (configured) options.set(modelKey(configured), configured);
    for (const option of catalog()?.models ?? []) options.set(modelKey(option), option);
    for (const discovery of discovered().values()) {
      for (const option of discovery.models) options.set(modelKey(option), option);
    }
    const selected = model()?.option;
    if (selected) options.set(modelKey(selected), selected);
    return options;
  });
  const discoveryActions = computed(() => {
    return (catalog()?.providers ?? []).map((provider) => {
      const state = discovered().get(provider);
      const loading = state?.kind === "loading" && state.explicit;
      const action = loading ? "正在获取" : state?.models.length ? "刷新模型" : "获取模型";
      return {
        value: `discover:${provider}`,
        provider,
        title: `${action} · ${provider}`,
        group: "模型目录",
        disabled: loading,
      };
    });
  });
  const modelChoices = computed(() => [
    ...Array.from(modelOptions(), ([value, option]) => ({ value, title: modelLabel(option) })),
    { value: customModelValue, title: "输入模型 ID…" },
  ]);
  const modelMenuItems = computed(() => {
    const selected = currentModelKey();
    return [
      ...modelChoices().map(({ value, title }) => ({ id: value, label: title, checked: value === selected })),
      ...discoveryActions().map(({ value, title, group, disabled }) => ({ id: value, label: title, group, disabled })),
    ];
  });
  const modelDiscoveryFeedback = computed(() => {
    const feedback = discoveryFeedback();
    if (!feedback) return undefined;
    const state = discovered().get(feedback.provider);
    if (!state) return undefined;
    const prefix = feedback.provider ? `${feedback.provider} · ` : "";
    if (state.kind === "warning") return { message: `${prefix}${state.message}`, warning: true };
    if (state.kind === "loading") {
      if (feedback.explicit || !state.models.length) {
        return { message: `${prefix}正在获取模型…`, warning: false };
      }
      return undefined;
    }
    if (!feedback.explicit) return undefined;
    const message = state.models.length
      ? `${prefix}已获取 ${state.models.length} 个模型，打开菜单选择。`
      : `${prefix}模型目录为空，可手动输入模型 ID。`;
    return { message, warning: false };
  });
  const modelName = () => {
    const current = currentModel();
    return current ? modelLabel(current) : "未选择";
  };
  const canSend = () => !locked() && !editingModel() && !!draft().text.trim();
  const noticeText = (current: Notice) =>
    current.kind === "error" ? current.message : "已停止，草稿已恢复。";

  function animateSidebar() {
    if (!reduceMotion()) {
      LayoutAnimation.configureNext(LayoutAnimation.create(motion.default.duration, "easeInEaseOut", "opacity"));
    }
  }

  function rememberDraft() {
    const path = draftScope();
    const current = draft();
    if (!current.text && !current.files.length) return;
    const projectDrafts = drafts.get(path) ?? new Map<string | undefined, Draft>();
    projectDrafts.set(activeId(), current);
    drafts.set(path, projectDrafts);
  }

  function restoreDraft(id?: string) {
    const path = draftScope();
    const projectDrafts = drafts.get(path);
    draft.set(projectDrafts?.get(id) ?? emptyDraft);
    projectDrafts?.delete(id);
  }

  function showSession(id: string | undefined, exchanges: Message[]) {
    activeId.set(id);
    messages.set(exchanges);
    restoreDraft(id);
    refreshModelCatalog();
    model.set(undefined);
    discoveryFeedback.set(undefined);
    permission.set(permissions[0]);
    reasoning.set(defaultReasoning);
    warning.set("");
    notice.set(undefined);
    editingModel.set(false);
  }

  function activateConversation(next: Conversation, independent: boolean, sessionId?: string, exchanges: Message[] = []) {
    rememberDraft();
    refreshId += 1;
    conversation = next;
    batch(() => {
      project.set(independent ? undefined : next.project());
      projectExpanded.set(true);
      discovered.set(new Map());
      sessions.set([]);
      historyError.set("");
      showSession(sessionId, exchanges);
    });
    if (!independent) void refreshSessions();
  }

  function applyProjects(saved: Projects) {
    const current = project();
    if (!current || saved.active.some(({ path }) => current.path === path)) {
      projects.set(saved);
      return;
    }

    let next: Conversation | undefined;
    let failure = "";
    for (const candidate of saved.active) {
      try {
        next = new Conversation(candidate.path);
        break;
      } catch (error: unknown) {
        failure = errorMessage(error);
      }
    }
    batch(() => {
      projects.set(saved);
      if (next) activateConversation(next, false);
      else activateConversation(new Conversation(undefined, undefined, {}), true);
      if (!next && failure) projectError.set(`无法打开项目。 ${failure}`);
    });
  }

  async function reloadProjects(options: {
    animate?: boolean;
    fallback?: (known: Projects) => Projects;
  } = {}) {
    try {
      const saved = await conversation.listProjects();
      if (options.animate) animateSidebar();
      projectError.set("");
      applyProjects(saved);
    } catch (error: unknown) {
      if (options.fallback) applyProjects(options.fallback(projects()));
      projectError.set(errorMessage(error));
    }
  }

  async function refreshSidebar() {
    if (locked()) return;
    activity.set({ kind: "managing-project" });
    try {
      await reloadProjects();
      await refreshRecentSessions();
    } finally {
      activity.set({ kind: "idle" });
    }
  }

  function openSettings(initialSection: SettingsSection = "general", focusBack = false) {
    if (locked()) return;
    if (settingsOpen()) {
      if (focusBack) settingsBackButton?.focus();
      return;
    }
    initialSettingsSection = initialSection;
    focusOnSettingsOpen = focusBack;
    batch(() => {
      composerPopup.set(undefined);
      projectMenu.set(undefined);
      editingModel.set(false);
      settingsOpen.set(true);
    });
  }

  function closeSettings() {
    if (locked()) return;
    settingsOpen.set(false);
    composer?.focus();
  }

  async function changeProject(directory?: string, sessionId?: string) {
    if (locked()) return;
    if (directory !== undefined && directory === project()?.path) {
      if (sessionId !== undefined) await openSession(sessionId);
      else if (settingsOpen()) closeSettings();
      else {
        animateSidebar();
        projectExpanded.update((expanded) => !expanded);
      }
      return;
    }

    activity.set({ kind: "switching-project" });
    let changed = false;
    try {
      const path = directory ?? await conversation.selectProjectFolder();
      if (!path || path === project()?.path) return;
      const next = new Conversation(path, directory === undefined);
      const opened = sessionId === undefined ? undefined : await next.openSession(sessionId);
      projectError.set("");
      animateSidebar();
      activateConversation(next, false, sessionId, opened?.messages);
      settingsOpen.set(false);
      changed = true;
      if (directory === undefined) await reloadProjects();
    } catch (error: unknown) {
      projectError.set(`无法打开项目。 ${errorMessage(error)}`);
    } finally {
      activity.set({ kind: "idle" });
      if (changed) composer?.focus();
      else if (directory === undefined) addProjectButton?.focus();
    }
  }

  async function openIndependentChat(id?: string) {
    if (locked()) return;
    settingsOpen.set(false);
    if (independentChat() && id === activeId() && (id !== undefined || landing())) {
      composer?.focus();
      return;
    }
    activity.set({ kind: "opening" });
    try {
      const next = new Conversation(undefined, undefined, { sessionId: id });
      const opened = id === undefined ? undefined : await next.openSession(id);
      activateConversation(next, true, id, opened?.messages);
    } catch (error: unknown) {
      notice.set({ kind: "error", message: `无法打开聊天。 ${errorMessage(error)}` });
    } finally {
      activity.set({ kind: "idle" });
      composer?.focus();
    }
  }

  function changeProjectMenu(path: string, open: boolean) {
    if (open && !locked()) projectMenu.set(path);
    else if (!open && projectMenu() === path) projectMenu.set(undefined);
  }

  async function projectAction(path: string, action: ProjectAction) {
    if (locked()) return;
    if (action === "new-chat") {
      if (path === project()?.path) await openSession();
      else await changeProject(path);
      return;
    }
    if (action === "show-files") {
      if (path !== project()?.path) await changeProject(path);
      if (path === project()?.path) {
        workspaceTab.set("files");
        workspaceOpen.set(true);
      }
      return;
    }
    if (action === "archive") {
      await changeArchive(path, true);
      return;
    }
    try {
      projectError.set("");
      if (action === "open-folder") await Conversation.openProjectFolder(path);
      else if (await Clipboard.writeText(path) === "failed") throw new Error("系统剪贴板无法写入。");
    } catch (error: unknown) {
      const operation = action === "open-folder" ? "打开项目文件夹" : "复制路径";
      projectError.set(`无法${operation}。 ${errorMessage(error)}`);
    }
  }

  async function changeArchive(path: string, archived: boolean) {
    if (locked()) return;
    const previousPath = project()?.path;
    activity.set({ kind: "managing-project" });
    try {
      await conversation.setProjectArchived(path, archived);
      await reloadProjects({
        animate: true,
        fallback: (known) => archived
          ? { ...known, active: known.active.filter((entry) => entry.path !== path) }
          : { ...known, archived: known.archived.filter(({ project }) => project.path !== path) },
      });
    } catch (error: unknown) {
      await reloadProjects();
      projectError.set(`无法${archived ? "归档" : "恢复"}项目。 ${errorMessage(error)}`);
    } finally {
      void refreshRecentSessions();
      activity.set({ kind: "idle" });
      if (settingsOpen()) settingsBackButton?.focus();
      else if (project() && previousPath !== project()?.path) composer?.focus();
      else addProjectButton?.focus();
    }
  }

  async function confirmDeleteProject() {
    const target = deleteTarget();
    if (!target || busy()) return;
    const { project: { path }, chatCount, generation } = target;
    batch(() => {
      activity.set({ kind: "managing-project" });
      deleteTarget.set(undefined);
    });
    try {
      await conversation.deleteArchivedProject(path, chatCount, generation);
      drafts.delete(path);
      await reloadProjects({
        animate: true,
        fallback: (known) => ({
          ...known,
          archived: known.archived.filter(({ project }) => project.path !== path),
        }),
      });
    } catch (error: unknown) {
      await reloadProjects();
      projectError.set(`无法删除归档项目。 ${errorMessage(error)}`);
    } finally {
      void refreshRecentSessions();
      activity.set({ kind: "idle" });
      settingsBackButton?.focus();
    }
  }

  async function refreshSessions() {
    if (!project()) return;
    const revision = ++refreshId;
    try {
      const saved = await conversation.listSessions();
      if (revision !== refreshId) return;
      batch(() => {
        sessions.set(saved);
        historyError.set("");
      });
    } catch (error: unknown) {
      if (revision === refreshId) historyError.set(errorMessage(error));
    }
  }

  async function refreshRecentSessions() {
    const revision = ++recentRefreshId;
    try {
      const saved = await conversation.listRecentSessions();
      if (revision !== recentRefreshId) return;
      batch(() => {
        recentSessions.set(saved);
        recentError.set("");
      });
    } catch (error: unknown) {
      if (revision === recentRefreshId) recentError.set(`无法加载最近的聊天。 ${errorMessage(error)}`);
    }
  }

  async function openSession(id?: string) {
    if (locked() || !project()) return;
    settingsOpen.set(false);
    if (id === activeId() && (id !== undefined || !messages().length)) {
      composer?.focus();
      return;
    }

    activity.set({ kind: "opening" });
    try {
      const opened = await conversation.openSession(id);
      if (id !== activeId()) rememberDraft();
      batch(() => {
        showSession(id, opened.messages);
        activity.set({ kind: "idle" });
      });
      transcript?.scrollToEnd({ animated: false });
    } catch (error: unknown) {
      batch(() => {
        notice.set({ kind: "error", message: `无法打开聊天。 ${errorMessage(error)}` });
        activity.set({ kind: "idle" });
      });
    }
    composer?.focus();
  }

  async function addAttachments() {
    if (locked() || editingModel()) return;
    activity.set({ kind: "picking-attachments" });
    let added = false;
    try {
      const files = await conversation.selectAttachmentFiles();
      if (files.length) {
        const current = draft();
        const byPath = new Map(current.files.map((file) => [file.path, file]));
        for (const file of files) byPath.set(file.path, file);
        added = byPath.size > current.files.length;
        draft.set({ ...current, files: Array.from(byPath.values()) });
      }
    } catch (error: unknown) {
      notice.set({ kind: "error", message: `无法添加文件。 ${errorMessage(error)}` });
    } finally {
      activity.set({ kind: "idle" });
      if (added) composer?.focus();
      else attachmentButton?.focus();
    }
  }

  function removeAttachment(path: string) {
    if (locked()) return;
    draft.update((current) => ({ ...current, files: current.files.filter((file) => file.path !== path) }));
    composer?.focus();
  }

  async function send(prompt = draft().text) {
    if (locked() || editingModel() || !prompt.trim()) return;
    refreshModelCatalog();
    const selected = model();
    const modelProvider = selected?.route === "explicit" ? selected.option.provider ?? "" : undefined;
    const effort = reasoning().value;
    const pending = { text: prompt, files: draft().files };
    const displayPrompt = pending.files.length
      ? `${prompt}\n\n附件：${pending.files.map((file) => file.name).join("、")}`
      : prompt;
    batch(() => {
      activity.set({ kind: "sending", prompt: displayPrompt, approvals: [] });
      streamingReasoning.set("");
      streamingTools.set([]);
      draft.set(emptyDraft);
      notice.set(undefined);
    });
    transcript?.scrollToEnd({ animated: false });

    try {
      const result = await conversation.send(
        prompt,
        selected?.option.model ?? "",
        permission().value,
        (request) => {
          const turn = activity();
          if (turn.kind === "sending") {
            activity.set({ ...turn, approvals: [...turn.approvals, request] });
            if (!turn.approvals.length) denyButton?.focus();
          }
        },
        undefined,
        displayPrompt,
        modelProvider,
        effort === "default" ? undefined : effort,
        pending.files.map((file) => file.path),
        (text) => {
          if (activity().kind === "sending") streamingReasoning.update((previous) => previous + text);
        },
        (tool) => {
          if (activity().kind === "sending") {
            streamingTools.update((previous) => {
              const next = previous.slice();
              next[tool.index] = tool;
              return next;
            });
          }
        },
      );

      batch(() => {
        streamingReasoning.set("");
        streamingTools.set([]);
        const { reply } = result;
        messages.update((items) => [...items, {
          prompt: displayPrompt, reply, reasoning: result.reasoning, tools: result.tools,
          trace: result.trace, context: result.context, usage: result.usage,
        }]);
        if (result.sessionId) activeId.set(result.sessionId);
        warning.set(result.warning ?? "");
        if (reply == null) {
          draft.set(pending);
          notice.set({ kind: "stopped" });
        }
        activity.set({ kind: "idle" });
      });
      if (result.reply != null || result.sessionId) {
        void refreshSessions();
        void refreshRecentSessions();
      }
    } catch (error: unknown) {
      batch(() => {
        streamingReasoning.set("");
        streamingTools.set([]);
        draft.set(pending);
        notice.set({ kind: "error", message: `无法发送消息。 ${errorMessage(error)}` });
        activity.set({ kind: "idle" });
      });
    }
    composer?.focus();
  }

  function stop() {
    const turn = activity();
    if (turn.kind === "sending" && conversation.interrupt()) {
      activity.set({ ...turn, kind: "stopping", approvals: [] });
    }
  }

  function resolveApproval(approved: boolean, forPrefix = false) {
    const turn = activity();
    if (turn.kind !== "sending") return;
    const request = turn.approvals[0];
    if (request && conversation.resolveApproval(request.id, approved, forPrefix)) {
      activity.set({ ...turn, approvals: turn.approvals.slice(1) });
      if (turn.approvals.length === 1) composer?.focus();
    }
  }

  function selectModel(selection?: ModelSelection) {
    const previous = currentModelKey();
    batch(() => {
      model.set(selection);
      if (previous !== currentModelKey()) reasoning.set(defaultReasoning);
    });
  }

  function refreshModelCatalog(resetDiscovery = false) {
    const next = loadModelCatalog();
    const changed = JSON.stringify(next) !== JSON.stringify(catalog());
    if (!changed && !resetDiscovery) return;
    batch(() => {
      if (changed) {
        const previous = currentModelKey();
        catalog.set(next);
        model.set(undefined);
        if (previous !== currentModelKey()) reasoning.set(defaultReasoning);
      }
      discovered.set(new Map());
      discoveryFeedback.set(undefined);
    });
  }

  async function discoverModels(provider: string | undefined, refresh: boolean) {
    const owner = conversation;
    const route = provider ?? catalog()?.configuredProvider ?? "";
    const previous = discovered().get(route);
    if (previous?.kind === "loading" && (!refresh || previous.explicit)) return;
    const pending: ModelDiscovery = { kind: "loading", models: previous?.models ?? [], explicit: refresh };
    batch(() => {
      discovered.set(new Map(discovered()).set(route, pending));
      if (refresh || !discoveryFeedback()?.explicit) {
        discoveryFeedback.set({ provider: route, explicit: refresh });
      }
    });
    let result: ModelDiscovery;
    try {
      const { models, warning } = await owner.fetchModels(provider, refresh);
      result = warning ? { kind: "warning", models, message: warning } : { kind: "ready", models };
    } catch (error: unknown) {
      result = { kind: "warning", models: [], message: `无法获取模型目录。 ${errorMessage(error)}` };
    }
    if (owner === conversation && discovered().get(route) === pending) {
      discovered.set(new Map(discovered()).set(route, result));
    }
  }

  function openModelPicker() {
    refreshModelCatalog();
    void discoverModels(modelProviderOverride(), false);
  }

  function chooseModel(value: string | null) {
    const action = discoveryActions().find((candidate) => candidate.value === value);
    if (action) {
      void discoverModels(action.provider, true);
    } else if (value === customModelValue) {
      batch(() => {
        modelDraft.set(model()?.option.model ?? "");
        editingModel.set(true);
      });
    } else if (value !== null) {
      const selected = modelOptions().get(value);
      if (selected) {
        const configured = catalog()?.current;
        selectModel(configured && modelKey(configured) === value ? undefined : { option: selected, route: "explicit" });
        discoveryFeedback.set(undefined);
      }
    }
  }

  function saveModel() {
    const id = modelDraft().trim();
    const selection = model();
    const provider = selection ? selection.option.provider : catalog()?.configuredProvider;
    const option = provider == null ? { model: id } : { model: id, provider };
    const current = catalog()?.current;
    const route = selection?.route ?? "configured";
    const override = id && (route === "explicit" || !current || modelKey(option) !== modelKey(current));
    selectModel(override ? { option, route } : undefined);
    editingModel.set(false);
  }

  function changeComposerPopup(popup: ComposerPopup, open: boolean) {
    if (!open && composerPopup() !== popup) return;
    batch(() => {
      composerPopup.set(open ? popup : undefined);
      if (!open || popup === "context") editingModel.set(false);
    });
  }

  effect(() => {
    if (locked()) {
      batch(() => {
        composerPopup.set(undefined);
        projectMenu.set(undefined);
        editingModel.set(false);
      });
    }
    if (runningTurn()?.kind === "sending") {
      keymap.bind("escape", stop, { when: "always", overFocused: true });
    }
  });
  keymap.bind("mod+n", () => { void openIndependentChat(); }, { when: "always" });
  keymap.bind("mod+,", () => openSettings("general", true), { when: "always", overFocused: true });
  keymap.bind("mod+alt+b", toggleWorkspace, { when: "always", overFocused: true });
  effect(() => {
    void reloadProjects().finally(() => activity.set({ kind: "idle" }));
    void refreshRecentSessions();
  });

  const deleteDescription = computed(() => {
    const target = deleteTarget();
    if (!target) return "";
    return `将从 Yoke 删除「${target.project.name}」及其 ${target.chatCount} 个聊天。删除后无法恢复，磁盘上的项目文件会保留。`;
  });

  const conversationColumn = "w-full max-w-[768px] mx-auto px-6";

  return (
    <View class="flex-1 flex-row" onLayout={({ bounds }) => frameWidth.set(bounds.size.width)}>
      <View class="shrink-0 flex-col border-r" accessibilityElementsHidden={settingsOpen()}
        style={{ width: sidebarWidth(), display: settingsOpen() ? "none" : "flex", backgroundColor: desktopColors.sidebar, borderColor: desktopColors.rule }}>
        <View class={`h-14 shrink-0 flex-row items-center ${sidebarCollapsed() ? "justify-center" : "justify-between px-4"}`}>
          <If when={!sidebarCollapsed()}>
            <Text class="text-xl font-bold" style={{ color: desktopColors.ink, letterSpacing: -0.7 }}>Yoke</Text>
          </If>
          <IconButton
            ref={(node) => { sidebarToggle = node; }}
            testID="toggle-sidebar"
            icon={PanelLeft}
            size="lg"
            accessibilityState={{ expanded: !sidebarCollapsed() }}
            accessibilityLabel={sidebarCollapsed() ? "展开侧栏" : "收起侧栏"}
            tooltip={sidebarCollapsed() ? "展开侧栏" : "收起侧栏"}
            onPress={() => batch(() => {
              projectMenu.set(undefined);
              sidebarCollapsed.update((collapsed) => !collapsed);
            })}
          />
        </View>

        <View class={`shrink-0 pb-5 ${sidebarCollapsed() ? "items-center" : "px-3"}`}>
          <Button
            testID="new-conversation"
            accessibilityLabel="新建聊天"
            tooltip={`新建不关联项目的聊天 · ${keymap.label("mod+n")}`}
            variant="outline"
            size="lg"
            icon={SquarePen}
            style={{
              backgroundColor: desktopColors.paper, backgroundImage: "none", boxShadow: "none", borderColor: desktopColors.rule,
              ...(sidebarCollapsed() ? { width: 34, paddingHorizontal: 0 } : { justifyContent: "flex-start" }),
            }}
            disabled={locked()}
            onPress={() => { void openIndependentChat(); }}
          >
            {sidebarCollapsed() ? undefined : "新建聊天"}
          </Button>
        </View>

        <View
          class="min-h-0 flex-1 flex-col"
          style={{ display: sidebarCollapsed() ? "none" : "flex" }}
          accessibilityElementsHidden={sidebarCollapsed()}
        >
          <View class="shrink-0 flex-row items-center justify-between gap-2 px-4 pb-1">
            <Text testID="projects-heading" role="header" class="text-xs font-semibold" style={{ color: desktopColors.quiet }}>
              项目
            </Text>
            <IconButton
              ref={(node) => { addProjectButton = node; }}
              testID="add-project"
              accessibilityLabel="添加项目"
              tooltip="选择项目文件夹"
              variant="ghost"
              size="sm"
              icon={Plus}
              disabled={locked()}
              onPress={() => { void changeProject(); }}
            />
          </View>

          <ProjectSidebar
            projects={projects().active}
            selectedPath={project()?.path}
            activeId={settingsOpen() ? undefined : activeId()}
            sessions={sessions()}
            recent={recentSessions()}
            expanded={projectExpanded()}
            menuPath={projectMenu()}
            disabled={locked()}
            onOpenProject={(path) => { void changeProject(path); }}
            onOpenChat={(path, id) => { void (path ? changeProject(path, id) : openIndependentChat(id)); }}
            onMenuChange={changeProjectMenu}
            onAction={(path, action) => { void projectAction(path, action); }}
          />
          <If when={!settingsOpen() && projectError()}>
            <View class="gap-2 border-t border-border p-4">
              <Text role="alert" class="text-xs text-destructive">{projectError()}</Text>
              <Button size="sm" variant="outline" disabled={locked()} onPress={() => { void refreshSidebar(); }}>刷新项目列表</Button>
            </View>
          </If>
          <If when={historyError() || recentError()}>
            <View class="gap-2 border-t border-border p-4">
              <Text role="alert" class="text-xs text-destructive">{historyError() || recentError()}</Text>
              <Button size="sm" variant="outline" onPress={() => {
                void refreshSessions();
                void refreshRecentSessions();
              }}>
                重新加载聊天记录
              </Button>
            </View>
          </If>
        </View>
        <If when={sidebarCollapsed()}><View class="flex-1" /></If>
        <View
          class={`shrink-0 border-t py-2.5 ${sidebarCollapsed() ? "items-center" : "px-3"}`}
          style={{ borderColor: desktopColors.rule }}
        >
          <Button
            testID="open-settings"
            accessibilityLabel="设置"
            tooltip={`设置 · ${keymap.label("mod+,")}`}
            variant="ghost"
            size="lg"
            icon={Settings}
            style={[
              sidebarCollapsed()
                ? { width: 34, borderWidth: 0, paddingHorizontal: 0 }
                : { justifyContent: "flex-start", borderWidth: 0, paddingHorizontal: 8 },
              settingsOpen() ? {
                backgroundColor: desktopColors.selected,
                backgroundImage: "none",
                boxShadow: "none",
              } : null,
            ]}
            selected={settingsOpen()}
            disabled={locked()}
            onPress={() => openSettings()}
          >
            {sidebarCollapsed() ? undefined : "设置"}
          </Button>
        </View>
      </View>

      <ResizablePanelGroup axis="horizontal" class="min-h-0 min-w-0 w-auto flex-1" style={{ pointerEvents: "box-none", zIndex: 1 }}
        handleClass="bg-border group-hover:bg-ring group-active:bg-primary"
        handleThumbClass="h-6 w-0.5 rounded-full bg-muted-foreground opacity-40 group-hover:opacity-80"
        handleAccessibilityLabel="调整右侧栏宽度">
      <ResizablePanel minSize={workspaceInline() ? minConversationWidth : 0} class="min-h-0">
      <View class="min-w-0 flex-1" style={{ backgroundColor: desktopColors.workspace }} onLayout={({ bounds }) => compactSettings.set(bounds.size.width < 600)}>
      <If when={settingsOpen()}>
        <SettingsPage
          archived={projects().archived}
          compact={compactSettings()}
          initialSection={initialSettingsSection}
          appearance={appearance()}
          onAppearanceChange={changeAppearance}
          disabled={locked()}
          error={projectError()}
          backButtonRef={(node) => {
            settingsBackButton = node;
            if (node && focusOnSettingsOpen) {
              focusOnSettingsOpen = false;
              node.focus();
            }
          }}
          onBack={closeSettings}
          loadUsage={(boundaries) => conversation.usageByDay(boundaries)}
          fetchModels={(...args) => conversation.fetchProviderModels(...args)}
          onSaveProviders={() => refreshModelCatalog(true)}
          onRefresh={() => { void refreshSidebar(); }}
          onRestore={(path) => { void changeArchive(path, false); }}
          onDelete={(entry) => { if (!locked()) deleteTarget.set(entry); }}
        />
      </If>
      <View
        class="min-w-0 flex-1 flex-col"
        style={{ display: settingsOpen() ? "none" : "flex" }}
        accessibilityElementsHidden={settingsOpen()}
      >
      <If when={sidebarCollapsed() && (projectError() || historyError() || recentError())}>
        <View class={`${conversationColumn} flex-row items-center justify-between gap-2 py-2`}>
          <Text role="alert" class="min-w-0 flex-1 text-sm text-destructive">{projectError() || historyError() || recentError()}</Text>
          <Button size="sm" variant="outline" onPress={() => sidebarCollapsed.set(false)}>展开侧栏</Button>
        </View>
      </If>
      <View class="flex-1 min-w-0">
        <View class="h-14 shrink-0 flex-row items-center gap-2 border-b px-4" style={{ borderColor: landing() ? "transparent" : desktopColors.rule, backgroundColor: desktopColors.workspace }}>
          <View class="min-w-0 flex-1">
            <If when={!landing()}>
              <View class="min-w-0 flex-row items-center gap-2">
                <If when={project()}>
                  {(current) => (
                    <View class="shrink flex-row items-center gap-2">
                      <Icon icon={Folder} tint={desktopColors.quiet} size={15} />
                      <Text class="max-w-32 shrink truncate text-sm text-muted-foreground" tooltip={current().displayPath}>{current().name}</Text>
                      <View style={{ width: 1, height: 14, backgroundColor: desktopColors.rule }} />
                    </View>
                  )}
                </If>
                <Text role="header" class="min-w-0 flex-1 truncate text-sm font-semibold text-foreground" tooltip={title()}>{title()}</Text>
              </View>
            </If>
          </View>
          <If when={project()}><IconButton
            testID="toggle-workspace-pane"
            ref={(node) => { workspaceToggle = node; }}
            icon={PanelRight}
            size="sm"
            accessibilityLabel={workspaceVisible() ? "收起右侧面板" : "打开右侧面板"}
            accessibilityState={{ expanded: workspaceVisible() }}
            tooltip={`${workspaceVisible() ? "收起右侧面板" : "打开右侧面板"} · ${keymap.label("mod+alt+b")}`}
            style={{ backgroundColor: workspaceVisible() ? desktopColors.selected : "transparent" }}
            onPress={toggleWorkspace}
          /></If>
        </View>

        <List
          ref={(node) => { transcript = node; }}
          testID="transcript"
          accessibilityLabel="聊天消息"
          accessibilityElementsHidden={landing()}
          class="min-h-0 flex-1"
          style={{ display: landing() ? "none" : "flex" }}
          each={messages()}
          estimatedItemSize={200}
          maintainVisibleContentPosition={{ autoscrollToBottomThreshold: 40 }}
          initialScrollAtEnd
          contentClass="pt-8 pb-4"
          footer={
            <If when={runningTurn()}>
              {(turn) => (
                <View class={`${conversationColumn} gap-4 pb-3`}>
                  <Prompt text={turn().prompt} />
                  <TurnActivity reasoning={streamingReasoning()} tools={streamingTools()} live />
                </View>
              )}
            </If>
          }
          empty={
            <If when={!runningTurn()}>
              <View class={`${conversationColumn} pt-8`}>
                <Text class="text-sm text-muted-foreground">
                  {activity().kind === "opening" ? "正在打开聊天…" : "此聊天还没有消息。"}
                </Text>
              </View>
            </If>
          }
        >
          {(message) => (
            <View class={conversationColumn}>
              <ChatTurn message={message()} />
            </View>
          )}
        </List>

        <If when={landing()}><View class="min-h-0 flex-1" /></If>
        <View class={`${conversationColumn} shrink-0 gap-3 pb-5`}>
          <If when={landing()}>
            <View class="items-center pb-5">
              <Text role="header" class="font-semibold" style={{ color: desktopColors.ink, fontSize: 26, lineHeight: 34 }}>{independentChat() ? "新建聊天" : "开始新的任务"}</Text>
            </View>
          </If>
          <If when={landing()}>
            <View class="self-start">
              <Select value={draftScope()} disabled={locked()} onChange={({ value }) => {
                if (value === addProjectValue) void changeProject();
                else if (value === independentChatValue) void openIndependentChat();
                else if (value && value !== project()?.path) void changeProject(value);
              }}>
                <SelectTrigger testID="draft-project" accessibilityLabel={project() ? `任务项目：${project()?.displayPath}` : "不关联项目"}
                  displayTitle={project()?.name ?? "不关联项目"}
                  icon={project() ? Folder : undefined} variant="outline" style={{ ...composerPickerStyle, width: 160 }} />
                <SelectContent minWidth={200} cover={false}>
                  <SelectItem value={independentChatValue}>不关联项目</SelectItem>
                  <Each of={projects().active} key={(entry) => entry.path}>
                    {(entry) => <SelectItem value={entry().path}>{entry().name}</SelectItem>}
                  </Each>
                  <SelectItem value={addProjectValue}>添加项目…</SelectItem>
                </SelectContent>
              </Select>
            </View>
          </If>
          <If when={turnStatus()}>
            {(status) => (
              <View class="flex-row items-center gap-2 px-1">
                <Spinner size="sm" tint={colors.mutedForeground} />
                <Text class="text-sm text-muted-foreground" accessibilityLiveRegion="polite">{status()}</Text>
              </View>
            )}
          </If>
          <If when={approval()}>
            {(request) => (
              <Card testID="approval-request" role="alert" class="px-4" style={{ gap: 12, borderColor: colors.warning }}>
                <View class="flex-row items-center gap-2">
                  <Icon icon={TriangleAlert} size={16} tint="warning" />
                  <Text class="text-sm font-semibold" style={{ color: colors.warning }}>需要批准 · {request().tool}</Text>
                </View>
                <Scroll class="max-h-24">
                  <Text class="text-sm text-foreground" style={{ userSelect: "text" }}>{request().summary}</Text>
                </Scroll>
                <View class="flex-row flex-wrap justify-end items-center gap-2">
                  <Button
                    testID="deny-approval"
                    ref={(node) => { denyButton = node; }}
                    variant="outline"
                    onPress={() => resolveApproval(false)}
                  >
                    拒绝
                  </Button>
                  <If when={request().reuseLabel}>
                    <Button testID="approve-command-prefix" variant="outline" onPress={() => resolveApproval(true, true)}>
                      {request().reuseLabel}
                    </Button>
                  </If>
                  <Button testID="approve-once" onPress={() => resolveApproval(true)}>
                    批准一次
                  </Button>
                </View>
              </Card>
            )}
          </If>
          <If when={warning()}>
            <Text role="alert" class="text-xs" style={{ color: colors.warning }}>{warning()}</Text>
          </If>
          <If when={notice()}>
            {(current) => (
              <Text
                role="alert"
                class={current().kind === "error" ? "text-xs text-destructive" : "text-xs text-muted-foreground"}
              >
                {noticeText(current())}
              </Text>
            )}
          </If>
          <Card
            class="px-3"
            style={{
              gap: 7,
              paddingTop: 10,
              paddingBottom: 10,
              borderRadius: 16,
              backgroundColor: desktopColors.paper,
              borderColor: composerFocused() ? desktopColors.focus : desktopColors.rule,
              ...motion.transition("border-color", "fast"),
            }}
          >
            <If when={draft().files.length > 0}>
              <Scroll horizontal class="shrink-0" contentClass="flex-row items-center gap-2 p-1">
                <Each of={draft().files} key={(file) => file.path}>
                  {(file) => (
                    <View class="shrink-0 flex-row items-center gap-2 rounded-(--radius) bg-muted pl-2.5 pr-1 py-1">
                      <Icon icon={File} size={14} tint="muted-foreground" />
                      <Text class="max-w-36 truncate text-xs text-foreground">{file().name}</Text>
                      <IconButton
                        testID="remove-attachment"
                        accessibilityLabel={`移除附件：${file().name}`}
                        tooltip={`移除 ${file().name}`}
                        icon={X}
                        size="xs"
                        disabled={locked()}
                        onPress={() => removeAttachment(file().path)}
                      />
                    </View>
                  )}
                </Each>
              </Scroll>
            </If>

            <Input
              testID="composer"
              accessibilityLabel="消息"
              ref={(node) => { composer = node; }}
              autoFocus
              multiline
              grow={6}
              variant="ghost"
              readonly={locked()}
              autoCapitalize="none"
              autoCorrect={false}
              value={draft().text}
              onChange={({ value }) => draft.update((current) => ({ ...current, text: value }))}
              onFocus={() => composerFocused.set(true)}
              onBlur={() => composerFocused.set(false)}
              onSubmit={({ text }) => { void send(text); }}
              placeholder={independentChat() ? "问个问题，或描述你想做的事" : "描述任务，或问一个关于代码的问题"}
              submitBehavior="submit"
              style={{ minHeight: 48, borderWidth: 0, paddingHorizontal: 5, paddingTop: 7, fontSize: 15 }}
              focusStyle={{ outlineWidth: 0 }}
              focusWithinStyle={{ outlineWidth: 0 }}
            />

            <View class="flex-row items-center justify-between gap-2 min-w-0">
              <View class="shrink-0 flex-row items-center gap-1">
                <IconButton
                  ref={(node) => { attachmentButton = node; }}
                  testID="add-attachment"
                  accessibilityLabel="添加附件"
                  tooltip="添加附件 · 图片、PDF 或文本"
                  icon={Plus}
                  size="lg"
                  disabled={locked() || editingModel()}
                  onPress={() => { void addAttachments(); }}
                />
                <Select
                  value={permission().value}
                  disabled={locked() || editingModel()}
                  onChange={({ value }) => {
                    const selected = permissions.find((option) => option.value === value);
                    if (selected) permission.set(selected);
                  }}
                >
                  <SelectTrigger
                    testID="permission-mode"
                    accessibilityLabel={`工具权限：${permission().title}。${permission().detail}`}
                    variant="outline"
                    style={{ ...composerPickerStyle, width: 94 }}
                  />
                  <SelectContent minWidth={140}>
                    <Each of={permissions}>
                      {(option) => <SelectItem value={option().value}>{option().title}</SelectItem>}
                    </Each>
                  </SelectContent>
                </Select>
              </View>

              <View class="min-w-0 flex-row shrink items-center justify-end gap-1">
                <ContextButton
                  usage={messages().at(-1)?.context}
                  hasMessages={messages().length > 0}
                  open={composerPopup() === "context"}
                  onOpenChange={(open) => changeComposerPopup("context", open)}
                />
                <Popover
                  open={composerPopup() === "model"}
                  onOpenChange={({ open }) => changeComposerPopup("model", open)}
                  onOpen={openModelPicker}
                >
                  <PopoverTrigger>
                    <Button
                      testID="model-settings"
                      variant="ghost"
                      size="sm"
                      accessibilityLabel={`模型：${modelName()}，思考深度：${reasoning().title}`}
                      accessibilityHint="打开模型与思考深度设置"
                      disabled={locked()}
                      style={{
                        flexShrink: 1,
                        maxWidth: 216,
                        minWidth: 0,
                        height: 32,
                        paddingHorizontal: 8,
                        backgroundColor: composerPopup() === "model" ? colors.muted : "transparent",
                      }}
                    >
                      <Text class="min-w-0 shrink truncate text-xs font-medium text-foreground">
                        {currentModel()?.model ?? "选择模型"}
                      </Text>
                      <If when={reasoning().value !== "default"}>
                        <Text class="shrink-0 text-xs text-muted-foreground">· {reasoning().title}</Text>
                      </If>
                      <Icon icon={ChevronDown} size={14} tint="muted-foreground" />
                    </Button>
                  </PopoverTrigger>
                  <PopoverContent placement="top" align="end" offset={9} margin={12} width={288}>
                    <View class="gap-3">
                      <View class="gap-1.5">
                        <View class="flex-row items-center justify-between gap-2">
                          <Text class="text-xs font-semibold text-foreground">模型</Text>
                          <If when={usesGlobalModelCatalog() && !editingModel()}>
                            <Button variant="ghost" size="sm"
                              disabled={discovered().get("")?.kind === "loading"}
                              onPress={() => { void discoverModels("", true); }}>
                              刷新模型
                            </Button>
                          </If>
                        </View>
                        <If when={editingModel()} else={
                          <Command
                            testID="model-picker"
                            items={modelMenuItems()}
                            accessibilityLabel="模型列表"
                            searchAccessibilityLabel="搜索模型"
                            placeholder="搜索模型"
                            autoFocus
                            onSelect={({ id }) => chooseModel(id)}
                            onCancel={() => changeComposerPopup("model", false)}
                            searchPrefix={<Icon icon={Search} size={14} tint={desktopColors.quiet} />}
                            searchBarClass="focus-within:border-ring"
                            searchBarStyle={{
                              flexDirection: "row", alignItems: "center",
                              gap: 6, paddingHorizontal: 8, marginBottom: 4, borderRadius: 7,
                              borderWidth: 1, borderColor: desktopColors.rule, backgroundColor: desktopColors.sidebar,
                            }}
                            searchClass="min-w-0 flex-1"
                            searchStyle={[modelSearchLook.searchStyle, {
                              marginBottom: 0, paddingHorizontal: 0, borderWidth: 0,
                              boxShadow: "none", backgroundColor: "transparent",
                            }]}
                            listStyle={{ maxHeight: 170 }}
                            itemClass={modelListLook.itemClass}
                            itemStyle={modelListLook.itemStyle}
                            separatorStyle={{ height: 1, backgroundColor: desktopColors.rule }}
                            empty={<ListboxEmpty label="没有匹配的模型" />}
                            renderGroup={(group) => <ListboxHeader group={{ title: group.heading }} />}
                            renderItem={(item) => {
                              const option = modelOptions().get(item.id);
                              return (
                                <View class="min-h-8 min-w-0 flex-row items-center gap-2 px-2">
                                  <Text class="min-w-0 flex-1 truncate text-sm text-foreground">{option?.model ?? item.label}</Text>
                                  <If when={option?.provider}>
                                    <Text class="min-w-0 truncate text-xs text-muted-foreground" style={{ maxWidth: "35%" }}>{option?.provider}</Text>
                                  </If>
                                  <View class="w-4 shrink-0 items-center">
                                    <If when={item.checked}><Icon icon={Check} size={14} tint={desktopColors.brand} /></If>
                                  </View>
                                </View>
                              );
                            }}
                          />
                        }>
                          <View class="gap-2">
                            <Input
                              testID="model-override"
                              accessibilityLabel="指定模型"
                              autoFocus
                              autoCapitalize="none"
                              autoCorrect={false}
                              placeholder={currentModel()?.model ?? "输入模型 ID"}
                              value={modelDraft()}
                              onChange={({ value }) => modelDraft.set(value)}
                              onSubmit={saveModel}
                              submitBehavior="submit"
                            />
                            <View class="flex-row justify-end gap-1">
                              <Button variant="ghost" size="sm" onPress={() => editingModel.set(false)}>取消</Button>
                              <Button variant="outline" size="sm" onPress={saveModel}>应用</Button>
                            </View>
                          </View>
                        </If>
                        <If when={modelDiscoveryFeedback()}>
                          {(status) => (
                            <Text
                              testID="model-discovery-status"
                              role={status().warning ? "alert" : "summary"}
                              class="text-xs"
                              style={{ color: status().warning ? colors.warning : colors.mutedForeground }}
                            >
                              {status().message}
                            </Text>
                          )}
                        </If>
                      </View>
                      <View class="h-px" style={{ backgroundColor: colors.line }} />
                      <ReasoningSlider option={reasoning()} onChange={reasoning.set} />
                    </View>
                  </PopoverContent>
                </Popover>
                <If when={runningTurn()} else={
                  <RoundButton
                    testID="send-message"
                    accessibilityLabel="发送"
                    tooltip={`发送 · ${keymap.label("enter")}`}
                    side={32}
                    disabled={!canSend()}
                    onPress={() => { void send(); }}
                    style={{ flexShrink: 0, backgroundColor: colors.foreground, backgroundImage: "none", borderWidth: 0, boxShadow: "none" }}
                    hoverStyle={{ opacity: 0.85 }}
                    disabledStyle={{ backgroundColor: colors.muted, opacity: 1 }}
                  >
                    <Icon icon={ArrowUp} size={16} tint={canSend() ? colors.background : colors.mutedForeground} />
                  </RoundButton>
                }>
                  {(turn) => (
                    <RoundButton
                      testID="stop-turn"
                      accessibilityLabel={turn().kind === "stopping" ? "正在停止" : "停止"}
                      tooltip="停止 · Esc"
                      side={32}
                    variant="secondary"
                      disabled={turn().kind === "stopping"}
                      onPress={stop}
                    style={{ flexShrink: 0, backgroundColor: colors.secondary, backgroundImage: "none", borderWidth: 0, boxShadow: "none" }}
                    >
                      <View class="size-2.5 rounded-sm bg-foreground" />
                    </RoundButton>
                  )}
                </If>
              </View>
            </View>
          </Card>
        </View>
        <If when={landing()}><View class="min-h-0" style={{ flexGrow: 1.5 }} /></If>
      </View>
      </View>
      </View>

      </ResizablePanel>
      {/* Reserve space for the workspace without remounting it when the window narrows. */}
      <ResizablePanel visible={workspaceInline()} fixed class="min-h-0" style={{ pointerEvents: "none" }}
        size={preferredWorkspaceWidth() ?? Math.min(630, Math.round(frameWidth() * 0.42))}
        minSize={minWorkspaceWidth} maxSize={workspaceMax()}
        onResize={({ size }) => preferredWorkspaceWidth.set(size)}>
        <View class="min-h-0 flex-1" onLayout={({ bounds }) => inlineWorkspaceWidth.set(bounds.size.width)} />
      </ResizablePanel>
      </ResizablePanelGroup>

      <If when={workspaceVisible()}>
        <WorkspacePane
          projectPath={project()?.path ?? ""}
          frameWidth={frameWidth()}
          width={narrowFrame() ? Math.min(540, Math.max(280, frameWidth() - 40)) : inlineWorkspaceWidth()}
          running={busy()}
          overlay={narrowFrame()}
          tab={workspaceTab()}
          onTabChange={workspaceTab.set}
          loadFiles={(path) => conversation.workspaceFiles(path)}
          loadPreview={(path) => conversation.workspaceFilePreview(path)}
          loadGit={() => conversation.gitStatus()}
          loadDiff={(path, group) => conversation.gitDiff(path, group)}
          onClose={() => { workspaceOpen.set(false); workspaceToggle?.focus(); }}
        />
      </If>

      <Dialog
        open={!!deleteTarget()}
        onOpen={() => cancelDeleteButton?.focus()}
        onOpenChange={({ open }) => { if (!open) deleteTarget.set(undefined); }}
      >
        <DialogContent
          testID="project-delete-dialog"
          role="alertdialog"
          accessibilityLabel="删除归档项目？"
          accessibilityDescription={deleteDescription()}
          animation={reduceMotion() ? "none" : "fade"}
          closeOnBackdropPress={false}
          width={400}
        >
          <DialogTitle>删除归档项目？</DialogTitle>
          <Text testID="project-delete-details" class="text-sm leading-6 text-muted-foreground">
            {deleteDescription()}
          </Text>
          <DialogFooter>
            <Button
              ref={(node) => { cancelDeleteButton = node; }}
              testID="cancel-delete-project"
              onPress={() => deleteTarget.set(undefined)}
            >
              取消
            </Button>
            <Button
              testID="confirm-delete-project"
              variant="destructive"
              onPress={() => { void confirmDeleteProject(); }}
            >
              删除项目
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </View>
  );
}

function Desktop() {
  const open = signal(true);
  if (platform.os === "macos") {
    cleanup(host.on("reopen", () => {
      const window = Window.get("main");
      if (window) window.focus();
      else open.set(true);
    }));
  }

  return (
    <Window
      id="main"
      title="Yoke"
      open={open()}
      onOpenChange={({ open: visible }) => open.set(visible)}
      defaultSize={{ width: 1120, height: 760 }}
      minSize={{ width: 680, height: 480 }}
    >
      {Chat}
    </Window>
  );
}

mount(Desktop);
