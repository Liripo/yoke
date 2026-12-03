import { batch, cleanup, Clipboard, computed, effect, host, keymap, LayoutAnimation, List, mount, platform, reduceMotion, Scroll, setColorScheme, signal, Text, View } from "nsh";
import type { InputRef, ListRef, ViewRef } from "nsh";
import { Window } from "nsh/desktop";
import { Conversation } from "yoke/native";

import { ContextButton } from "./ContextButton";
import { ProjectSidebar } from "./ProjectSidebar";
import type { ArchivedProject, Projects } from "./ProjectSidebar";
import { SettingsPage } from "./SettingsPage";
import type { SettingsSection } from "./SettingsPage";
import { ChatTurn, Prompt, TurnActivity } from "./Transcript";
import type { Message, ToolActivity } from "./Transcript";
import { colors, motion, selectTheme } from "./shadcn/theme";
import shadcn from "./shadcn/theme/themes/shadcn";
import { Button, IconButton, RoundButton } from "./shadcn/ui/button";
import { Card } from "./shadcn/ui/card";
import { Dialog, DialogContent, DialogFooter, DialogTitle } from "./shadcn/ui/dialog";
import { Input } from "./shadcn/ui/input";
import { ArrowUp, ChevronDown, File, Folder, Icon, PanelLeft, Plus, Settings, TriangleAlert, X } from "./shadcn/ui/lib/icons";
import { Popover, PopoverContent, PopoverTrigger } from "./shadcn/ui/popover";
import { Select, SelectContent, SelectItem, SelectTrigger } from "./shadcn/ui/select";
import { Slider } from "./shadcn/ui/slider";
import { Spinner } from "./shadcn/ui/spinner";

setColorScheme("light");
selectTheme(shadcn);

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

