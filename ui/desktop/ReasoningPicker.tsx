import { createAnimatedValue, effect, reduceMotion, signal, Text, View, type ViewRef } from "nsh";
import { Slider } from "nsh/base";

import { alpha, animate, colors, follow, motion } from "./shadcn/theme";
import { Button, IconButton } from "./shadcn/ui/button";
import { RotateCcw } from "./shadcn/ui/lib/icons";
import { desktopColors } from "./theme";

type Props = {
  caption: string;
  levels: readonly string[];
  index: number;
  overridden: boolean;
  onSelect: (index: number) => void;
  onReset: () => void;
};

export function ReasoningPicker(props: Props) {
  const reveal = createAnimatedValue(1);
  let lastCaption = props.caption;
  effect(() => {
    if (props.caption === lastCaption) return;
    lastCaption = props.caption;
    if (!reduceMotion()) reveal.set(0);
    void animate(reveal, 1, motion.fast);
  });
  return (
    <View class="gap-1 border-t border-border px-2 pb-1 pt-1.5">
      <View class="min-h-6 flex-row items-center gap-2">
        <Text class="text-xs text-muted-foreground">Reasoning effort</Text>
        <View class="h-5 min-w-0 flex-1 justify-center overflow-hidden">
          <Text class="truncate text-sm font-medium text-foreground" style={{
            opacity: reveal, transform: [{ translateY: reveal.interpolate({ inputRange: [0, 1], outputRange: [6, 0] }) }],
          }}>{props.caption}</Text>
        </View>
        <If when={props.overridden}>
          <IconButton testID="reasoning-reset" icon={RotateCcw} size="xs" accessibilityLabel="恢复默认"
            tooltip="恢复默认" onPress={props.onReset} />
        </If>
      </View>
      <If when={props.levels.length > 1}>
        <EffortTrack levels={props.levels} index={props.index} caption={props.caption} onSelect={props.onSelect} />
      </If>
      <If when={props.levels.length === 1 && props.index < 0}>
        <Button variant="ghost" size="sm" onPress={() => props.onSelect(0)}>{props.levels[0]}</Button>
      </If>
    </View>
  );
}

function EffortTrack(props: Pick<Props, "levels" | "index" | "caption" | "onSelect">) {
  const diameter = 28;
  const width = signal(0);
  const hover = signal(-1);
  const travel = () => Math.max(0, width() - diameter);
  const position = follow(() => Math.max(0, props.index) / (props.levels.length - 1), motion.fast);
  let keyboardTarget: ViewRef | undefined;
  const select = (index: number) => props.onSelect(Math.max(0, Math.min(props.levels.length - 1, index)));
  return (
    <View class="relative h-8 justify-center" ref={(node) => { keyboardTarget = node; }} focusable
      onLayout={({ bounds }) => width.set(bounds.size.width)}
      captureKeys={["left", "right", "home", "end"]}
      onKeyDown={({ key, defaultPrevented }) => {
        if (!defaultPrevented) return;
        if (key === "ArrowLeft") select(props.index - 1);
        if (key === "ArrowRight") select(props.index + 1);
        if (key === "Home") select(0);
        if (key === "End") select(props.levels.length - 1);
      }}
      focusVisibleStyle={{ outlineWidth: 2, outlineColor: colors.ring, borderRadius: 16 }}
      onMouseMove={({ position: mouse }) => {
        const step = travel() / (props.levels.length - 1);
        if (!step) return;
        const x = mouse.x - diameter / 2;
        const i = Math.round(x / step);
        hover.set(Math.abs(x - i * step) <= 10 ? i : -1);
      }}
      onMouseLeave={() => hover.set(-1)}>
      <View accessibilityElementsHidden class="absolute inset-x-0 h-6 overflow-hidden rounded-full"
        style={{ top: 4, pointerEvents: "none", backgroundColor: alpha(colors.foreground, 0.09) }}>
        <View class="absolute h-full" style={{ width: width(), left: diameter / 2 - width(),
          opacity: props.index < 0 ? 0 : 1, transform: [{ translateX: position.mul(travel()) }],
          backgroundColor: desktopColors.effortEnd,
          backgroundImage: `linear-gradient(90deg, ${desktopColors.effortStart} 0%, ${desktopColors.effortEnd} 100%)`,
        }} />
        <View class="absolute inset-0 flex-row items-center justify-between" style={{ paddingHorizontal: diameter / 2 - 2 }}>
          <Each of={props.levels} key={(level) => level}>
            {(level, i) => (
              <View testID={`reasoning-${level()}`} class="size-1 rounded-full"
                style={{ backgroundColor: i() <= props.index ? "#FFFFFF80" : alpha(colors.foreground, 0.3),
                  transform: [{ scale: hover() === i() ? 1.7 : 1 }], ...motion.transition("transform", "fast") }} />
            )}
          </Each>
        </View>
      </View>
      <View accessibilityElementsHidden class="absolute left-0 rounded-full" style={{
        pointerEvents: "none", top: 2, width: diameter, height: diameter,
        opacity: props.index >= 0 && width() > 0 ? 1 : 0, backgroundColor: "#FFFFFF",
        boxShadow: "0 0 0 1px #00000010, 0 1px 3px #00000026", transform: [{ translateX: position.mul(travel()) }],
      }} />
      <Slider testID="reasoning-depth" accessibilityLabel={`Reasoning effort · ${props.caption}`}
        value={Math.max(0, props.index)} min={0} max={props.levels.length - 1} step={1}
        trackClass="h-8 cursor-pointer justify-center" trackStyle={{ paddingHorizontal: diameter / 2 }}
        indicatorClass="h-6" indicatorStyle={{ backgroundColor: "transparent" }} rangeStyle={{ backgroundColor: "transparent" }}
        thumbClass="size-7 rounded-full focus-visible:outline-2 focus-visible:outline-ring" thumbStyle={{ backgroundColor: "transparent" }}
        onChange={({ value }) => { if (typeof value === "number") select(value); }}
        onChangeEnd={({ value }) => {
          if (typeof value === "number") select(value);
          keyboardTarget?.focus();
        }}
      />
    </View>
  );
}
