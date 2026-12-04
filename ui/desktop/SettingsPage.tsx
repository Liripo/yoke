import { batch, computed, platform, reduceMotion, Scroll, signal, Text, View } from "nsh";
import type { JSX, ViewRef } from "nsh";
import { currentWindow } from "nsh/desktop";
import { Conversation } from "yoke/native";

import { ProviderSettings } from "./ProviderSettings";
import type { ArchivedProject } from "./ProjectSidebar";
import { UsageSettings } from "./UsageSettings";
import { desktopShortcuts } from "./shortcuts";
import { colors } from "./shadcn/theme";
import { Button, IconButton } from "./shadcn/ui/button";
import { Card } from "./shadcn/ui/card";
import { Dialog, DialogContent, DialogFooter, DialogTitle } from "./shadcn/ui/dialog";
import { Input } from "./shadcn/ui/input";
import { Check, File, Folder, Icon, Search, Settings, Undo2, X, type IconNode } from "./shadcn/ui/lib/icons";
import { desktopColors } from "./theme";
import type { DesktopAppearance } from "./theme";

type SettingsPageProps = {
  archived: ArchivedProject[];
  appearance: DesktopAppearance;
  onAppearanceChange: (mode: DesktopAppearance) => Promise<void>;
  disabled: boolean;
  error: string;
  loadUsage: Conversation["usageByDay"];
  fetchModels: Conversation["fetchProviderModels"];
  onSaveProviders: () => void;
  onRefresh: () => void;
  onRestore: (path: string) => void;
  onDelete: (entry: ArchivedProject) => void;
};

function ArchivedProjectRow(props: { entry: ArchivedProject; disabled: boolean; separated: boolean; onRestore: () => void; onDelete: () => void }) {
  return (
    <View
      testID={`archived-project-${props.entry.project.path}`}
      class={`flex-row items-center gap-3 px-4 py-3.5 ${props.separated ? "border-t" : ""}`}
      style={{ borderColor: colors.line }}
    >
      <Icon icon={Folder} size={18} tint="muted-foreground" />
      <View class="min-w-0 flex-1 gap-1">
        <View class="flex-row items-center gap-2">
          <Text class="min-w-0 shrink truncate text-base font-medium text-foreground" tooltip={props.entry.project.name}>
            {props.entry.project.name}
          </Text>
          <Text class="shrink-0 text-sm text-muted-foreground">{props.entry.chatCount} 个聊天</Text>
        </View>
        <Text class="truncate text-sm text-muted-foreground" tooltip={props.entry.project.path}>
          {props.entry.project.displayPath}
        </Text>
      </View>
      <View class="shrink-0 flex-row items-center gap-1.5">
        <Button
          testID={`restore-project-${props.entry.project.path}`}
          accessibilityLabel={`恢复项目 ${props.entry.project.name}`}
          variant="outline"
          size="lg"
          icon={Undo2}
          disabled={props.disabled}
          onPress={props.onRestore}
        >
          恢复
        </Button>
        <Button
          testID={`delete-project-${props.entry.project.path}`}
          accessibilityLabel={`删除归档项目 ${props.entry.project.name}`}
          variant="ghost"
          size="lg"
          disabled={props.disabled}
          onPress={props.onDelete}
        >
          <Text class="text-sm font-medium text-destructive">删除</Text>
        </Button>
      </View>
    </View>
  );
}

function ArchivedProjects(props: Pick<SettingsPageProps, "archived" | "disabled" | "error" | "onRefresh" | "onRestore" | "onDelete">) {
  return (
    <View class="gap-4">
      <If when={props.error}>
        <View class="items-start gap-2">
          <Text role="alert" class="text-sm text-destructive">{props.error}</Text>
          <Button variant="outline" size="lg" disabled={props.disabled} onPress={props.onRefresh}>刷新项目列表</Button>
        </View>
      </If>
      <Card style={{ paddingVertical: 0, gap: 0, borderColor: desktopColors.rule, boxShadow: "none" }}>
        <If when={props.archived.length > 0} else={
          <View testID="archived-projects-empty" class="flex-row items-start gap-3 p-4">
            <Icon icon={Folder} size={18} tint="muted-foreground" />
            <View class="min-w-0 flex-1 gap-1">
              <Text class="text-base font-medium text-foreground">暂无归档项目</Text>
              <Text class="text-sm leading-6 text-muted-foreground">可从聊天侧栏的项目菜单归档。</Text>
            </View>
          </View>
        }>
          <Each of={props.archived} key={(entry) => entry.project.path}>
            {(entry, index) => (
              <ArchivedProjectRow
                entry={entry()}
                disabled={props.disabled}
                separated={index() > 0}
                onRestore={() => props.onRestore(entry().project.path)}
                onDelete={() => props.onDelete(entry())}
              />
            )}
          </Each>
        </If>
      </Card>
    </View>
  );
}

