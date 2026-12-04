import { effect, List, signal, Text, View, type ListRef } from "nsh";
import { HoverCard } from "nsh/base";

import { TextView } from "./shadcn/ui/text-view";
import { desktopColors } from "./theme";

const markHeight = 17;

export type TurnMarker = { index: number; prompt: string; reply: string };

export function turnPreview(text: string, limit: number) {
  const preview = text.slice(0, limit * 2).replace(/\s+/g, " ").trim();
  return preview.length > limit || text.length > limit * 2 ? `${preview.slice(0, limit).trimEnd()}…` : preview;
}

export function TurnNavigator(props: {
  turns: TurnMarker[];
  active: number;
  height: number;
  onJump: (index: number) => void;
}) {
  const preview = signal<number | undefined>(undefined);
  const interacting = signal(false);
  const visible = signal<number[]>([]);
  let marks: ListRef | undefined;

  effect(() => {
    const active = props.active;
    const drawn = visible();
    if (!interacting() && drawn.length && !drawn.includes(active)) {
      marks?.scrollToIndex({ index: active, viewPosition: 0.5, animated: false });
    }
  });

  return (
    <View class="absolute inset-y-0 right-1 justify-center"
      style={{ pointerEvents: "box-none", zIndex: 1 }}>
      <List
        ref={(node) => { marks = node; }}
        testID="turn-navigator"
        accessibilityLabel="会话轮次导航"
        style={{ width: 26, height: Math.min(props.turns.length * markHeight, 340, props.height - 16) }}
        each={props.turns}
        keyExtractor={(turn) => String(turn.index)}
        estimatedItemSize={markHeight}
        initialScrollIndex={props.active}
        scrollbar={false}
        onMouseEnter={() => interacting.set(true)}
        onMouseLeave={() => interacting.set(false)}
        onViewableItemsChange={({ viewableItems }) => visible.set(viewableItems.map(({ index }) => index))}
      >
        {(turn) => (
          <HoverCard
            open={preview() === turn().index}
            openDelay={160}
            closeDelay={60}
            placement="left"
            align="center"
            offset={6}
            margin={10}
            popupClass="rounded-lg border p-3"
            popupStyle={{ width: 256, backgroundColor: desktopColors.paper, borderColor: desktopColors.rule }}
            onOpenChange={({ open }) => {
              if (open) preview.set(turn().index);
              else if (preview() === turn().index) preview.set(undefined);
            }}
            trigger={
              <View
                testID={`turn-mark-${turn().index}`}
                role="button"
                focusable
                accessibilityLabel={`跳到第 ${turn().index + 1} 轮`}
                accessibilityHint={turn().prompt}
                accessibilityState={{ selected: props.active === turn().index }}
                class="items-end justify-center rounded-sm pr-0.5"
                style={{ width: 26, height: markHeight, cursor: "pointer" }}
                focusVisibleStyle={{ outlineColor: desktopColors.focus, outlineWidth: 1, outlineOffset: -1 }}
                onFocus={() => preview.set(turn().index)}
                onBlur={() => { if (preview() === turn().index) preview.set(undefined); }}
                onPress={() => { preview.set(undefined); props.onJump(turn().index); }}
              >
                <View accessibilityElementsHidden class="rounded-full" style={{
                  height: 2,
                  width: props.active === turn().index ? 19 : preview() === turn().index ? 15 : 11,
                  backgroundColor: props.active === turn().index ? desktopColors.ink : desktopColors.quiet,
                  opacity: props.active === turn().index || preview() === turn().index ? 1 : 0.75,
                }} />
              </View>
            }
          >
            <View testID="turn-nav-preview" class="gap-1">
              <Text class="line-clamp-1 text-sm font-medium text-foreground">{turn().prompt || `第 ${turn().index + 1} 轮`}</Text>
              <Text class="line-clamp-3 text-xs leading-5 text-muted-foreground">
                {turnPreview(TextView.plainText(TextView.parse(turn().reply)), 150)}
              </Text>
            </View>
          </HoverCard>
        )}
      </List>
    </View>
  );
}
