import { keymap, Text, View, type ViewRef } from "nsh";

import { IconButton } from "./shadcn/ui/button";
import { Ellipsis, Folder, Icon, PanelRight } from "./shadcn/ui/lib/icons";
import { Menu, MenuContent, MenuItem, MenuSeparator, MenuTrigger } from "./shadcn/ui/menu";
import { desktopShortcuts } from "./shortcuts";
import { desktopColors } from "./theme";

export function ChatHeader(props: {
  title?: string;
  project?: { name: string; displayPath: string };
  workspaceOpen: boolean;
  onToggleWorkspace: () => void;
  workspaceButtonRef: (button: ViewRef) => void;
  canNavigate: boolean;
  onCopyTitle: () => void;
  onFirst: () => void;
  onLatest: () => void;
}) {
  const workspaceLabel = () => props.workspaceOpen ? "收起右侧栏" : "展开右侧栏";

  return (
    <View
      testID="chat-header"
      class="h-14 shrink-0 flex-row items-center gap-3 border-b px-4"
      style={{ borderColor: props.title ? desktopColors.rule : "transparent" }}
    >
      <View class="min-w-0 flex-1 gap-0.5">
        <If when={props.title}>
          <Text testID="chat-title" role="header" class="truncate text-sm font-semibold text-foreground" tooltip={props.title}>{props.title}</Text>
          <If when={props.project}>
            {(project) => (
              <View class="min-w-0 flex-row items-center gap-1.5" tooltip={project().displayPath}>
                <Icon icon={Folder} size={12} tint={desktopColors.quiet} />
                <Text class="min-w-0 shrink truncate text-xs text-muted-foreground">{project().name}</Text>
              </View>
            )}
          </If>
        </If>
      </View>
      <If when={props.title}>
        <Menu>
          <MenuTrigger>
            <IconButton testID="chat-actions" size="sm" variant="ghost" icon={Ellipsis} accessibilityLabel="会话操作" tooltip="会话操作" />
          </MenuTrigger>
          <MenuContent placement="bottom" align="end" offset={5} popupStyle={{ minWidth: 156 }}>
            <MenuItem testID="chat-copy-title" onSelect={props.onCopyTitle}>复制会话标题</MenuItem>
            <If when={props.canNavigate}>
              <MenuSeparator />
              <MenuItem testID="chat-jump-first" onSelect={props.onFirst}>跳到开头</MenuItem>
              <MenuItem testID="chat-jump-latest" onSelect={props.onLatest}>跳到最新消息</MenuItem>
            </If>
          </MenuContent>
        </Menu>
      </If>
      <IconButton
        ref={(button) => props.workspaceButtonRef(button)}
        testID="toggle-workspace-pane"
        icon={PanelRight}
        accessibilityLabel={workspaceLabel()}
        expanded={props.workspaceOpen}
        tooltip={`${workspaceLabel()} · ${keymap.label(desktopShortcuts.workspace)}`}
        selected={props.workspaceOpen}
        onPress={props.onToggleWorkspace}
      />
    </View>
  );
}
