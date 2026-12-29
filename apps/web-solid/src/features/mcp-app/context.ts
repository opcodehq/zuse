// What a view is told about the app around it: the standard's host context, with Zuse's look under its CSS names.
const VARIABLES: Record<string, string> = {
  "--color-background-primary": "--bg",
  "--color-background-secondary": "--card",
  "--color-background-tertiary": "--raised",
  "--color-background-inverse": "--solid",
  "--color-background-ghost": "transparent",
  "--color-background-info": "--accent-wash",
  "--color-background-disabled": "--raised",
  "--color-text-primary": "--text",
  "--color-text-secondary": "--text-muted",
  "--color-text-tertiary": "--text-faint",
  "--color-text-inverse": "--on-solid",
  "--color-text-ghost": "--text-faint",
  "--color-text-info": "--text-strong",
  "--color-text-danger": "--danger",
  "--color-text-success": "--success",
  "--color-text-warning": "--warning",
  "--color-text-disabled": "--text-faint",
  "--color-border-primary": "--border-strong",
  "--color-border-secondary": "--border",
  "--color-border-tertiary": "--border",
  "--color-border-inverse": "--solid",
  "--color-border-ghost": "transparent",
  "--color-border-info": "--accent",
  "--color-border-danger": "--danger",
  "--color-border-success": "--success",
  "--color-border-warning": "--warning",
  "--color-border-disabled": "--border",
  "--color-ring-primary": "--accent",
  "--color-ring-secondary": "--border-strong",
  "--color-ring-inverse": "--solid",
  "--color-ring-info": "--accent",
  "--color-ring-danger": "--danger",
  "--color-ring-success": "--success",
  "--color-ring-warning": "--warning",
  "--border-radius-xs": "4px",
  "--border-radius-sm": "--radius-sm",
  "--border-radius-md": "--radius",
  "--border-radius-lg": "--radius-lg",
  "--border-radius-xl": "--radius-xl",
  "--border-radius-full": "9999px",
  "--border-width-regular": "1px",
  "--font-weight-normal": "400",
  "--font-weight-medium": "500",
  "--font-weight-semibold": "600",
  "--font-weight-bold": "700",
  "--font-text-xs-size": "--text-xs",
  "--font-text-sm-size": "--text-sm",
  "--font-text-md-size": "--text-md",
  "--font-text-lg-size": "--text-lg",
  "--font-text-xs-line-height": "1.5",
  "--font-text-sm-line-height": "1.5",
  "--font-text-md-line-height": "1.5",
  "--font-text-lg-line-height": "1.5",
  "--font-heading-xs-size": "--text-sm",
  "--font-heading-sm-size": "--text-md",
  "--font-heading-md-size": "--text-lg",
  "--font-heading-lg-size": "--text-xl",
  "--font-heading-xl-size": "--text-2xl",
};
// The page can't load the app's fonts, so it gets ones the computer has.
const FONTS = { "--font-sans": "ui-sans-serif, system-ui, sans-serif", "--font-mono": "ui-monospace, monospace" };

export type DisplayMode = "inline" | "fullscreen";

/** `read` gives the current value of one of the app's own CSS tokens. */
export function hostContext(theme: "light" | "dark", displayMode: DisplayMode, read: (token: string) => string) {
  const variables: Record<string, string> = { ...FONTS };
  for (const [name, value] of Object.entries(VARIABLES)) {
    const resolved = value.startsWith("--") ? read(value).trim() : value;
    if (resolved) variables[name] = resolved;
  }
  const touch = matchMedia("(pointer: coarse)").matches;
  return {
    theme,
    displayMode,
    styles: { variables },
    locale: navigator.language,
    timeZone: Intl.DateTimeFormat().resolvedOptions().timeZone,
    platform: "web",
    deviceCapabilities: { touch, hover: matchMedia("(hover: hover)").matches },
  };
}
