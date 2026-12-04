import { Text, View } from "nsh";
import type { Conversation } from "yoke/native";

import { SelectableContent } from "./SelectableContent";
import { TurnUsageDetails } from "./SessionFooter";
import { TurnActivity } from "./TurnActivity";
import { IconButton } from "./shadcn/ui/button";
import { Copy } from "./shadcn/ui/lib/icons";
import { TextView } from "./shadcn/ui/text-view";
import { desktopColors } from "./theme";

export type Message = Awaited<ReturnType<Conversation["openSession"]>>["messages"][number];
export type TraceItem = Message["trace"][number];

export function Prompt(props: { text: string }) {
  return (
    <SelectableContent testID="user-message-text" class="self-end max-w-[92%] rounded-xl px-4 py-2.5" style={{ backgroundColor: desktopColors.selected }}
      accessibilityLabel="用户消息" copyLabel="复制消息" copyText={props.text}>
      <Text class="text-base leading-6 text-foreground">{props.text}</Text>
    </SelectableContent>
  );
}

function formatCompletedTime(ms: number) {
  const date = new Date(ms);
  const hour = String(date.getHours()).padStart(2, "0");
  const minute = String(date.getMinutes()).padStart(2, "0");
  return `${date.getMonth() + 1}月${date.getDate()}日 ${hour}:${minute}`;
}

export function ChatTurn(props: {
  message: Message;
  index: number;
  processOpen: boolean;
  onToggleProcess: () => void;
  onCopy: (reply: string) => void;
  onOpenLink: (href: string) => void;
}) {
  return (
    <View class="min-w-0 gap-4 pb-8">
      <Prompt text={props.message.prompt} />
      <TurnActivity trace={props.message.trace} reasoning={props.message.reasoning ?? undefined} tools={props.message.tools}
        metrics={props.message.metrics ?? undefined} interrupted={props.message.reply == null}
        open={props.processOpen} turn={props.index} onToggle={props.onToggleProcess} onOpenLink={props.onOpenLink} />
      <View class="min-w-0 gap-2">
        <If when={props.message.reply}>
          {(reply) => (
            <>
              <SelectableContent testID="assistant-reply-text" role="group" accessibilityLabel="助手回复"
                copyLabel="复制回复" copyText={reply()} onCopy={props.onCopy}>
                <TextView
                  markdown={reply()}
                  selectable
                  onLinkPress={({ url }) => props.onOpenLink(url)}
                  renderImage={({ alt }) => <Text class="text-muted-foreground">{alt || "图片"}</Text>}
                />
              </SelectableContent>
              <View class="self-start flex-row flex-wrap items-center gap-1.5">
                <IconButton icon={Copy} variant="ghost" size="sm" accessibilityLabel="复制回复" tooltip="复制回复" onPress={() => props.onCopy(reply())} />
                <If when={props.message.usage}>{(usage) => <TurnUsageDetails usage={usage()} />}</If>
                <If when={props.message.completedAtMs}>
                  {(time) => (
                    <Text testID="turn-completed-at" class="text-xs text-muted-foreground" tooltip={new Date(time()).toLocaleString()}>
                      {formatCompletedTime(time())}
                    </Text>
                  )}
                </If>
              </View>
            </>
          )}
        </If>
      </View>
    </View>
  );
}
