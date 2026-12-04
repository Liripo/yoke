import { Clipboard, openUrl, split, View, type ViewProps, type ViewRef } from "nsh";
import { Menu } from "nsh/desktop";

export function searchWithGoogle(text: string) {
  const query = encodeURIComponent(text.trim());
  if (query) void openUrl(`https://www.google.com/search?q=${query}`);
}

export function SelectableContent(props: Omit<ViewProps, "ref" | "selectable" | "selectionMenu" | "onSelectionChange" | "onContextMenu"> & {
  copyLabel: string;
  copyText: string;
  onCopy?: (text: string) => void;
}) {
  const [local, view] = split(props, ["children", "copyLabel", "copyText", "onCopy"]);
  let area: ViewRef | undefined;
  let selection = "";
  return (
    <View
      {...view}
      selectable
      ref={(node) => { area = node; }}
      onSelectionChange={({ text }) => { selection = text; }}
      onContextMenu={({ pagePosition }) => {
        const selected = selection;
        const text = local.copyText;
        void Menu.popup([
          !!selected.trim() && { label: "用 Google 搜索", onSelect: () => searchWithGoogle(selected) },
          { label: "复制", shortcut: "mod+c", disabled: !selected, onSelect: () => { void Clipboard.writeText(selected); } },
          { label: "全选", shortcut: "mod+a", onSelect: () => area?.selectAll() },
          !!text && {
            label: local.copyLabel,
            onSelect: () => {
              if (local.onCopy) local.onCopy(text);
              else void Clipboard.writeText(text);
            },
          },
        ], pagePosition);
      }}
    >
      {local.children}
    </View>
  );
}
