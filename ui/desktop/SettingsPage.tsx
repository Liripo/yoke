import { Scroll, Text, View } from "nsh";
import type { ViewRef } from "nsh";
import type { Conversation } from "yoke/native";

import { ProviderSettings } from "./ProviderSettings";
import type { ArchivedProject } from "./ProjectSidebar";
import { colors, rounded, shape } from "./shadcn/theme";
import { Button } from "./shadcn/ui/button";
import { ArrowLeft, Folder, Icon, Undo2 } from "./shadcn/ui/lib/icons";

type SettingsPageProps = {
  archived: ArchivedProject[];
  disabled: boolean;
  error: string;
  backButtonRef: (node: ViewRef | undefined) => void;
  onBack: () => void;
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
          <Text class="min-w-0 shrink truncate text-sm font-semibold text-foreground" tooltip={props.entry.project.name}>
            {props.entry.project.name}
          </Text>
          <Text class="shrink-0 text-xs text-muted-foreground">{props.entry.chatCount} 个聊天</Text>
        </View>
        <Text class="truncate text-xs text-muted-foreground" tooltip={props.entry.project.path}>
          {props.entry.project.displayPath}
        </Text>
      </View>
      <View class="shrink-0 flex-row items-center gap-1.5">
        <Button
          testID={`restore-project-${props.entry.project.path}`}
          accessibilityLabel={`恢复项目 ${props.entry.project.name}`}
          variant="outline"
          size="sm"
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
          size="sm"
          disabled={props.disabled}
          onPress={props.onDelete}
        >
          <Text class="text-sm font-medium text-destructive">删除</Text>
        </Button>
      </View>
    </View>
  );
}

export function SettingsPage(props: SettingsPageProps) {
  const column = "w-full max-w-[768px] mx-auto px-6";
  return (
    <View testID="settings-page" class="min-w-0 flex-1">
      <View class="h-20 shrink-0 justify-center border-b border-border">
        <View class={`${column} flex-row items-center justify-between gap-4`}>
          <Text role="header" class="text-xl font-semibold text-foreground">设置</Text>
          <Button
            ref={props.backButtonRef}
            testID="back-to-chat"
            icon={ArrowLeft}
            variant="ghost"
            size="sm"
            disabled={props.disabled}
            onPress={props.onBack}
          >
            返回聊天
          </Button>
        </View>
      </View>
      <Scroll class="min-h-0 flex-1">
        <View class={`${column} gap-7 pt-8 pb-6`}>
          <ProviderSettings disabled={props.disabled} fetchModels={props.fetchModels} onSave={props.onSaveProviders} />
          <View class="gap-4">
            <View class="gap-1.5">
              <Text testID="archived-projects-heading" role="header" class="text-lg font-semibold text-foreground">
                归档项目
              </Text>
              <Text class="text-sm leading-6 text-muted-foreground">恢复项目后，可以在侧栏继续其中的聊天。</Text>
            </View>
            <If when={props.error}>
              <View class="items-start gap-2">
                <Text role="alert" class="text-sm text-destructive">{props.error}</Text>
                <Button variant="outline" size="sm" disabled={props.disabled} onPress={props.onRefresh}>
                  刷新项目列表
                </Button>
              </View>
            </If>
            <View class="border border-border bg-card" style={rounded(shape.container)}>
              <If when={props.archived.length > 0} else={
                <View testID="archived-projects-empty" class="flex-row items-start gap-3 p-4">
                  <View class="justify-center pt-0.5">
                    <Icon icon={Folder} size={18} tint="muted-foreground" />
                  </View>
                  <View class="min-w-0 flex-1 gap-1">
                    <Text class="text-sm font-semibold text-foreground">暂无归档项目</Text>
                    <Text class="text-sm leading-6 text-muted-foreground">从侧栏的项目菜单归档后，项目会显示在这里。</Text>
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
            </View>
          </View>
        </View>
      </Scroll>
    </View>
  );
}
