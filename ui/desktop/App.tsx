import { batch, cleanup, Clipboard, computed, effect, host, Image, keymap, LayoutAnimation, List, mount, openUrl, platform, reduceMotion, Scroll, setColorScheme, signal, Storage, Text, View } from "nsh";
import type { InputRef, ListRef, PasteEvent, ViewRef } from "nsh";
import { Command, ResizablePanel, ResizablePanelGroup } from "nsh/base";
import { Application, Window } from "nsh/desktop";
import { Conversation, notifyTurnComplete, setAppIcon } from "yoke/native";

import { ChatHeader } from "./ChatHeader";
import { ContextButton } from "./ContextButton";
import { ProjectSidebar } from "./ProjectSidebar";
import type { ArchivedProject, ProjectAction, Projects } from "./ProjectSidebar";
import { SelectableContent } from "./SelectableContent";
import { SettingsPage } from "./SettingsPage";
import { SessionFooter, sessionStats, type StatsPopover } from "./SessionFooter";
import { desktopShortcuts } from "./shortcuts";
import { ChatTurn, Prompt } from "./Transcript";
import type { Message, TraceItem } from "./Transcript";
import { TurnActivity } from "./TurnActivity";
import { TurnNavigator, turnPreview, type TurnMarker } from "./TurnNavigator";
import { WorkspacePane } from "./WorkspacePane";
import type { WorkspaceTab } from "./WorkspacePane";
import { httpUrl, localPreviewUrl, workspaceFileTarget, type WorkspaceFileTarget } from "./workspace-links";
import { colors, motion, selectTheme } from "./shadcn/theme";
import { desktopColors, desktopTheme } from "./theme";
import type { DesktopAppearance } from "./theme";
import { Button, IconButton, RoundButton } from "./shadcn/ui/button";
import { Card } from "./shadcn/ui/card";
import { Input } from "./shadcn/ui/input";
import { ArrowUp, Check, ChevronDown, ChevronLeft, ChevronRight, File, Folder, Icon, PanelLeft, Plus, RotateCcw, Search, Settings, SquarePen, TriangleAlert, X } from "./shadcn/ui/lib/icons";
import { ListboxEmpty, listboxProps, listboxSearch } from "./shadcn/ui/lib/listbox";
import { Popover, PopoverContent, PopoverTrigger } from "./shadcn/ui/popover";
import { Select, SelectContent, SelectItem, SelectTrigger } from "./shadcn/ui/select";
import { ReasoningPicker } from "./ReasoningPicker";
import { Spinner } from "./shadcn/ui/spinner";

setColorScheme("system");
selectTheme(desktopTheme);

const appearanceKey = "desktop.appearance";
const addProjectValue = "add-project";
const independentChatValue = "independent-chat";
const minConversationWidth = 320;
const minWorkspaceWidth = 320;
const maxWorkspaceWidth = 880;
const pastedImageReadLimit = 128 * 1024 * 1024;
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

type ComposerPopup = "model" | "context" | StatsPopover;

type Activity =
  | { kind: "idle" }
  | { kind: "compacting" }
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

function imageAttachment(file: Attachment) {
  return /\.(png|jpe?g|gif|webp|bmp)$/i.test(file.name) || /\.(png|jpe?g|gif|webp|bmp)$/i.test(file.path);
}

