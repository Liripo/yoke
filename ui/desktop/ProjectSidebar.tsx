import { Clipboard, computed, List, platform, View, Text } from "nsh";
import { Menu as DesktopMenu } from "nsh/desktop";
import type { ViewStyle } from "nsh";
import type { Conversation } from "yoke/native";

import { colors, motion } from "./shadcn/theme";
import { Button, IconButton } from "./shadcn/ui/button";
import { Copy, Ellipsis, Folder, FolderOpen, Icon, SquarePen } from "./shadcn/ui/lib/icons";
import type { IconNode } from "./shadcn/ui/lib/icons";
import { Menu, MenuContent, MenuItem, MenuSeparator, MenuTrigger } from "./shadcn/ui/menu";
import { desktopColors } from "./theme";

export type Projects = Awaited<ReturnType<Conversation["listProjects"]>>;
export type ArchivedProject = Projects["archived"][number];

type Project = Projects["active"][number];
type Session = Awaited<ReturnType<Conversation["listSessions"]>>[number];
type RecentSession = Awaited<ReturnType<Conversation["listRecentSessions"]>>[number];

export type ProjectAction = "new-chat" | "show-files" | "open-folder" | "copy-path" | "archive";
type SidebarRow =
  | { kind: "project"; key: string; project: Project }
  | { kind: "heading"; key: string; label: string }
  | { kind: "chat"; key: string; project?: Project; session: Session; recent: boolean };

const archiveIcon: IconNode = [
  ["rect", { x: "2", y: "3", width: "20", height: "5", rx: "1" }],
  ["path", { d: "M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8M10 12h4" }],
];

const projectActions = [
  { action: "show-files", testID: "project-show-files", label: "显示文件", icon: Folder },
  {
    action: "open-folder",
    testID: "project-open-folder",
    label: platform.os === "macos" ? "在 Finder 中显示"
      : platform.os === "windows" ? "在资源管理器中打开" : "打开项目文件夹",
    icon: FolderOpen,
  },
  { action: "copy-path", testID: "project-copy-path", label: "复制路径", icon: Copy },
  { action: "archive", testID: "archive-project", label: "归档项目", icon: archiveIcon },
] as const;

const sidebarButton: ViewStyle = { minWidth: 0, height: 32, justifyContent: "flex-start" };

function ProjectMenuItem(props: { testID: string; icon: IconNode; label: string; onSelect: () => void }) {
  return (
    <MenuItem
      testID={props.testID}
      accessibilityLabel={props.label}
      onSelect={() => props.onSelect()}
    >
      <View class="flex-row items-center gap-2">
        <Icon icon={props.icon} size={15} tint="muted-foreground" />
        <Text class="text-sm text-foreground">{props.label}</Text>
      </View>
    </MenuItem>
  );
}

function ProjectMenu(props: {
  path: string;
  name: string;
  open: boolean;
  disabled: boolean;
  onOpenChange: (open: boolean) => void;
  onAction: (action: ProjectAction) => void;
}) {
  return (
    <Menu
      open={props.open && !props.disabled}
      onOpenChange={({ open }) => props.onOpenChange(open)}
    >
      <MenuTrigger>
        <IconButton
          testID={`project-menu-${props.path}`}
          accessibilityLabel={`${props.name}的项目操作`}
          tooltip="项目操作"
          size="sm"
          icon={Ellipsis}
          disabled={props.disabled}
        />
      </MenuTrigger>
      <MenuContent placement="right" offset={5} margin={8} popupStyle={{ minWidth: 158 }}>
        <Each of={projectActions} key={(item) => item.action}>
          {(item) => (
            <>
              <If when={item().action === "archive"}><MenuSeparator /></If>
              <ProjectMenuItem
                testID={`${item().testID}-${props.path}`}
                label={item().label}
                icon={item().icon}
                onSelect={() => props.onAction(item().action)}
              />
            </>
          )}
        </Each>
      </MenuContent>
    </Menu>
  );
}