const ModelIcon: IconNode = [
  ["rect", { x: "5", y: "5", width: "14", height: "14", rx: "2" }],
  ["path", { d: "M9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3M9 9h6v6H9z" }],
];
const ShortcutIcon: IconNode = [
  ["rect", { x: "2", y: "5", width: "20", height: "14", rx: "3" }],
  ["path", { d: "M6 9h.01M10 9h.01M14 9h.01M18 9h.01M6 13h.01M18 13h.01M10 15h4" }],
];
const UsageIcon: IconNode = [["path", { d: "M4 4v16h16M8 15v-3m5 3V8m5 7V5" }]];

const sections = [
  { id: "general", title: "通用", keywords: "外观 主题 浅色 深色 系统 配置 文件 general appearance theme config", icon: Settings, group: "app" },
  { id: "models", title: "模型设置", keywords: "提供商 服务 连接 密钥 地址 默认 刷新 model provider api endpoint", icon: ModelIcon, group: "app" },
  { id: "shortcuts", title: "键盘快捷键", keywords: "按键 新建聊天 发送 停止 右侧面板 keyboard shortcut", icon: ShortcutIcon, group: "app" },
  { id: "usage", title: "用量统计", keywords: "活动 热力图 消耗 历史 缓存 今日 token usage heatmap", icon: UsageIcon, group: "workspace" },
  { id: "archives", title: "归档项目", keywords: "恢复 删除 工作区 历史 聊天 archive restore project", icon: Folder, group: "workspace" },
] as const;

type SettingsSection = (typeof sections)[number]["id"];

const sectionGroups = [{ id: "app", title: "应用" }, { id: "workspace", title: "工作区" }] as const;
const settingsCard = () => ({ paddingVertical: 0, gap: 0, borderColor: desktopColors.rule, boxShadow: "none" as const });

function SettingsNavigation(props: { compact: boolean; titleBarHeight: number; selected: SettingsSection; onSelect: (section: SettingsSection) => void }) {
  const query = signal("");
  const results = computed(() => {
    const terms = query().trim().toLowerCase().split(/\s+/).filter(Boolean);
    return sections.filter(({ title, keywords }) => terms.every((term) => `${title} ${keywords}`.includes(term)));
  });

  function select(next: SettingsSection) {
    props.onSelect(next);
    query.set("");
  }

  return (
    <View class="min-h-0 shrink-0 border-r" role="navigation" accessibilityLabel="设置分类"
      style={{ width: props.compact ? 158 : 196, backgroundColor: desktopColors.sidebar, borderColor: desktopColors.rule }}>
      <If when={props.titleBarHeight > 0}>
        <View class="shrink-0" desktop={{ windowDrag: true }} style={{ height: props.titleBarHeight }} />
      </If>
      <View class="shrink-0 flex-row items-center gap-2 px-3 pb-2" style={{ paddingTop: props.titleBarHeight ? 0 : 12 }}>
        <Icon icon={Search} size={15} tint={desktopColors.quiet} />
        <Input
          testID="settings-search" accessibilityLabel="搜索设置" placeholder="搜索设置" autoFocus
          value={query()} onChange={({ value }) => query.set(value)} submitBehavior="submit"
          onSubmit={() => { const first = results()[0]; if (first) select(first.id); }}
          style={{ flex: 1, minWidth: 0, backgroundColor: desktopColors.paper, borderColor: desktopColors.rule, paddingHorizontal: 8 }}
        />
        <If when={!!query()}>
          <IconButton icon={X} size="sm" accessibilityLabel="清除搜索" onPress={() => query.set("")} />
        </If>
      </View>
      <Scroll class="min-h-0 flex-1" contentClass="gap-4 px-3 pt-2 pb-4">
        <If when={results().length} else={<Text class="px-2 pt-2 text-sm text-muted-foreground" accessibilityLiveRegion="polite">没有匹配的设置</Text>}>
          <Each of={sectionGroups} key={(group) => group.id}>
            {(group) => {
              const entries = () => results().filter(({ group: id }) => id === group().id);
              return (
                <If when={entries().length}>
                  <View class="gap-1">
                    <Text role="header" class="px-2 pb-1 text-xs font-medium text-muted-foreground">{group().title}</Text>
                    <Each of={entries()} key={(entry) => entry.id}>
                      {(entry) => {
                        const active = () => props.selected === entry().id;
                        return (
                          <Button
                            testID={`settings-${entry().id}`} variant="ghost" size="default" selected={active()}
                            accessibilityState={{ selected: active() }} accessibilityLabel={entry().title}
                            onPress={() => select(entry().id)}
                            style={{ justifyContent: "flex-start", paddingHorizontal: 8, borderWidth: 0, backgroundColor: active() ? desktopColors.selected : "transparent" }}
                          >
                            <View class="min-w-0 flex-1 flex-row items-center gap-2">
                              <Icon icon={entry().icon} size={17} tint={active() ? desktopColors.brand : desktopColors.quiet} />
                              <Text class="min-w-0 flex-1 truncate text-sm font-medium" style={{ color: active() ? desktopColors.brand : desktopColors.ink }}>{entry().title}</Text>
                            </View>
                          </Button>
                        );
                      }}
                    </Each>
                  </View>
                </If>
              );
            }}
          </Each>
        </If>
      </Scroll>
    </View>
  );
}