function attachmentImageUrl(path: string) {
  const windowsPath = /^[a-z]:[\\/]|^\\\\/i.test(path);
  const normalized = (windowsPath ? path.replace(/\\/g, "/") : path)
    .replace(/^\/\/\?\/UNC\//i, "//").replace(/^\/\/\?\//, "");
  const encoded = normalized.split("/").map((part, index) =>
    index === 0 && /^[a-z]:$/i.test(part) ? part : encodeURIComponent(part),
  ).join("/");
  return normalized.startsWith("//") ? `file:${encoded}` : `file://${encoded.startsWith("/") ? "" : "/"}${encoded}`;
}

function AttachmentPreview(props: { file: Attachment }) {
  const loaded = signal(false);
  const failed = signal(false);
  return (
    <View testID="attachment-preview" class="shrink-0 items-center justify-center overflow-hidden rounded-md"
      style={{ width: 52, height: 52, backgroundColor: desktopColors.paper, borderWidth: 1, borderColor: desktopColors.rule }}>
      <If when={!failed()} else={<Icon icon={File} size={18} tint="muted-foreground" />}>
        <Image
          testID={loaded() ? "attachment-preview-loaded" : "attachment-preview-image"}
          accessibilityLabel={`图片附件：${props.file.name}`}
          src={attachmentImageUrl(props.file.path)}
          style={{ width: 50, height: 50, objectFit: "contain" }}
          onLoad={() => loaded.set(true)}
          onError={() => failed.set(true)}
        />
      </If>
    </View>
  );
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
  const workspaceFile = signal<WorkspaceFileTarget | undefined>(undefined);
  const workspaceUrl = signal<string | undefined>(undefined);
  const appearance = signal<DesktopAppearance>("system");
  const projectExpanded = signal(true);
  const settingsOpen = signal(false);
  const projectMenu = signal<string | undefined>(undefined);
  const projectError = signal("");
  const sessions = signal<Session[]>([]);
  const recentSessions = signal<RecentSession[]>([]);
  const activeId = signal<string | undefined>(undefined);
  const messages = signal<Message[]>([]);
  const stats = computed(() => sessionStats(messages()));
  const compactedContext = signal<Message["context"]>(undefined);
  const compactionFeedback = signal("");
  const streamingTrace = signal<TraceItem[]>([]);
  const openProcesses = signal(new Set<number>());
  const transcriptHeight = signal(0);
  const transcriptAtEnd = signal(true);
  const visibleTurn = signal(0);
  const savedMarkers = computed(() => messages().map((message, index): TurnMarker => ({
    index,
    prompt: turnPreview(message.prompt, 80),
    reply: message.reply?.slice(0, 500) ?? "本轮已中断",
  })));
  const draft = signal(emptyDraft);
  const pendingImagePastes = signal(0);
  let imagePasteQueue: Promise<void> = Promise.resolve();
  const composerFocused = signal(false);
  const composerComposing = signal(false);
  const composerSelection = signal({ start: 0, end: 0 });
  const recalledSelection = signal<{ start: number; end?: number } | undefined>(undefined);
  const promptHistoryIndex = signal<number | undefined>(undefined);
  let promptHistory: string[] = [];
  try { promptHistory = Conversation.promptHistory(); } catch {}
  let submittedPrompts = [...promptHistory];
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
  const providerMenu = signal(false);
  const browsedProvider = signal("");
  const modelSearch = signal("");
  const composerPopup = signal<ComposerPopup | undefined>(undefined);
  const footerPopup = () => {
    const popup = composerPopup();
    return popup === "session-stats" || popup === "session-usage" ? popup : undefined;
  };
  const permission = signal<(typeof permissions)[number]>(permissions[0]);
  const selectedEffort = signal<string | undefined>(undefined);
  let refreshId = 0;
  let recentRefreshId = 0;
  let notificationNavigationRevision = 0;
  let attachmentImportRevision = 0;
  let composer: InputRef | undefined;
  let transcript: ListRef | undefined;
  let denyButton: ViewRef | undefined;
  let addProjectButton: ViewRef | undefined;
  let sidebarToggle: ViewRef | undefined;
  let workspaceButton: ViewRef | undefined;
  let attachmentButton: ViewRef | undefined;
  let appearanceChanged = false;

  const title = computed(() =>
    sessions().find(({ id }) => id === activeId())?.title ||
    recentSessions().find(({ id }) => id === activeId())?.title ||
    messages()[0]?.prompt.trim().split("\n", 1)[0] ||
    "新建聊天"
  );
  const busy = () => activity().kind !== "idle";
  const canEditDraft = () => ["idle", "sending", "stopping"].includes(activity().kind);
  const runningTurn = () => {
    const turn = activity();
    return turn.kind === "sending" || turn.kind === "stopping" ? turn : undefined;
  };
  const turnMarkers = computed(() => {
    const saved = savedMarkers();
    const running = runningTurn();
    return running ? [...saved, { index: saved.length, prompt: turnPreview(running.prompt, 80), reply: "正在执行" }] : saved;
  });
  const activeTurn = () => Math.max(0, Math.min(turnMarkers().length - 1,
    transcriptAtEnd() ? turnMarkers().length - 1 : visibleTurn(),
  ));

  function jumpToTurn(index: number) {
    const animated = !reduceMotion();
    batch(() => {
      visibleTurn.set(index);
      transcriptAtEnd.set(index === turnMarkers().length - 1);
    });
    if (index < messages().length) transcript?.scrollToIndex({ index, viewPosition: 0, animated });
    else transcript?.scrollToEnd({ animated });
  }

  function toggleProcess(index: number) {
    openProcesses.update((previous) => {
      const next = new Set(previous);
      if (next.has(index)) next.delete(index);
      else next.add(index);
      return next;
    });
  }

  const approval = () => runningTurn()?.approvals[0];
  const landing = () => !activeId() && !messages().length && !runningTurn() && activity().kind !== "opening";
  const narrowFrame = () => frameWidth() < 1080;
  const independentChat = () => project() === undefined;
  const draftScope = () => project()?.path ?? independentChatValue;
  const sidebarWidth = () => sidebarCollapsed() ? 56 : 224;
  const canBrowseFiles = () => !!project() || !!activeId();
  const activeWorkspaceTab = () => canBrowseFiles() ? workspaceTab() : "web";
  const workspaceInline = () => workspaceOpen() && !narrowFrame();
  const workspaceMax = () => Math.max(minWorkspaceWidth,
    Math.min(maxWorkspaceWidth, frameWidth() - sidebarWidth() - minConversationWidth));

  function closeWorkspace() {
    workspaceOpen.set(false);
    workspaceButton?.focus();
  }

  function toggleWorkspace() {
    if (workspaceOpen()) closeWorkspace();
    else workspaceOpen.set(true);
  }

  function openChatLink(href: string) {
    const web = httpUrl(href);
    if (web) {
      const url = localPreviewUrl(web.href);
      if (url) {
        batch(() => {
          workspaceUrl.set(url);
          workspaceTab.set("web");
          workspaceOpen.set(true);
        });
      } else {
        void openUrl(web.href);
      }
      return;
    }
    if (!canBrowseFiles()) return;
    const file = workspaceFileTarget(href, conversation.project().path);
    if (!file) return;
    batch(() => {
      workspaceFile.set(file);
      workspaceTab.set("files");
      workspaceOpen.set(true);
    });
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
    if (streamingTrace().some(({ tool }) => tool && (tool.stage === "running" || tool.stage === "reviewing" || tool.stage === "preparing"))) {
      return "正在调用工具…";
    }
    return streamingTrace().some(({ kind }) => kind === "reasoning") ? "正在思考…" : "正在处理…";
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
  const reasoningInfo = computed(() => {
    // A refreshed listing can change the capabilities of the selected model.
    discovered();
    const selection = model();
    const configured = catalog();
    return Conversation.modelReasoning(selection?.option.model ?? configured?.current?.model ?? "", modelProviderOverride());
  });
  const effort = () => {
    const selected = selectedEffort();
    return selected && reasoningInfo().levels.includes(selected) ? selected : undefined;
  };
  const activeDepth = () => effort() ?? reasoningInfo().defaultLevel;
  const depthCaption = () => activeDepth() ?? (reasoningInfo().levels.length ? "Default" : undefined);
  const depthIndex = () => reasoningInfo().levels.indexOf(activeDepth() ?? "");
  function changeDepth(index: number) {
    const level = reasoningInfo().levels[index];
    if (level) selectedEffort.set(level === reasoningInfo().defaultLevel ? undefined : level);
  }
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
  const providerOptions = computed(() => {
    const routes = new Set(catalog()?.providers ?? []);
    if (!catalog()?.configuredProvider || Array.from(modelOptions().values()).some((option) => !option.provider)) routes.add("");
    return Array.from(routes);
  });
  const modelMenuItems = computed(() => Array.from(modelOptions())
    .filter(([, option]) => (option.provider ?? "") === browsedProvider())
    .map(([id, option]) => ({ id, label: option.model, checked: id === currentModelKey() })));
  const modelDiscoveryFeedback = computed(() => {
    const feedback = discoveryFeedback();
    if (!feedback || feedback.provider !== browsedProvider()) return undefined;
    const state = discovered().get(feedback.provider);
    if (!state) return undefined;
    if (!feedback.explicit && Array.from(modelOptions().values()).some(
      (option) => (option.provider ?? "") === feedback.provider
    )) return undefined;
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
      ? `${prefix}已获取 ${state.models.length} 个模型。`
      : `${prefix}模型目录为空，可手动输入模型 ID。`;
    return { message, warning: false };
  });
  const modelName = () => {
    const current = currentModel();
    return current ? modelLabel(current) : "未选择";
  };
  const canSend = () => !busy() && !editingModel() && pendingImagePastes() === 0 && (!!draft().text.trim() || draft().files.length > 0);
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
    promptHistoryIndex.set(undefined);
    recalledSelection.set(undefined);
    draft.set(projectDrafts?.get(id) ?? emptyDraft);
    projectDrafts?.delete(id);
  }

  function invalidateImagePastes() {
    attachmentImportRevision += 1;
    pendingImagePastes.set(0);
    imagePasteQueue = Promise.resolve();
  }

  function showSession(id: string | undefined, exchanges: Message[], context?: Message["context"]) {
    notificationNavigationRevision += 1;
    invalidateImagePastes();
    activeId.set(id);
    workspaceFile.set(undefined);
    workspaceUrl.set(undefined);
    messages.set(exchanges);
    try { promptHistory = Conversation.promptHistory(); } catch {}
    const sessionPrompts = exchanges.map(({ prompt }) => prompt);
    const inSession = new Set(sessionPrompts);
    submittedPrompts = [...promptHistory.filter((prompt) => !inSession.has(prompt)), ...sessionPrompts].slice(-100);
    compactedContext.set(context);
    compactionFeedback.set("");
    openProcesses.set(new Set());
    visibleTurn.set(0);
    transcriptAtEnd.set(true);
    restoreDraft(id);
    refreshModelCatalog();
    model.set(undefined);
    discoveryFeedback.set(undefined);
    permission.set(permissions[0]);
    selectedEffort.set(undefined);
    warning.set("");
    notice.set(undefined);
    editingModel.set(false);
  }

  function activateConversation(next: Conversation, independent: boolean, sessionId?: string, opened?: Awaited<ReturnType<Conversation["openSession"]>>) {
    notificationNavigationRevision += 1;
    invalidateImagePastes();
    rememberDraft();
    refreshId += 1;
    conversation = next;
    batch(() => {
      project.set(independent ? undefined : next.project());
      if (independent && workspaceTab() === "changes") workspaceTab.set("files");
      projectExpanded.set(true);
      discovered.set(new Map());
      sessions.set([]);
      historyError.set("");
      showSession(sessionId, opened?.messages ?? [], opened?.context);
    });
    if (sessionId !== undefined) transcript?.scrollToEnd({ animated: false });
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
    if (busy()) return;
    activity.set({ kind: "managing-project" });
    try {
      await reloadProjects();
      await refreshRecentSessions();
    } finally {
      activity.set({ kind: "idle" });
    }
  }

  function openSettings() {
    if (settingsOpen()) {
      Window.get("settings")?.focus();
      return;
    }
    batch(() => {
      composerPopup.set(undefined);
      projectMenu.set(undefined);
      editingModel.set(false);
      settingsOpen.set(true);
    });
  }

  async function changeProject(directory?: string, sessionId?: string) {
    if (busy()) return;
    if (directory !== undefined && directory === project()?.path) {
      if (sessionId !== undefined) await openSession(sessionId);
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
      activateConversation(next, false, sessionId, opened);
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
    if (busy()) return;
    if (independentChat() && id === activeId() && (id !== undefined || landing())) {
      composer?.focus();
      return;
    }
    activity.set({ kind: "opening" });
    try {
      const next = new Conversation(undefined, undefined, { sessionId: id });
      const opened = id === undefined ? undefined : await next.openSession(id);
      activateConversation(next, true, id, opened);
    } catch (error: unknown) {
      notice.set({ kind: "error", message: `无法打开聊天。 ${errorMessage(error)}` });
    } finally {
      activity.set({ kind: "idle" });
      composer?.focus();
    }
  }

  function changeProjectMenu(path: string, open: boolean) {
    if (open && !busy()) projectMenu.set(path);
    else if (!open && projectMenu() === path) projectMenu.set(undefined);
  }

  async function projectAction(path: string, action: ProjectAction) {
    if (busy()) return;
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
    if (busy()) return;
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
      if (archived) {
        if (project() && previousPath !== project()?.path) composer?.focus();
        else addProjectButton?.focus();
      }
    }
  }

  async function deleteProject(target: ArchivedProject) {
    if (busy()) return;
    const { project: { path }, chatCount, generation } = target;
    activity.set({ kind: "managing-project" });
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
    if (busy() || !project()) return;
    if (id === activeId() && (id !== undefined || !messages().length)) {
      composer?.focus();
      return;
    }

    activity.set({ kind: "opening" });
    try {
      const opened = await conversation.openSession(id);
      if (id !== activeId()) rememberDraft();
      batch(() => {
        showSession(id, opened.messages, opened.context);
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
    if (busy() || editingModel()) return;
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

  function discardPastedImages(paths: string[], owner = conversation) {
    if (paths.length) void owner.discardPastedImages(paths).catch(() => {});
  }

  async function pasteImages(event: PasteEvent) {
    if (!canEditDraft() || editingModel()) return;
    const imageFile = (file: { name: string; type: string }) =>
      file.type.startsWith("image/") || /\.(png|jpe?g|gif|webp|bmp)$/i.test(file.name);
    const files = event.files.filter(imageFile);
    const oversized = event.tooLarge.some(imageFile);
    // File-manager pastes carry URLs. Plain pasted text is only a candidate
    // when the entire payload can be an absolute image path; Rust validates it.
    const text = event.text.trim();
    const pathCandidate = event.uris.length ? event.uris.join("\n")
      : /^["']?(?:file:\/\/|[a-z]:[\\/]|\\\\|\/)/i.test(text)
        && /\.(png|jpe?g|gif|webp|bmp)["']?$/i.test(text) ? event.text : "";
    if (!files.length && !pathCandidate) {
      if (oversized) notice.set({ kind: "error", message: "图片数据超过 128 MiB，无法粘贴。" });
      return;
    }

    const owner = conversation;
    const revision = attachmentImportRevision;
    const beforeText = draft().text;
    const selection = composerSelection();
    const insertedText = event.text.replace(/\r\n?/g, "\n");
    batch(() => {
      notice.set(undefined);
      pendingImagePastes.update((count) => count + 1);
    });
    // Queue snapshots in paste order, without blocking the next draft while a
    // model is running. Navigation invalidates old jobs, not another paste.
    const work = imagePasteQueue.then(async () => {
      const imported: Attachment[] = [];
      let failure = oversized ? "图片数据超过 128 MiB，无法粘贴。" : "";
      let convertedPaths = false;
      try {
        if (owner !== conversation || revision !== attachmentImportRevision) return;
        if (files.length) {
          for (const file of files) {
            imported.push(await owner.importPastedImage(new Uint8Array(await file.arrayBuffer())));
          }
        } else {
          imported.push(...await owner.importPastedImagePaths(pathCandidate));
          convertedPaths = imported.length > 0;
        }
      } catch (error: unknown) {
        failure = `无法粘贴图片。 ${errorMessage(error)}`;
      } finally {
        if (owner !== conversation || revision !== attachmentImportRevision) {
          discardPastedImages(imported.map((file) => file.path), owner);
        } else {
          batch(() => {
            if (imported.length) {
              draft.update((current) => {
                const byPath = new Map(current.files.map((file) => [file.path, file]));
                for (const file of imported) byPath.set(file.path, file);
                // Native paste inserts text once. Remove only the unchanged
                // image-path span; edits made after it remain in the draft.
                let pastedStart = selection.start;
                let pastedEnd = pastedStart + insertedText.length;
                let replaced = beforeText.slice(selection.start, selection.end);
                let removePathText = convertedPaths && !!insertedText
                  && current.text.slice(0, pastedStart) === beforeText.slice(0, pastedStart)
                  && current.text.slice(pastedStart, pastedEnd) === insertedText;
                if (convertedPaths && insertedText && !removePathText) {
                  // A prior queued image may already have removed its own path.
                  // Only a unique, unchanged payload identifies this paste safely.
                  const start = current.text.indexOf(insertedText);
                  if (start >= 0 && current.text.indexOf(insertedText, start + 1) < 0) {
                    pastedStart = start;
                    pastedEnd = start + insertedText.length;
                    replaced = "";
                    removePathText = true;
                  }
                }
                let text = current.text;
                if (removePathText) {
                  const delta = replaced.length - insertedText.length;
                  const shift = (position: number) => position < pastedStart ? position
                    : position >= pastedEnd ? position + delta : pastedStart + replaced.length;
                  const cursor = composerSelection();
                  const adjusted = { start: shift(cursor.start), end: shift(cursor.end) };
                  composerSelection.set(adjusted);
                  recalledSelection.set(adjusted);
                  text = current.text.slice(0, pastedStart) + replaced + current.text.slice(pastedEnd);
                }
                return { text, files: Array.from(byPath.values()) };
              });
            }
            if (failure) notice.set({ kind: "error", message: failure });
            pendingImagePastes.update((count) => Math.max(0, count - 1));
          });
        }
      }
    });
    imagePasteQueue = work.catch(() => {});
    await work;
  }

  function restorePendingDraft(pending: Draft) {
    draft.update((current) => {
      const byPath = new Map(pending.files.map((file) => [file.path, file]));
      for (const file of current.files) byPath.set(file.path, file);
      const text = !current.text ? pending.text
        : !pending.text || current.text === pending.text ? current.text
          : `${pending.text}\n\n${current.text}`;
      return { text, files: Array.from(byPath.values()) };
    });
  }

  function removeAttachment(path: string) {
    if (!canEditDraft()) return;
    draft.update((current) => ({ ...current, files: current.files.filter((file) => file.path !== path) }));
    discardPastedImages([path]);
    composer?.focus();
  }

  function recallPrompt(by: -1 | 1) {
    const index = promptHistoryIndex();
    if (!submittedPrompts.length || (index === undefined && by === 1)) return;
    const nextIndex = Math.max(0, (index ?? submittedPrompts.length) + by);
    if (nextIndex === index) return;
    const text = submittedPrompts[nextIndex] ?? "";
    batch(() => {
      promptHistoryIndex.set(nextIndex < submittedPrompts.length ? nextIndex : undefined);
      draft.update((current) => ({ ...current, text }));
      composerSelection.set({ start: text.length, end: text.length });
      recalledSelection.set({ start: text.length });
    });
  }

  function rememberPrompt(prompt: string): string | undefined {
    if (submittedPrompts.at(-1) !== prompt) submittedPrompts = [...submittedPrompts, prompt].slice(-100);
    try {
      promptHistory = Conversation.rememberPrompt(prompt);
    } catch (error: unknown) {
      if (promptHistory.at(-1) !== prompt) promptHistory = [...promptHistory, prompt].slice(-100);
      return `无法保存输入历史。 ${errorMessage(error)}`;
    }
  }

  async function notifyFinished(sessionId: string | undefined, failed = false) {
    const main = Window.get("main");
    if (main?.state()?.focused || Window.get("settings")?.state()?.focused) return;
    main?.requestAttention();
    try {
      await notifyTurnComplete(
        `yoke-turn-${sessionId ?? `unsaved-${Date.now().toString(36)}`}`,
        failed ? "Yoke 执行失败" : "Yoke 任务完成",
        failed ? "本轮执行遇到错误，请返回聊天查看。" : "回复已就绪，请返回聊天查看。",
      );
    } catch {
      // Notification delivery must not change a completed conversation's result.
    }
  }

  cleanup(host.on("yoke.notification-press", (data) => {
    const revision = ++notificationNavigationRevision;
    Window.get("main")?.focus();
    const id = typeof data === "object" && data !== null ? (data as { id?: unknown }).id : undefined;
    if (typeof id !== "string" || !id.startsWith("yoke-turn-") || busy()) return;
    const sessionId = id.slice("yoke-turn-".length);
    const owner = conversation;
    const selectedSession = activeId();
    if (sessionId === selectedSession) {
      jumpToTurn(Math.max(0, messages().length - 1));
      return;
    }
    void owner.listRecentSessions().then((recent) => {
      if (busy() || revision !== notificationNavigationRevision || owner !== conversation || selectedSession !== activeId()) return;
      const target = recent.find(({ id }) => id === sessionId);
      if (target) void (target.project ? changeProject(target.project.path, target.id) : openIndependentChat(target.id));
    }).catch(() => {});
  }));

  async function send(prompt = draft().text) {
    if (busy() || editingModel() || pendingImagePastes() > 0 || (!prompt.trim() && !draft().files.length)) return;
    refreshModelCatalog();
    const selected = model();
    const modelProvider = selected?.route === "explicit" ? selected.option.provider ?? "" : undefined;
    const turnEffort = effort();
    const owner = conversation;
    const pending = { text: prompt, files: draft().files };
    const historyWarning = prompt.trim() ? rememberPrompt(prompt) : undefined;
    const displayPrompt = pending.files.length
      ? [prompt.trim() ? prompt : "", `附件：${pending.files.map((file) => file.name).join("、")}`].filter(Boolean).join("\n\n")
      : prompt;
    invalidateImagePastes();
    batch(() => {
      activity.set({ kind: "sending", prompt: displayPrompt, approvals: [] });
      streamingTrace.set([]);
      promptHistoryIndex.set(undefined);
      recalledSelection.set(undefined);
      draft.set(emptyDraft);
      warning.set(historyWarning ?? "");
      notice.set(undefined);
      compactionFeedback.set("");
    });
    transcript?.scrollToEnd({ animated: false });

    try {
      const result = await owner.send(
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
        turnEffort,
        pending.files.map((file) => file.path),
        undefined,
        undefined,
        (item) => {
          if (activity().kind === "sending") {
            streamingTrace.update((previous) => {
              const next = previous.slice();
              next[item.index] = item;
              return next;
            });
          }
        },
      );

      batch(() => {
        streamingTrace.set([]);
        const { reply } = result;
        if (reply != null) compactedContext.set(undefined);
        messages.update((items) => [...items, {
          prompt: displayPrompt, reply, reasoning: result.reasoning, tools: result.tools,
          trace: result.trace, context: result.context, usage: result.usage,
          metrics: result.metrics, completedAtMs: result.completedAtMs,
        }]);
        if (result.sessionId) activeId.set(result.sessionId);
        warning.set([historyWarning, result.warning].filter(Boolean).join(" · "));
        if (reply == null) {
          restorePendingDraft(pending);
          notice.set({ kind: "stopped" });
        }
        activity.set({ kind: "idle" });
      });
      if (result.reply != null) {
        discardPastedImages(pending.files.map((file) => file.path), owner);
        void notifyFinished(result.sessionId ?? undefined);
      }
      if (result.reply != null || result.sessionId) {
        void refreshSessions();
        void refreshRecentSessions();
      }
    } catch (error: unknown) {
      const canceled = activity().kind === "stopping";
      batch(() => {
        streamingTrace.set([]);
        restorePendingDraft(pending);
        notice.set(canceled ? { kind: "stopped" } : { kind: "error", message: `无法发送消息。 ${errorMessage(error)}` });
        activity.set({ kind: "idle" });
      });
      if (!canceled) void notifyFinished(activeId(), true);
    }
    composer?.focus();
  }

  async function compactContext() {
    if (busy()) return;
    const selected = model();
    const provider = selected?.route === "explicit" ? selected.option.provider ?? "" : undefined;
    activity.set({ kind: "compacting" });
    compactionFeedback.set("");
    try {
      const context = await conversation.compact(
        selected?.option.model ?? "", permission().value, provider, effort(),
      );
      if (context) compactedContext.set(context);
      compactionFeedback.set(context ? "已压缩上下文。" : "未生成新的上下文摘要。");
    } catch (error: unknown) {
      compactionFeedback.set(`压缩上下文失败 · ${errorMessage(error)}`);
    } finally {
      activity.set({ kind: "idle" });
    }
  }

  function stop() {
    const turn = activity();
    if (turn.kind === "compacting") {
      conversation.interrupt();
      return;
    }
    if (turn.kind === "sending" && conversation.interrupt()) {
      activity.set({ ...turn, kind: "stopping", approvals: [] });
    }
  }

  async function copyChatText(text: string, label: "会话标题" | "回复") {
    try {
      if (await Clipboard.writeText(text) === "failed") throw new Error("系统剪贴板无法写入。");
    } catch (error: unknown) {
      notice.set({ kind: "error", message: `无法复制${label}。 ${errorMessage(error)}` });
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
      if (previous !== currentModelKey()) selectedEffort.set(undefined);
    });
  }

  function refreshModelCatalog(resetDiscovery = false) {
    const next = loadModelCatalog();
    const changed = JSON.stringify(next) !== JSON.stringify(catalog());
    if (!changed && !resetDiscovery) return;
    batch(() => {
      const previous = currentModelKey();
      catalog.set(next);
      if (changed) {
        model.set(undefined);
        if (previous !== currentModelKey()) selectedEffort.set(undefined);
      }
      if (selectedEffort() !== effort()) selectedEffort.set(undefined);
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
    browseProvider(currentModel()?.provider ?? catalog()?.configuredProvider ?? "");
  }

  function browseProvider(provider: string) {
    batch(() => {
      browsedProvider.set(provider);
      providerMenu.set(false);
      editingModel.set(false);
      modelSearch.set("");
      discoveryFeedback.set(undefined);
    });
    void discoverModels(provider, false);
  }

  function chooseModel(value: string | null) {
    const selected = value ? modelOptions().get(value) : undefined;
    if (!selected) return;
    const configured = catalog()?.current;
    selectModel(configured && modelKey(configured) === value ? undefined : { option: selected, route: "explicit" });
    discoveryFeedback.set(undefined);
  }

  function saveModel() {
    const id = modelDraft().trim();
    if (!id) return;
    const provider = browsedProvider();
    const option = provider ? { model: id, provider } : { model: id };
    const configured = catalog()?.current;
    selectModel(configured && modelKey(configured) === modelKey(option) ? undefined : { option, route: "explicit" });
    editingModel.set(false);
    modelSearch.set("");
  }

  function changeComposerPopup(popup: ComposerPopup, open: boolean) {
    if (!open && composerPopup() !== popup) return;
    batch(() => {
      composerPopup.set(open ? popup : undefined);
      if (!open || popup !== "model") editingModel.set(false);
    });
  }

  effect(() => {
    if (busy() && activity().kind !== "compacting") {
      batch(() => {
        composerPopup.set(undefined);
        projectMenu.set(undefined);
        editingModel.set(false);
      });
    }
    if (runningTurn()?.kind === "sending" || activity().kind === "compacting") {
      keymap.bind(desktopShortcuts.stop, stop, { when: "always", overFocused: true });
    }
  });
  effect(() => {
    if (!composerFocused() || busy() || editingModel() || composerPopup() || settingsOpen() || composerComposing()) return;
    const text = draft().text;
    const { start, end } = composerSelection();
    if (start !== end) return;
    // Keep native movement inside multiline text, and leave an unsent draft intact.
    if (text && (promptHistoryIndex() === undefined || (end !== 0 && end !== text.length))) return;
    keymap.bind({ up: () => recallPrompt(-1), down: () => recallPrompt(1) }, {
      when: "always", overFocused: true, repeat: true,
    });
  });
  keymap.bind(desktopShortcuts.newChat, () => { void openIndependentChat(); }, { when: "always" });
  keymap.bind(desktopShortcuts.settings, openSettings, { when: "always", overFocused: true });
  keymap.bind(desktopShortcuts.workspace, toggleWorkspace, { when: "always", overFocused: true });
  effect(() => {
    void reloadProjects().finally(() => activity.set({ kind: "idle" }));
    void refreshRecentSessions();
  });

  const conversationColumn = "w-full max-w-[768px] mx-auto px-6";

  return (
    <View class="flex-1 flex-row" onLayout={({ bounds }) => frameWidth.set(bounds.size.width)}>
      <View class="shrink-0 flex-col border-r"
        style={{ width: sidebarWidth(), backgroundColor: desktopColors.sidebar, borderColor: desktopColors.rule }}>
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
            tooltip={`新建不关联项目的聊天 · ${keymap.label(desktopShortcuts.newChat)}`}
            variant="outline"
            size="lg"
            icon={SquarePen}
            style={{
              backgroundColor: desktopColors.paper, backgroundImage: "none", boxShadow: "none", borderColor: desktopColors.rule,
              ...(sidebarCollapsed() ? { width: 34, paddingHorizontal: 0 } : { justifyContent: "flex-start" }),
            }}
            disabled={busy()}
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
              disabled={busy()}
              onPress={() => { void changeProject(); }}
            />
          </View>

          <ProjectSidebar
            projects={projects().active}
            selectedPath={project()?.path}
            activeId={activeId()}
            sessions={sessions()}
            recent={recentSessions()}
            expanded={projectExpanded()}
            menuPath={projectMenu()}
            disabled={busy()}
            onOpenProject={(path) => { void changeProject(path); }}
            onOpenChat={(path, id) => { void (path ? changeProject(path, id) : openIndependentChat(id)); }}
            onMenuChange={changeProjectMenu}
            onAction={(path, action) => { void projectAction(path, action); }}
          />
          <If when={projectError()}>
            <View class="gap-2 border-t border-border p-4">
              <Text role="alert" class="text-xs text-destructive">{projectError()}</Text>
              <Button size="sm" variant="outline" disabled={busy()} onPress={() => { void refreshSidebar(); }}>刷新项目列表</Button>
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
            tooltip={`设置 · ${keymap.label(desktopShortcuts.settings)}`}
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
            onPress={openSettings}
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
      <View class="min-w-0 flex-1 flex-col" style={{ backgroundColor: desktopColors.workspace }}>
      <If when={sidebarCollapsed() && (projectError() || historyError() || recentError())}>
        <View class={`${conversationColumn} flex-row items-center justify-between gap-2 py-2`}>
          <Text role="alert" class="min-w-0 flex-1 text-sm text-destructive">{projectError() || historyError() || recentError()}</Text>
          <Button size="sm" variant="outline" onPress={() => sidebarCollapsed.set(false)}>展开侧栏</Button>
        </View>
      </If>
      <View class="flex-1 min-w-0">
        <ChatHeader
          title={landing() ? undefined : title()}
          project={project()}
          workspaceOpen={workspaceOpen()}
          onToggleWorkspace={toggleWorkspace}
          workspaceButtonRef={(node) => { workspaceButton = node; }}
          canNavigate={messages().length > 0}
          onCopyTitle={() => { void copyChatText(title(), "会话标题"); }}
          onFirst={() => jumpToTurn(0)}
          onLatest={() => transcript?.scrollToEnd({ animated: !reduceMotion() })}
        />

        <View class="min-h-0 min-w-0 flex-1" style={{ display: landing() ? "none" : "flex" }}
          onLayout={({ bounds }) => transcriptHeight.set(bounds.size.height)}>
          <List
            ref={(node) => { transcript = node; }}
            testID="transcript"
            accessibilityLabel="聊天消息"
            accessibilityElementsHidden={landing()}
            class="min-h-0 flex-1"
            each={messages()}
            keyExtractor={(_, index) => String(index)}
            onViewableItemsChange={({ viewableItems }) => {
              if (viewableItems.length) visibleTurn.set(Math.min(...viewableItems.map(({ index }) => index)));
            }}
            onScroll={({ offset, contentSize, size }) => transcriptAtEnd.set(offset.y + size.height >= contentSize.height - 16)}
            estimatedItemSize={200}
            maintainVisibleContentPosition={{ autoscrollToBottomThreshold: 40 }}
            initialScrollAtEnd
            contentClass="pt-8 pb-4"
            footer={
              <If when={runningTurn()}>
                {(turn) => (
                  <View class={`${conversationColumn} gap-4 pb-3`}>
                    <Prompt text={turn().prompt} />
                    <TurnActivity trace={streamingTrace()} open live turn={messages().length} onOpenLink={openChatLink} />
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
            {(message, index) => (
              <View class={conversationColumn}>
                <ChatTurn message={message()} index={index()} processOpen={openProcesses().has(index())}
                  onToggleProcess={() => toggleProcess(index())}
                  onCopy={(reply) => { void copyChatText(reply, "回复"); }} onOpenLink={openChatLink} />
              </View>
            )}
          </List>
          <If when={turnMarkers().length > 1 && transcriptHeight() > 60}>
            <TurnNavigator turns={turnMarkers()} active={activeTurn()} height={transcriptHeight()} onJump={jumpToTurn} />
          </If>
        </View>

        <If when={landing()}><View class="min-h-0 flex-1" /></If>
        <View class={`${conversationColumn} shrink-0 gap-3 pb-5`}>
          <If when={landing()}>
            <View class="items-center pb-5">
              <Text role="header" class="font-semibold" style={{ color: desktopColors.ink, fontSize: 26, lineHeight: 34 }}>{independentChat() ? "新建聊天" : "开始新的任务"}</Text>
            </View>
          </If>
          <If when={landing()}>
            <View class="self-start">
              <Select value={draftScope()} disabled={busy()} onChange={({ value }) => {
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
                  <SelectableContent copyLabel="复制审批详情" copyText={request().summary}>
                    <Text class="text-sm text-foreground">{request().summary}</Text>
                  </SelectableContent>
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
                    <View testID="attachment" class={imageAttachment(file())
                      ? "relative shrink-0"
                      : "shrink-0 flex-row items-center gap-2 rounded-(--radius) bg-muted pl-2.5 pr-1 py-1"}>
                      <If when={imageAttachment(file())} else={
                        <>
                          <Icon icon={File} size={14} tint="muted-foreground" />
                          <Text class="max-w-36 truncate text-xs text-foreground">{file().name}</Text>
                        </>
                      }>
                        <AttachmentPreview file={file()} />
                      </If>
                      <IconButton
                        testID="remove-attachment"
                        accessibilityLabel={`移除附件：${file().name}`}
                        tooltip={`移除 ${file().name}`}
                        icon={X}
                        size="xs"
                        style={imageAttachment(file()) ? {
                          position: "absolute", top: 2, right: 2, zIndex: 1,
                          width: 18, height: 18, borderRadius: 9,
                          backgroundColor: desktopColors.paper,
                          borderWidth: 1, borderColor: desktopColors.rule,
                        } : undefined}
                        disabled={!canEditDraft()}
                        onPress={() => removeAttachment(file().path)}
                      />
                    </View>
                  )}
                </Each>
              </Scroll>
            </If>

            <If when={pendingImagePastes() > 0}>
              <View class="flex-row items-center gap-2 px-1 py-1">
                <Spinner side={14} tint="muted-foreground" />
                <Text class="text-xs text-muted-foreground">正在添加图片…</Text>
              </View>
            </If>

            <Input
              testID="composer"
              accessibilityLabel="消息"
              ref={(node) => { composer = node; }}
              autoFocus
              multiline
              grow={6}
              variant="ghost"
              readonly={!canEditDraft()}
              autoCapitalize="none"
              autoCorrect={false}
              value={draft().text}
              selectedRange={recalledSelection()}
              onChange={({ value }) => batch(() => {
                promptHistoryIndex.set(undefined);
                recalledSelection.set(undefined);
                if (!value) composerSelection.set({ start: 0, end: 0 });
                draft.update((current) => ({ ...current, text: value }));
              })}
              onSelectionChange={({ start, end }) => batch(() => {
                composerSelection.set({ start, end });
                recalledSelection.set(undefined);
              })}
              onCompositionChange={({ composing }) => composerComposing.set(composing)}
              onFocus={() => composerFocused.set(true)}
              onBlur={() => composerFocused.set(false)}
              onPaste={(event) => { void pasteImages(event); }}
              pasteMaxSize={pastedImageReadLimit}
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
                  disabled={busy() || editingModel()}
                  onPress={() => { void addAttachments(); }}
                />
                <Select
                  value={permission().value}
                  disabled={busy() || editingModel()}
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
                  usage={compactedContext() ?? stats().context}
                  hasMessages={messages().length > 0}
                  open={composerPopup() === "context"}
                  onOpenChange={(open) => changeComposerPopup("context", open)}
                  canCompact={!busy()}
                  compacting={activity().kind === "compacting"}
                  compacted={compactedContext() !== undefined}
                  compactionFeedback={compactionFeedback()}
                  onCompact={() => { void compactContext(); }}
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
                      accessibilityLabel={currentModel() ? [`模型：${modelName()}`, depthCaption()].filter(Boolean).join(" · ") : "选择模型"}
                      accessibilityHint={depthCaption() ? "选择模型与 Reasoning effort" : "选择模型"}
                      disabled={busy()}
                      style={{
                        flexShrink: 1,
                        maxWidth: 260,
                        minWidth: 0,
                        height: 32,
                        paddingHorizontal: 8,
                        backgroundColor: composerPopup() === "model" ? colors.muted : "transparent",
                      }}
                    >
                      <Text class="min-w-0 shrink truncate text-xs font-medium text-foreground">
                        {currentModel()?.model ?? "选择模型"}
                      </Text>
                      <If when={currentModel() && depthCaption()}>
                        {(caption) => <Text testID="model-effort-caption" class="shrink-0 text-xs text-muted-foreground">· {caption()}</Text>}
                      </If>
                      <Icon icon={ChevronDown} size={14} tint="muted-foreground" />
                    </Button>
                  </PopoverTrigger>
                  <PopoverContent placement="top" align="end" offset={8} margin={12} width={288}
                    style={{ padding: 4, borderRadius: 10, gap: 0 }}>
                    <If when={providerMenu()} else={
                      <View class="gap-1">
                        <View class="flex-row items-center gap-1 border-b border-border pb-1">
                          <Button testID="model-provider" variant="ghost" size="sm"
                            accessibilityLabel={`服务商 · ${browsedProvider() || "顶层配置"}`}
                            disabled={providerOptions().length <= 1}
                            style={{ height: 32, flex: 1, minWidth: 0, justifyContent: "flex-start", paddingHorizontal: 8 }}
                            disabledStyle={{ opacity: 1 }}
                            onPress={() => providerMenu.set(true)}>
                            <Text class="shrink-0 text-xs text-muted-foreground">服务商</Text>
                            <Text class="min-w-0 shrink truncate text-sm font-medium text-foreground">{browsedProvider() || "顶层配置"}</Text>
                            <If when={providerOptions().length > 1}><Icon icon={ChevronRight} size={12} tint={desktopColors.quiet} /></If>
                          </Button>
                          <IconButton testID="fetch-models" size="sm" icon={RotateCcw} accessibilityLabel="获取模型" tooltip="获取模型"
                            disabled={discovered().get(browsedProvider())?.kind === "loading"}
                            onPress={() => { void discoverModels(browsedProvider(), true); }} />
                          <IconButton size="sm" icon={Plus} accessibilityLabel="输入模型 ID" tooltip="输入模型 ID"
                            onPress={() => { modelDraft.set(modelSearch()); editingModel.set(true); }} />
                        </View>
                        <If when={editingModel()} else={
                          <Command
                            testID="model-picker"
                            items={modelMenuItems()}
                            accessibilityLabel="模型列表"
                            searchAccessibilityLabel="搜索模型"
                            placeholder="搜索模型"
                            query={modelSearch()} onQueryChange={({ query }) => modelSearch.set(query)}
                            onSelect={({ id }) => chooseModel(id)}
                            onCancel={() => changeComposerPopup("model", false)}
                            searchPrefix={
                              <View class="flex-row items-center gap-3">
                                <Text class="text-xs text-muted-foreground">模型</Text>
                                <Icon icon={Search} size={13} tint={desktopColors.quiet} />
                              </View>
                            }
                            searchBarStyle={{ flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: 8 }}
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
                            renderItem={(item) => (
                              <View class="min-h-8 min-w-0 flex-row items-center gap-2 px-2">
                                <Text class="min-w-0 flex-1 truncate text-sm text-foreground">{item.label}</Text>
                                <If when={item.checked}><Icon icon={Check} size={14} tint={desktopColors.quiet} /></If>
                              </View>
                            )}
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
                              class="px-2 text-xs"
                              style={{ color: status().warning ? colors.warning : colors.mutedForeground }}
                            >
                              {status().message}
                            </Text>
                          )}
                        </If>
                        <If when={currentModel() && (currentModel()?.provider ?? "") === browsedProvider() && !editingModel() ? depthCaption() : undefined}>
                          {(caption) => <Each of={[currentModelKey()]}>
                            {() => <ReasoningPicker caption={caption()} levels={reasoningInfo().levels} index={depthIndex()}
                              overridden={effort() !== undefined} onSelect={changeDepth} onReset={() => selectedEffort.set(undefined)} />}
                          </Each>}
                        </If>
                      </View>
                    }>
                      <View class="gap-1">
                        <Button variant="ghost" size="sm" style={{ justifyContent: "flex-start" }}
                          onPress={() => providerMenu.set(false)}>
                          <Icon icon={ChevronLeft} size={14} tint={desktopColors.quiet} />
                          <Text class="text-sm text-foreground">服务商</Text>
                        </Button>
                        <Scroll class="border-t border-border" style={{ maxHeight: 200 }}>
                          <Each of={providerOptions()}>
                            {(route) => (
                              <Button testID={`model-provider-${route()}`} variant="ghost" size="sm"
                                style={{ justifyContent: "space-between", height: 32 }}
                                onPress={() => browseProvider(route())}>
                                <Text class="text-sm text-foreground">{route() || "顶层配置"}</Text>
                                <If when={route() === browsedProvider()}><Icon icon={Check} size={14} tint={desktopColors.quiet} /></If>
                              </Button>
                            )}
                          </Each>
                        </Scroll>
                      </View>
                    </If>
                  </PopoverContent>
                </Popover>
                <If when={runningTurn()} else={
                  <RoundButton
                    testID="send-message"
                    accessibilityLabel="发送"
                    tooltip={`发送 · ${keymap.label(desktopShortcuts.send)}`}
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
          <SessionFooter stats={stats()}
            open={footerPopup()}
            onOpenChange={changeComposerPopup} />
        </View>
        <If when={landing()}><View class="min-h-0" style={{ flexGrow: 1.5 }} /></If>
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

      <If when={workspaceOpen()}>
        <WorkspacePane
          projectPath={project()?.path ?? conversation.project().path}
          showFiles={canBrowseFiles()}
          showChanges={!!project()}
          frameWidth={frameWidth()}
          width={narrowFrame() ? Math.min(540, Math.max(280, frameWidth() - sidebarWidth())) : inlineWorkspaceWidth()}
          running={busy()}
          overlay={narrowFrame()}
          tab={activeWorkspaceTab()}
          onTabChange={workspaceTab.set}
          file={workspaceFile()}
          onFileChange={workspaceFile.set}
          webUrl={workspaceUrl()}
          onOpenUrl={workspaceUrl.set}
          loadFiles={(path) => conversation.workspaceFiles(path)}
          loadPreview={(path) => conversation.workspaceFilePreview(path)}
          loadGit={() => conversation.gitStatus()}
          loadDiff={(path, group) => conversation.gitDiff(path, group)}
          onClose={closeWorkspace}
        />
      </If>

      <Window
        id="settings"
        parent="main"
        title="Yoke 设置"
        titleBar={platform.os === "macos" ? { style: "hidden", height: 48 } : undefined}
        open={settingsOpen()}
        onOpenChange={({ open, reason }) => {
          settingsOpen.set(open);
          if (!open && (reason === "closePress" || reason === "escape")) Window.get("main")?.focus();
        }}
        defaultPosition="parentCenter"
        defaultSize={{ width: 860, height: 620 }}
        minSize={{ width: 640, height: 420 }}
        restoreBounds
        resizable
        movable
        closeOnEscape
      >
        <SettingsPage
          archived={projects().archived}
          appearance={appearance()}
          onAppearanceChange={changeAppearance}
          disabled={busy()}
          error={projectError()}
          loadUsage={(boundaries) => conversation.usageByDay(boundaries)}
          fetchModels={(...args) => conversation.fetchProviderModels(...args)}
          onSaveProviders={() => refreshModelCatalog(true)}
          onRefresh={() => { void refreshSidebar(); }}
          onRestore={(path) => { void changeArchive(path, false); }}
          onDelete={(entry) => { void deleteProject(entry); }}
        />
      </Window>
    </View>
  );
}

function Desktop() {
  const open = signal(true);
  const mac = platform.os === "macos";
  void setAppIcon().catch((error: unknown) => console.warn("设置应用图标失败", error));
  if (mac) {
    const reopen = () => {
      const window = Window.get("main");
      if (window) window.focus();
      else open.set(true);
    };
    // NSH's development host emits the application event. Yoke's GPUI Kit host uses its channel.
    cleanup(Application.on("reopen", reopen));
    cleanup(host.on("reopen", reopen));
  }

  return (
    <Window
      id="main"
      title="Yoke"
      open={open()}
      onOpenChange={({ open: visible }) => open.set(visible)}
      closeOnPress={!mac}
      onClosePress={() => {
        if (mac) {
          Window.get("settings")?.close();
          Window.get("main")?.hide();
        }
      }}
      defaultSize={{ width: 1120, height: 760 }}
      minSize={{ width: 680, height: 480 }}
    >
      {Chat}
    </Window>
  );
}

mount(Desktop);