type ProjectSidebarProps = {
  projects: Project[];
  selectedPath?: string;
  activeId?: string;
  sessions: Session[];
  recent: RecentSession[];
  expanded: boolean;
  menuPath?: string;
  disabled: boolean;
  onOpenProject: (path: string) => void;
  onOpenChat: (path: string | undefined, sessionId: string) => void;
  onMenuChange: (path: string, open: boolean) => void;
  onAction: (path: string, action: ProjectAction) => void;
};

export function ProjectSidebar(props: ProjectSidebarProps) {
  const rows = computed(() => {
    const result: SidebarRow[] = [];
    const activePaths = new Set(props.projects.map(({ path }) => path));
    for (const project of props.projects) {
      result.push({ kind: "project", key: `project-${project.path}`, project });
      if (props.expanded && project.path === props.selectedPath) {
        for (const session of props.sessions) {
          result.push({ kind: "chat", key: `session-${session.id}`, project, session, recent: false });
        }
      }
    }

    const today = new Date();
    today.setHours(0, 0, 0, 0);
    const yesterday = new Date(today);
    yesterday.setDate(today.getDate() - 1);
    const todayChats: RecentSession[] = [];
    const yesterdayChats: RecentSession[] = [];
    const earlierChats: RecentSession[] = [];
    for (const entry of props.recent) {
      if (entry.project && !activePaths.has(entry.project.path)) continue;
      const time = entry.updatedAtMs ?? 0;
      const chats = time >= today.getTime() ? todayChats : time >= yesterday.getTime() ? yesterdayChats : earlierChats;
      chats.push(entry);
    }
    const recentGroups = [
      { key: "recent-today", label: "今天", items: todayChats },
      { key: "recent-yesterday", label: "昨天", items: yesterdayChats },
      { key: "recent-earlier", label: "更早", items: earlierChats },
    ];
    if (recentGroups.some(({ items }) => items.length > 0)) {
      result.push({ kind: "heading", key: "recent-heading", label: "最近" });
      for (const { key, label, items } of recentGroups) {
        if (!items.length) continue;
        result.push({ kind: "heading", key, label });
        for (const session of items) {
          const { project } = session;
          result.push({ kind: "chat", key: `recent-session-${session.id}`, project: project ?? undefined, session, recent: true });
        }
      }
    }

    return result;
  });

  return (
    <List
      testID="session-list"
      accessibilityLabel="项目和最近的聊天"
      class="min-h-0 flex-1"
      contentClass="px-3 pb-3"
      each={rows()}
      keyExtractor={({ key }) => key}
      estimatedItemSize={32}
    >
      {(item) => {
        const projectRow = () => {
          const row = item();
          return row.kind === "project" ? row.project : undefined;
        };
        const chatRow = () => {
          const row = item();
          return row.kind === "chat" ? row : undefined;
        };
        const heading = () => {
          const row = item();
          return row.kind === "heading" ? row : undefined;
        };
        const projectSelected = () => projectRow()?.path === props.selectedPath;
        const expanded = () => projectSelected() && props.expanded;
        const chatSelected = () => {
          const row = chatRow();
          return row !== undefined && props.activeId === row.session.id && props.selectedPath === row.project?.path;
        };
        return (
          <View>
            <If when={projectRow()}>
              {(entry) => (
                <View
                  class={`group/project flex-row items-center gap-1 ${entry().path === props.projects[0]?.path ? "" : "pt-1.5"}`}
                  onContextMenu={({ pagePosition }) => {
                    if (props.disabled) return;
                    const { path } = entry();
                    props.onMenuChange(path, false);
                    void DesktopMenu.popup([
                      { label: "新建聊天", onSelect: () => props.onAction(path, "new-chat") },
                      ...projectActions.flatMap(({ action, label }) => [
                        ...(action === "archive" ? [{ type: "separator" as const }] : []),
                        { label, onSelect: () => props.onAction(path, action) },
                      ]),
                    ], pagePosition);
                  }}
                >
                  <Button
                    testID={`project-${entry().path}`}
                    accessibilityLabel={entry().name}
                    accessibilityHint={expanded() ? "已展开，按下收起聊天" : "按下展开聊天"}
                    accessibilityState={{ expanded: expanded() }}
                    tooltip={entry().displayPath}
                    variant="ghost"
                    size="sm"
                    disabled={props.disabled}
                    selected={projectSelected()}
                    style={{ ...sidebarButton, backgroundImage: "none", backgroundColor: "transparent", boxShadow: "none", borderWidth: 0, flex: 1, paddingHorizontal: 8 }}
                    hoverStyle={{ backgroundColor: colors.accent }}
                    onPress={() => props.onOpenProject(entry().path)}
                  >
                    <View class="min-w-0 flex-1 flex-row items-center gap-2">
                      <Icon icon={expanded() ? FolderOpen : Folder} size={15} tint={desktopColors.quiet} />
                      <Text class={`min-w-0 flex-1 truncate text-sm ${projectSelected() ? "font-semibold text-foreground" : "text-muted-foreground"}`}>{entry().name}</Text>
                    </View>
                  </Button>
                  <View
                    class={`shrink-0 flex-row items-center gap-1 group-hover/project:opacity-100 group-focus-within/project:opacity-100 ${props.menuPath === entry().path ? "opacity-100" : "opacity-0"}`}
                    style={motion.transition("opacity", "state")}
                  >
                    <ProjectMenu
                      path={entry().path}
                      name={entry().name}
                      open={props.menuPath === entry().path}
                      disabled={props.disabled}
                      onOpenChange={(open) => props.onMenuChange(entry().path, open)}
                      onAction={(action) => props.onAction(entry().path, action)}
                    />
                    <IconButton
                      testID={`project-new-chat-${entry().path}`}
                      accessibilityLabel={`在 ${entry().name} 新建聊天`}
                      tooltip="新建项目聊天"
                      variant="ghost"
                      size="sm"
                      icon={SquarePen}
                      disabled={props.disabled}
                      onPress={() => props.onAction(entry().path, "new-chat")}
                    />
                  </View>
                </View>
              )}
            </If>
            <If when={chatRow()}>
              {(row) => (
                <View onContextMenu={({ pagePosition }) => {
                  const { session, project } = row();
                  void DesktopMenu.popup([
                    { label: "打开聊天", disabled: props.disabled, onSelect: () => props.onOpenChat(project?.path, session.id) },
                    { label: "复制聊天标题", onSelect: () => { void Clipboard.writeText(session.title); } },
                  ], pagePosition);
                }}>
                  <Button
                    testID={row().recent ? `recent-session-${row().session.id}` : `session-${row().session.id}`}
                    accessibilityLabel={row().recent && row().project ? `${row().session.title}，${row().project?.name}` : row().session.title}
                    tooltip={row().recent && row().project ? `${row().session.title}\n${row().project?.displayPath}` : row().session.title}
                    variant="ghost"
                    size="sm"
                    style={[
                      sidebarButton,
                      { borderWidth: 0, height: row().recent ? 32 : 30, paddingLeft: row().recent ? 8 : 31 },
                      chatSelected() ? { backgroundColor: desktopColors.selected, backgroundImage: "none", boxShadow: "none" } : null,
                    ]}
                    disabled={props.disabled}
                    selected={chatSelected()}
                    onPress={() => props.onOpenChat(row().project?.path, row().session.id)}
                  >
                    <Text class={`min-w-0 flex-1 truncate text-sm ${chatSelected() ? "font-semibold text-foreground" : "text-muted-foreground"}`}>
                      {row().session.title}
                    </Text>
                  </Button>
                </View>
              )}
            </If>
            <If when={heading()}>
              {(row) => (
                <View class={row().key === "recent-heading" ? "px-1 pb-1.5 pt-5" : "px-2 pb-1 pt-2"}>
                  <Text testID={row().key} role="header" class="text-xs font-semibold" style={{ color: desktopColors.quiet }}>{row().label}</Text>
                </View>
              )}
            </If>
          </View>
        );
      }}
    </List>
  );
}
