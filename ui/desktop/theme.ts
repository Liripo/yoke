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