const appearanceOptions = [
  { id: "system", title: "跟随系统" }, { id: "light", title: "浅色" }, { id: "dark", title: "深色" },
] as const;

function AppearanceSample(props: { dark: boolean }) {
  return (
    <View class="min-w-0 flex-1 flex-row" style={{ backgroundColor: props.dark ? "#202530" : "#F8FAFD" }}>
      <View style={{ width: 13, backgroundColor: props.dark ? "#303746" : "#E1E7F0" }} />
      <View class="min-w-0 flex-1 gap-1 px-1.5 pt-2">
        <View class="h-1 w-full rounded-sm" style={{ backgroundColor: props.dark ? "#565F71" : "#D4DCE9" }} />
        <View class="h-1 w-2/3 rounded-sm" style={{ backgroundColor: props.dark ? "#475365" : "#E4EAF3" }} />
      </View>
    </View>
  );
}

function GeneralSettings(props: {
  appearance: DesktopAppearance;
  disabled: boolean;
  opening: boolean;
  configError: string;
  onAppearanceChange: (mode: DesktopAppearance) => Promise<void>;
  onOpenConfig: () => void;
}) {
  const pendingAppearance = signal<DesktopAppearance | undefined>(undefined);
  const appearanceError = signal("");
  async function changeAppearance(mode: DesktopAppearance) {
    if (mode === props.appearance || pendingAppearance() || props.disabled) return;
    pendingAppearance.set(mode);
    appearanceError.set("");
    try {
      await props.onAppearanceChange(mode);
    } catch (error: unknown) {
      appearanceError.set(`无法保存外观设置。${error instanceof Error ? error.message : String(error)}`);
    } finally {
      pendingAppearance.set(undefined);
    }
  }
  return (
    <View class="gap-6">
      <View class="gap-3">
        <Text role="header" class="text-base font-semibold text-foreground">外观</Text>
        <View class="flex-row gap-2">
          <Each of={appearanceOptions} key={(option) => option.id}>
            {(option) => {
              const active = () => option().id === props.appearance;
              return (
                <Button
                  testID={`settings-appearance-${option().id}`} variant="outline" size="default" selected={active()}
                  accessibilityState={{ selected: active() }} accessibilityLabel={option().title}
                  busy={pendingAppearance() === option().id} disabled={props.disabled || !!pendingAppearance()}
                  onPress={() => { void changeAppearance(option().id); }}
                  style={{ minWidth: 0, flex: 1, height: 84, flexDirection: "column", justifyContent: "center", paddingHorizontal: 8, backgroundColor: active() ? desktopColors.selected : desktopColors.paper, borderColor: active() ? desktopColors.brand : desktopColors.rule }}
                >
                  <View class="w-full flex-row overflow-hidden rounded-sm" accessibilityElementsHidden style={{ height: 32, maxWidth: 110 }}>
                    <AppearanceSample dark={option().id === "dark"} />
                    <If when={option().id === "system"}><AppearanceSample dark /></If>
                  </View>
                  <View class="flex-row items-center gap-1">
                    <If when={active()}><Icon icon={Check} size={12} tint={desktopColors.brand} /></If>
                    <Text class="text-xs font-medium text-foreground">{option().title}</Text>
                  </View>
                </Button>
              );
            }}
          </Each>
        </View>
        <If when={appearanceError()}>
          <Text role="alert" class="text-sm text-destructive">{appearanceError()}</Text>
        </If>
      </View>
      <View class="gap-3">
        <Text role="header" class="text-base font-semibold text-foreground">本地配置</Text>
        <Card style={settingsCard()}>
          <View class="flex-row flex-wrap items-center justify-between gap-2 px-4 py-3">
            <View class="min-w-0 flex-1 gap-1">
              <Text class="text-sm font-medium text-foreground">配置文件</Text>
              <Text class="font-mono text-xs text-muted-foreground">~/.yoke/config.toml</Text>
            </View>
            <Button testID="open-config-file" icon={File} variant="outline" size="sm" busy={props.opening} onPress={props.onOpenConfig}>
              打开文件
            </Button>
          </View>
          <If when={props.configError}>
            <Text role="alert" class="border-t px-4 py-3 text-sm text-destructive" style={{ borderColor: desktopColors.rule }}>{props.configError}</Text>
          </If>
        </Card>
      </View>
    </View>
  );
}

