import { batch, Scroll, signal, Text, View } from "nsh";
import type { JSX, ViewRef } from "nsh";
import { Conversation } from "yoke/native";

import { ProviderSettings } from "./ProviderSettings";
import type { ArchivedProject } from "./ProjectSidebar";
import { UsageSettings } from "./UsageSettings";
import { colors } from "./shadcn/theme";
import { Button } from "./shadcn/ui/button";
import { Card } from "./shadcn/ui/card";
import { ArrowLeft, File, Folder, Icon, Undo2 } from "./shadcn/ui/lib/icons";
import { Tabs, TabsList, TabsTrigger } from "./shadcn/ui/tabs";

type SettingsPageProps = {
  archived: ArchivedProject[];
  compact: boolean;
  initialSection: SettingsSection;
  disabled: boolean;
  error: string;
  backButtonRef: (node: ViewRef | undefined) => void;
  onBack: () => void;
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
      <Card style={{ paddingVertical: 0, gap: 0 }}>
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

const sections = [
  { id: "models", title: "模型" },
  { id: "usage", title: "用量统计" },
  { id: "archives", title: "归档项目" },
] as const;

export type SettingsSection = (typeof sections)[number]["id"];

const column = "w-full max-w-[768px] mx-auto px-6";

function SettingsTabs(props: { selected: SettingsSection; onSelect: (section: SettingsSection) => void }) {
  return (
    <Tabs value={props.selected}>
      <TabsList variant="line" accessibilityLabel="设置分类" orientation="horizontal">
        <Each of={sections} key={(section) => section.id}>
          {(section) => (
            <TabsTrigger
              testID={`settings-${section().id}`}
              value={section().id}
              onPress={() => props.onSelect(section().id)}
            >
              {section().title}
            </TabsTrigger>
          )}
        </Each>
      </TabsList>
    </Tabs>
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
      <View class={`${column} gap-6 pt-6 pb-8`}>{props.children}</View>
    </Scroll>
  );
}

export function SettingsPage(props: SettingsPageProps) {
  const section = signal(props.initialSection);
  const usageVisited = signal(props.initialSection === "usage");
  const configError = signal("");
  const opening = signal(false);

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
    <View testID="settings-page" class="min-w-0 min-h-0 flex-1 bg-background">
      <View class="shrink-0">
        <View class={column}>
          <View class="h-16 flex-row items-center justify-between gap-2">
            <Text role="header" class="text-xl font-semibold text-foreground">设置</Text>
            <View class="shrink-0 flex-row items-center gap-1">
              <Button testID="open-config-file" icon={File} variant="ghost" size="default" busy={opening()} onPress={() => { void openConfig(); }}>
                打开配置文件
              </Button>
              <Button ref={props.backButtonRef} testID="back-to-chat" icon={ArrowLeft} variant="ghost" size="default" disabled={props.disabled} onPress={props.onBack}>
                返回聊天
              </Button>
            </View>
          </View>
          <SettingsTabs selected={section()} onSelect={selectSection} />
        </View>
      </View>
      <If when={configError()}>
        <View class={`${column} py-2`}><Text role="alert" class="text-sm text-destructive">{configError()}</Text></View>
      </If>
      <SettingsPanel active={section() === "models"} label="模型">
        <ProviderSettings compact={props.compact} disabled={props.disabled} fetchModels={props.fetchModels} onSave={props.onSaveProviders} />
      </SettingsPanel>
      <If when={usageVisited()}>
        <SettingsPanel active={section() === "usage"} label="用量统计">
          <UsageSettings load={props.loadUsage} />
        </SettingsPanel>
      </If>
      <SettingsPanel active={section() === "archives"} label="归档项目">
        <ArchivedProjects
          archived={props.archived} disabled={props.disabled} error={props.error}
          onRefresh={props.onRefresh} onRestore={props.onRestore} onDelete={props.onDelete}
        />
      </SettingsPanel>
    </View>
  );
}