function providerLabel(provider: string) {
  return provider || "顶层配置";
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
  let conversation = new Conversation();

  const launchPath = conversation.project().path;
  const projects = signal(emptyProjects);
  const project = signal<Project | undefined>(undefined);
  const sidebarCollapsed = signal(false);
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
  let settingsBackButton: ViewRef | undefined;
  let initialSettingsSection: SettingsSection = "models";
  let focusOnSettingsOpen = false;
  let cancelDeleteButton: ViewRef | undefined;
  let attachmentButton: ViewRef | undefined;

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
  const turnStatus = () => {
    const turn = runningTurn();
    if (!turn || approval()) return undefined;
    if (turn.kind === "stopping") return "正在停止…";
    const tools = streamingTools();
    if (tools.some((tool) => tool.success == null)) return "正在调用工具…";
    return !tools.length && streamingReasoning() ? "正在思考…" : "正在处理…";
  };
  const currentModel = () => model()?.option ?? catalog()?.current;
  const defaultModelValue = () => {
    const current = catalog()?.current;
    return current ? `default:${modelKey(current)}` : "default";
  };
  const currentModelKey = () => {
    const current = currentModel();
    return current ? modelKey(current) : undefined;
  };
  const modelValue = () => {
    const selected = model()?.option;
    return selected ? modelKey(selected) : defaultModelValue();
  };
  const modelOptions = computed(() => {
    const options = new Map<string, ModelOption>();
    for (const option of catalog()?.models ?? []) options.set(modelKey(option), option);
    for (const discovery of discovered().values()) {
      for (const option of discovery.models) options.set(modelKey(option), option);
    }
    const selected = model()?.option;
    if (selected) options.set(modelKey(selected), selected);
    return options;
  });
  const discoveryActions = computed(() => {
    const configured = catalog()?.configuredProvider ?? "";
    const providers = Array.from(new Set([configured, ...(catalog()?.providers ?? []), ""]));
    return providers.map((provider) => {
      const state = discovered().get(provider);
      const loading = state?.kind === "loading" && state.explicit;
      const action = loading ? "正在获取" : state?.models.length ? "刷新模型" : "获取模型";
      return {
        value: `discover:${provider}`,
        provider: provider === configured ? undefined : provider,
        title: `${action} · ${providerLabel(provider)}`,
        group: "模型目录",
        disabled: loading,
      };
    });
  });
  const modelChoices = computed(() => {
    const current = catalog()?.current;
    const currentKey = current ? modelKey(current) : undefined;
    const selected = modelValue();
    const choices = [{ value: defaultModelValue(), title: current ? `默认 · ${modelLabel(current)}` : "默认模型" }];
    for (const [value, option] of modelOptions()) {
      if (value !== currentKey || selected === value) choices.push({ value, title: modelLabel(option) });
    }
    choices.push({ value: customModelValue, title: "输入模型 ID…" });
    return choices;
  });
  const modelDiscoveryFeedback = computed(() => {
    const feedback = discoveryFeedback();
    if (!feedback) return undefined;
    const state = discovered().get(feedback.provider);
    if (!state) return undefined;
    const provider = providerLabel(feedback.provider);
    if (state.kind === "warning") return { message: `${provider} · ${state.message}`, warning: true };
    if (state.kind === "loading") {
      if (feedback.explicit || !state.models.length) return { message: `正在获取 ${provider} 的模型…`, warning: false };
      return undefined;
    }
    if (!feedback.explicit) return undefined;
    const message = state.models.length
      ? `${provider} · 已获取 ${state.models.length} 个模型，打开菜单选择。`
      : `${provider} · 模型目录为空，可手动输入模型 ID。`;
    return { message, warning: false };
  });
  const modelName = () => {
    const current = currentModel();
    return current ? modelLabel(current) : "默认模型";
  };
  const canSend = () => !!project() && !locked() && !editingModel() && !!draft().text.trim();
  const noticeText = (current: Notice) =>
    current.kind === "error" ? current.message : "已停止，草稿已恢复。";

  function animateSidebar() {
    if (!reduceMotion()) {
      LayoutAnimation.configureNext(LayoutAnimation.create(motion.default.duration, "easeInEaseOut", "opacity"));
    }
  }

  function rememberDraft() {
    const path = project()?.path;
    const current = draft();
    if (!path || (!current.text && !current.files.length)) return;
    const projectDrafts = drafts.get(path) ?? new Map<string | undefined, Draft>();
    projectDrafts.set(activeId(), current);
    drafts.set(path, projectDrafts);
  }

  function restoreDraft(id?: string) {
    const path = project()?.path;
    const projectDrafts = path ? drafts.get(path) : undefined;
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

  function activateProject(next?: Conversation, sessionId?: string, exchanges: Message[] = []) {
    rememberDraft();
    refreshId += 1;
    if (next) conversation = next;
    const current = next?.project();
    batch(() => {
      project.set(current ? { path: current.path, name: current.name, displayPath: current.displayPath } : undefined);
      projectExpanded.set(true);
      discovered.set(new Map());
      sessions.set([]);
      historyError.set("");
      showSession(sessionId, exchanges);
    });
    if (next) void refreshSessions();
  }

  function applyProjects(saved: Projects, preferredPath?: string) {
    const current = project();
    if (current && saved.active.some(({ path }) => current.path === path)) {
      projects.set(saved);
      return;
    }

    const preferred = saved.active.find(({ path }) => path === preferredPath);
    const candidates = preferred
      ? [preferred, ...saved.active.filter(({ path }) => path !== preferredPath)]
      : saved.active;

    let next: Conversation | undefined;
    let failure = "";
    for (const candidate of candidates) {
      try {
        next = new Conversation(candidate.path);
        break;
      } catch (error: unknown) {
        failure = errorMessage(error);
      }
    }
    batch(() => {
      projects.set(saved);
      if (current || next) activateProject(next);
      if (!next && failure) projectError.set(`无法打开项目。 ${failure}`);
    });
  }

  async function reloadProjects(options: {
    preferredPath?: string;
    animate?: boolean;
    fallback?: (known: Projects) => Projects;
  } = {}) {
    try {
      const saved = await conversation.listProjects();
      if (options.animate) animateSidebar();
      projectError.set("");
      applyProjects(saved, options.preferredPath);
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

  function openSettings(initialSection: SettingsSection = "models", focusBack = false) {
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
    if (project()) composer?.focus();
    else (sidebarCollapsed() ? sidebarToggle : addProjectButton)?.focus();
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
      activateProject(next, sessionId, opened?.messages);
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

  function changeProjectMenu(path: string, open: boolean) {
    if (open && !locked()) projectMenu.set(path);
    else if (!open && projectMenu() === path) projectMenu.set(undefined);
  }

  async function projectAction(path: string, action: "open-folder" | "copy-path" | "archive") {
    if (locked()) return;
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
    if (locked() || editingModel() || !project()) return;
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
    if (locked() || editingModel() || !project() || !prompt.trim()) return;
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
    const selection = model();
    const provider = selection?.route === "explicit" ? selection.option.provider ?? "" : undefined;
    void discoverModels(provider, false);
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
    } else if (value === defaultModelValue()) {
      selectModel();
      discoveryFeedback.set(undefined);
    } else if (value !== null) {
      const selected = modelOptions().get(value);
      if (selected) {
        selectModel({ option: selected, route: "explicit" });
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
  keymap.bind("mod+n", () => { void openSession(); }, { when: "always" });
  keymap.bind("mod+,", () => openSettings("models", true), { when: "always", overFocused: true });
  effect(() => {
    void reloadProjects({ preferredPath: launchPath }).finally(() => activity.set({ kind: "idle" }));
    void refreshRecentSessions();
  });

  const deleteDescription = computed(() => {
    const target = deleteTarget();
    if (!target) return "";
    return `将从 Yoke 删除「${target.project.name}」及其 ${target.chatCount} 个聊天。删除后无法恢复，磁盘上的项目文件会保留。`;
  });

  const conversationColumn = "w-full max-w-[768px] mx-auto px-6";
  return (
    <View class="flex-1 flex-row bg-background">
      <View class={`shrink-0 border-r bg-muted ${sidebarCollapsed() ? "w-14" : "w-56"}`} style={{ borderColor: colors.line }}>
        <View class={`h-16 shrink-0 flex-row items-center ${sidebarCollapsed() ? "justify-center" : "justify-between px-4"}`}>
          <If when={!sidebarCollapsed()}><Text class="text-xl font-bold text-primary">Yoke</Text></If>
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

        <View class={`shrink-0 pb-4 ${sidebarCollapsed() ? "items-center" : "px-3"}`}>
          <Button
            testID="new-conversation"
            accessibilityLabel="新建聊天"
            tooltip={`在当前项目新建聊天 · ${keymap.label("mod+n")}`}
            variant={locked() || !project() ? "ghost" : "default"}
            size="lg"
            icon={Plus}
            style={sidebarCollapsed() ? { width: 34, paddingHorizontal: 0 } : { justifyContent: "flex-start" }}
            disabled={locked() || !project()}
            onPress={() => { void openSession(); }}
          >
            {sidebarCollapsed() ? undefined : "新建聊天"}
          </Button>
        </View>

        <View
          class="min-h-0 flex-1 flex-col"
          style={{ display: sidebarCollapsed() ? "none" : "flex" }}
          accessibilityElementsHidden={sidebarCollapsed()}
        >
          <View class="shrink-0 flex-row items-center justify-between gap-2 px-4 pb-2">
            <Text testID="projects-heading" role="header" class="text-sm font-semibold text-muted-foreground">
              项目
            </Text>
            <Button
              ref={(node) => { addProjectButton = node; }}
              testID="add-project"
              accessibilityLabel="添加项目"
              tooltip="选择项目文件夹"
              variant="ghost"
              size="lg"
              icon={Plus}
              disabled={locked()}
              onPress={() => { void changeProject(); }}
            >
              添加项目
            </Button>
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
            onOpenChat={(path, id) => { void changeProject(path, id); }}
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
          style={{ borderColor: colors.line }}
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
                backgroundColor: colors.card,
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

      <View class="min-w-0 flex-1" onLayout={({ bounds }) => compactSettings.set(bounds.size.width < 600)}>
      <If when={settingsOpen()}>
        <SettingsPage
          archived={projects().archived}
          compact={compactSettings()}
          initialSection={initialSettingsSection}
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
        class="min-w-0 flex-1"
        style={{ display: settingsOpen() ? "none" : "flex" }}
        accessibilityElementsHidden={settingsOpen()}
      >
      <If when={sidebarCollapsed() && (projectError() || historyError() || recentError())}>
        <View class={`${conversationColumn} flex-row items-center justify-between gap-2 py-2`}>
          <Text role="alert" class="min-w-0 flex-1 text-sm text-destructive">{projectError() || historyError() || recentError()}</Text>
          <Button size="sm" variant="outline" onPress={() => sidebarCollapsed.set(false)}>展开侧栏</Button>
        </View>
      </If>
      <If when={project()} else={
        <View testID="no-active-project" class="flex-1 min-w-0">
          <View class={`${conversationColumn} items-start gap-3 pt-24`}>
            <Text role="header" class="text-2xl font-semibold text-foreground">
              {busy() ? "正在加载项目…" : "没有活动项目"}
            </Text>
            <If when={!busy()}>
              <Text class="text-sm text-muted-foreground">添加项目或恢复归档项目，即可开始聊天。</Text>
              <View class="flex-row flex-wrap gap-2 pt-1">
                <Button testID="empty-add-project" icon={Plus} onPress={() => { void changeProject(); }}>
                  添加项目
                </Button>
                <If when={projects().archived.length}>
                  <Button testID="open-archived-projects" variant="outline" onPress={() => openSettings("archives", true)}>
                    查看归档项目
                  </Button>
                </If>
              </View>
            </If>
          </View>
        </View>
      }>
      <View class="flex-1 min-w-0">
        <View class="h-16 shrink-0 justify-center border-b" style={{ borderColor: colors.line }}>
          <View class={`${conversationColumn} flex-row items-center justify-between gap-4`}>
            <Text role="header" class="min-w-0 flex-1 truncate text-lg font-semibold text-foreground" tooltip={title()}>{title()}</Text>
            <View class="flex-row items-center gap-1.5 min-w-0 max-w-[45%]">
              <Icon icon={Folder} size={14} tint="muted-foreground" />
              <Text
                testID="project-path"
                class="min-w-0 shrink truncate text-sm text-muted-foreground"
                accessibilityLabel={project()?.displayPath}
                tooltip={project()?.displayPath}
              >
                {project()?.name}
              </Text>
            </View>
          </View>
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
            <Text
              role="header"
              class="pb-3 text-3xl leading-9 font-semibold text-foreground"
            >
              开始新的任务
            </Text>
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
              gap: 8,
              paddingTop: 8,
              paddingBottom: 12,
              borderColor: composerFocused() ? colors.ring : colors.border,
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
              placeholder="给 Yoke 发消息"
              submitBehavior="submit"
              style={{ minHeight: 44, borderWidth: 0, paddingHorizontal: 5, paddingTop: 8, fontSize: 16 }}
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
                        {currentModel()?.model ?? "默认模型"}
                      </Text>
                      <Text class="shrink-0 text-xs text-muted-foreground">· {reasoning().title}</Text>
                      <Icon icon={ChevronDown} size={14} tint="muted-foreground" />
                    </Button>
                  </PopoverTrigger>
                  <PopoverContent placement="top" align="end" offset={9} margin={12} width={288}>
                    <View class="gap-3">
                      <View class="gap-1.5">
                        <Text class="text-xs font-semibold text-foreground">模型</Text>
                        <If when={editingModel()} else={
                          <Select
                            value={modelValue()}
                            onChange={({ value }) => chooseModel(value)}
                            onOpen={openModelPicker}
                          >
                            <SelectTrigger
                              testID="model-picker"
                              accessibilityLabel={`模型：${modelName()}`}
                              style={{ width: "100%" }}
                            />
                            <SelectContent
                              minWidth={252}
                              cover={false}
                              items={[...discoveryActions(), ...modelChoices()]}
                              searchable={modelChoices().length > 8}
                              searchPlaceholder="搜索模型"
                              searchAccessibilityLabel="搜索模型"
                            >
                              <Each of={modelChoices().filter((option) => option.value === modelValue())} key={(option) => option.value}>
                                {(option) => <SelectItem value={option().value}>{modelName()}</SelectItem>}
                              </Each>
                            </SelectContent>
                          </Select>
                        }>
                          <View class="gap-2">
                            <Input
                              testID="model-override"
                              accessibilityLabel="指定模型"
                              autoFocus
                              autoCapitalize="none"
                              autoCorrect={false}
                              placeholder={currentModel()?.model ?? "使用默认模型"}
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
                    icon={ArrowUp}
                    side={32}
                    disabled={!canSend()}
                    onPress={() => { void send(); }}
                    style={{ flexShrink: 0 }}
                  />
                }>
                  {(turn) => (
                    <RoundButton
                      testID="stop-turn"
                      accessibilityLabel={turn().kind === "stopping" ? "正在停止" : "停止"}
                      tooltip="停止 · Esc"
                      side={32}
                      disabled={turn().kind === "stopping"}
                      onPress={stop}
                      style={{ flexShrink: 0 }}
                    >
                      <View class="size-2.5 rounded-sm bg-primary-foreground" />
                    </RoundButton>
                  )}
                </If>
              </View>
            </View>
          </Card>
          <If when={landing()}>
            <View class="self-start">
              <Select
                value={project()?.path ?? null}
                disabled={locked()}
                onChange={({ value }) => {
                  if (value && value !== project()?.path) void changeProject(value);
                }}
              >
                <SelectTrigger
                  testID="draft-project"
                  accessibilityLabel={`切换项目：${project()?.name ?? ""}`}
                  icon={Folder}
                  style={{ width: 188 }}
                />
                <SelectContent minWidth={188} cover={false}>
                  <Each of={projects().active} key={(entry) => entry.path}>
                    {(entry) => <SelectItem value={entry().path}>{entry().name}</SelectItem>}
                  </Each>
                </SelectContent>
              </Select>
            </View>
          </If>
        </View>
        <If when={landing()}><View class="min-h-0" style={{ flexGrow: 1.5 }} /></If>
      </View>
      </If>
      </View>
      </View>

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