const shortcutEntries = [
  { title: "新建聊天", detail: "开始不关联项目的聊天", chord: desktopShortcuts.newChat },
  { title: "打开设置", chord: desktopShortcuts.settings },
  { title: "切换右侧面板", chord: desktopShortcuts.workspace },
  { title: "发送消息", detail: "输入框聚焦时", chord: desktopShortcuts.send },
  { title: "输入框换行", chord: desktopShortcuts.newline },
  { title: "停止运行", detail: "任务正在执行时", chord: desktopShortcuts.stop },
] as const;

function shortcutKeyLabels(chord: string) {
  const mac = platform.os === "macos";
  const labels = new Map([
    ["mod", mac ? "Command" : "Ctrl"],
    ["alt", mac ? "Option" : "Alt"],
    ["shift", "Shift"],
    ["enter", mac ? "Return" : "Enter"],
    ["escape", "Esc"],
  ]);
  return chord.split("+").map((key) => labels.get(key) ?? key.toUpperCase());
}

function ShortcutSettings() {
  return (
    <Card style={settingsCard()}>
      <Each of={shortcutEntries} key={(entry) => entry.chord}>
        {(entry, index) => {
          const detail = () => {
            const shortcut = entry();
            return "detail" in shortcut ? shortcut.detail : undefined;
          };
          return (
            <View class={`min-w-0 flex-row flex-wrap items-center gap-x-3 gap-y-2 px-4 py-3 ${index() ? "border-t" : ""}`} style={{ borderColor: desktopColors.rule }}>
              <View class="flex-1 gap-1" style={{ minWidth: 100 }}>
                <Text class="text-sm font-medium text-foreground">{entry().title}</Text>
                <If when={detail()}>{(hint) => <Text class="text-xs text-muted-foreground">{hint()}</Text>}</If>
              </View>
              <View class="flex-row flex-wrap items-center gap-1.5">
                <Each of={shortcutKeyLabels(entry().chord)} key={(label) => label}>
                  {(label) => (
                    <View class="min-w-6 items-center rounded-sm border px-2 py-1" style={{ borderColor: desktopColors.rule, backgroundColor: desktopColors.sidebar }}>
                      <Text class="text-xs font-medium text-foreground">{label()}</Text>
                    </View>
                  )}
                </Each>
              </View>
            </View>
          );
        }}
      </Each>
    </Card>
  );
}

