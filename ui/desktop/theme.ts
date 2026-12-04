import { colorScheme } from "nsh";
import { defineTheme } from "./shadcn/theme";
import shadcn from "./shadcn/theme/themes/shadcn";

export type DesktopAppearance = "light" | "dark" | "system";

const light = {
  sidebar: "#F5F6F8",
  workspace: "#FFFFFF",
  paper: "#FFFFFF",
  rule: "#E5E7EB",
  ink: "#232830",
  quiet: "#626A77",
  brand: "#335C94",
  selected: "#E8EEF7",
  focus: "#A7B7CD",
  activity: ["#EAEFF4", "#BFD8EB", "#8AB8D9", "#4E8FBA", "#25618D"],
  contextSystem: "#9299A5",
  contextTools: "#8065BB",
  contextMessages: "#387CBB",
  effortStart: "#82AFF5",
  effortEnd: "#3779E2",
};

const dark = {
  sidebar: "#1B1D22",
  workspace: "#16181C",
  paper: "#202229",
  rule: "#32363F",
  ink: "#ECEEF1",
  quiet: "#ABB3C0",
  brand: "#A9C4F0",
  selected: "#29364A",
  focus: "#7187A8",
  activity: ["#303744", "#2D516C", "#34749A", "#4A98BC", "#81C4DF"],
  contextSystem: "#9BA3B3",
  contextTools: "#B196E6",
  contextMessages: "#72AFE8",
  effortStart: "#A0C5FF",
  effortEnd: "#5692EF",
};

const palette = () => colorScheme() === "dark" ? dark : light;

export const desktopColors = {
  get sidebar() { return palette().sidebar; },
  get workspace() { return palette().workspace; },
  get paper() { return palette().paper; },
  get rule() { return palette().rule; },
  get ink() { return palette().ink; },
  get quiet() { return palette().quiet; },
  get brand() { return palette().brand; },
  get selected() { return palette().selected; },
  get focus() { return palette().focus; },
  get activity() { return palette().activity; },
  get contextSystem() { return palette().contextSystem; },
  get contextTools() { return palette().contextTools; },
  get contextMessages() { return palette().contextMessages; },
  get effortStart() { return palette().effortStart; },
  get effortEnd() { return palette().effortEnd; },
};

export const desktopTheme = defineTheme({
  id: "yoke-desktop",
  label: "Yoke",
  extends: shadcn.spec,
  tokens: {
    light: { brand: light.brand, line: light.rule },
    dark: { brand: dark.brand, line: dark.rule },
  },
});
