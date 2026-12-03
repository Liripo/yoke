import { signal, Text, View } from "nsh";
import type { Conversation } from "yoke/native";

import { TurnUsageDetails } from "./UsageSettings";
import { colors } from "./shadcn/theme";
import { Button } from "./shadcn/ui/button";
import { ChevronDown, ChevronRight, CircleCheck, CircleX, Clock, Icon } from "./shadcn/ui/lib/icons";
import { TextView } from "./shadcn/ui/text-view";
import { desktopColors } from "./theme";

export type Message = Awaited<ReturnType<Conversation["openSession"]>>["messages"][number];
export type ToolActivity = Message["tools"][number];

export function Prompt(props: { text: string }) {
  return (
    <View selectable class="self-end max-w-[92%] rounded-xl px-4 py-2.5" style={{ backgroundColor: desktopColors.selected }} accessibilityLabel="用户消息">
      <Text class="text-base leading-6 text-foreground">{props.text}</Text>
    </View>
  );
}

function ToolRow(props: { tool: ToolActivity; interrupted?: boolean }) {
  const status = () => props.tool.success == null ? (props.interrupted ? "已中断" : "调用中") : props.tool.success ? "已完成" : "失败";
  const icon = () => props.tool.success == null ? Clock : props.tool.success ? CircleCheck : CircleX;
  const tone = () => props.tool.success === false ? "destructive" : "muted-foreground";

  return (
    <View
      selectable
      class="min-w-0 flex-row items-start gap-2 py-1"
      accessibilityLabel={`${props.tool.name}，${status()}`}
    >
      <View class="shrink-0 pt-0.5">
        <Icon icon={icon()} size={15} tint={tone()} />
      </View>
      <View class="min-w-0 flex-1">
        <Text class="text-sm font-medium text-foreground">{props.tool.name}</Text>
        <If when={props.tool.target}>
          <Text class="text-sm leading-5 text-muted-foreground">{props.tool.target}</Text>
        </If>
      </View>
      <Text class="shrink-0 text-xs" style={{ color: props.tool.success === false ? colors.destructive : colors.mutedForeground }}>
        {status()}
      </Text>
    </View>
  );
}

export function TurnActivity(props: { reasoning: string; tools: ToolActivity[]; live?: boolean; interrupted?: boolean }) {
  const expanded = signal(false);
  return (
    <If when={!!props.reasoning || props.tools.length > 0}>
      <View class="gap-2">
        <If when={!props.live}>
          <Button
            variant="ghost"
            size="default"
            icon={expanded() ? ChevronDown : ChevronRight}
            accessibilityState={{ expanded: expanded() }}
            style={{ alignSelf: "flex-start", paddingHorizontal: 8, backgroundColor: desktopColors.paper, borderColor: desktopColors.rule, borderWidth: 1 }}
            onPress={() => expanded.update((open) => !open)}
          >
            {!expanded() && props.tools.length > 0 ? `执行过程 · ${props.tools.length} 次调用` : "执行过程"}
          </Button>
        </If>
        <If when={props.live || expanded()}>
          <View class="gap-3 border-l pl-3" style={{ borderColor: colors.line }}>
            <If when={props.reasoning}>
              <View class="gap-1">
                <Text class="text-sm font-medium text-muted-foreground">思考</Text>
                <Text class="text-sm leading-6 text-muted-foreground" style={{ userSelect: "text" }}>{props.reasoning}</Text>
              </View>
            </If>
            <If when={props.tools.length > 0}>
              <View class="gap-1">
                <Each of={props.tools} key={(tool) => tool.index}>
                  {(tool) => <ToolRow tool={tool()} interrupted={props.interrupted} />}
                </Each>
              </View>
            </If>
          </View>
        </If>
      </View>
    </If>
  );
}

export function ChatTurn(props: { message: Message }) {
  return (
    <View class="min-w-0 gap-4 pb-8">
      <Prompt text={props.message.prompt} />
      <TurnActivity reasoning={props.message.reasoning ?? ""} tools={props.message.tools} interrupted={props.message.reply == null} />
      <View class="min-w-0 gap-2">
        <If when={props.message.reply} else={<Text class="text-sm text-muted-foreground">已中断</Text>}>
          {(reply) => (
            <>
              <Text class="text-sm font-semibold" style={{ color: desktopColors.brand }}>Yoke</Text>
              <TextView
                markdown={reply()}
                selectable
                renderImage={({ alt }) => <Text class="text-muted-foreground">{alt || "图片"}</Text>}
              />
            </>
          )}
        </If>
        <If when={props.message.usage}>
          {(usage) => <TurnUsageDetails usage={usage()} />}
        </If>
      </View>
    </View>
  );
}