function SettingsPanel(props: { active: boolean; label: string; children?: JSX.Element }) {
  return (
    <Scroll
      class="min-h-0 min-w-0 flex-1"
      accessibilityLabel={props.label}
      accessibilityElementsHidden={!props.active}
      style={{ display: props.active ? "flex" : "none" }}
    >
      <View class="mx-auto w-full max-w-[760px] gap-6 px-5 pt-5 pb-8">{props.children}</View>
    </Scroll>
  );
}

export function SettingsPage(props: SettingsPageProps) {
  const window = currentWindow();
  const titleBar = () => window.titleBar();
  const section = signal<SettingsSection>("general");
  const usageVisited = signal(false);
  const configError = signal("");
  const opening = signal(false);
  const compact = signal(false);
  const deleteTarget = signal<ArchivedProject | undefined>(undefined);
  let cancelDeleteButton: ViewRef | undefined;
  const deleteDescription = computed(() => {
    const target = deleteTarget();
    return target ? `将从 Yoke 删除「${target.project.name}」及其 ${target.chatCount} 个聊天。删除后无法恢复，磁盘上的项目文件会保留。` : "";
  });

  function selectSection(next: SettingsSection) {
    batch(() => {
      if (next === "usage") usageVisited.set(true);
      section.set(next);
    });
  }

  async function openConfig() {
    if (opening()) return;
    configError.set("");
    opening.set(true);
    try {
      await Conversation.openConfigFile();
    } catch (error: unknown) {
      configError.set(error instanceof Error ? error.message : String(error));
    } finally {
      opening.set(false);
    }
  }

  return (
    <View testID="settings-page" class="min-w-0 min-h-0 flex-1"
      style={{ backgroundColor: desktopColors.workspace }} onLayout={({ bounds }) => compact.set(bounds.size.width < 730)}>
      <View class="min-h-0 min-w-0 flex-1 flex-row">
        <SettingsNavigation compact={compact()} titleBarHeight={titleBar().height} selected={section()} onSelect={selectSection} />
        <View class="min-h-0 min-w-0 flex-1">
          <View class="shrink-0 justify-center border-b" desktop={{ windowDrag: titleBar().height > 0 }}
            style={{ height: titleBar().height || 48, paddingRight: titleBar().right, borderColor: desktopColors.rule, backgroundColor: desktopColors.paper }}>
            <View class="mx-auto w-full max-w-[760px] px-5">
              <Text role="header" class="text-base font-semibold text-foreground">{sections.find(({ id }) => id === section())?.title}</Text>
            </View>
          </View>
          <SettingsPanel active={section() === "general"} label="通用">
            <GeneralSettings appearance={props.appearance} disabled={props.disabled} onAppearanceChange={props.onAppearanceChange}
              opening={opening()} configError={configError()} onOpenConfig={() => { void openConfig(); }} />
          </SettingsPanel>
          <SettingsPanel active={section() === "models"} label="模型设置">
            <ProviderSettings disabled={props.disabled} fetchModels={props.fetchModels} onSave={props.onSaveProviders} />
          </SettingsPanel>
          <SettingsPanel active={section() === "shortcuts"} label="键盘快捷键">
            <ShortcutSettings />
          </SettingsPanel>
          <If when={usageVisited()}>
            <SettingsPanel active={section() === "usage"} label="用量统计">
              <UsageSettings load={props.loadUsage} />
            </SettingsPanel>
          </If>
          <SettingsPanel active={section() === "archives"} label="归档项目">
            <ArchivedProjects archived={props.archived} disabled={props.disabled} error={props.error}
              onRefresh={props.onRefresh} onRestore={props.onRestore} onDelete={deleteTarget.set} />
          </SettingsPanel>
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
          <Text testID="project-delete-details" class="text-sm leading-6 text-muted-foreground">{deleteDescription()}</Text>
          <DialogFooter>
            <Button ref={(node) => { cancelDeleteButton = node; }} testID="cancel-delete-project" onPress={() => deleteTarget.set(undefined)}>
              取消
            </Button>
            <Button testID="confirm-delete-project" variant="destructive" disabled={props.disabled} onPress={() => {
              const target = deleteTarget();
              if (target && !props.disabled) {
                props.onDelete(target);
                deleteTarget.set(undefined);
              }
            }}>
              删除项目
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </View>
  );
}
