export type SettingsSection =
  | "general"
  | "company"
  | "tools"
  | "notifications"
  | "devices";

export interface SettingsSectionMeta {
  id: SettingsSection;
  path: string;
  label: string;
  description: string;
  scope: "app" | "company" | "install";
}

export const SETTINGS_PATHS = {
  root: "/settings",
  general: "/settings/general",
  company: "/settings/company",
  tools: "/settings/tools",
  notifications: "/settings/notifications",
  devices: "/settings/devices",
} as const;

export const VOICE_SETTINGS_PATH = `${SETTINGS_PATHS.tools}#voice`;
export const COMPOSIO_SETTINGS_PATH = `${SETTINGS_PATHS.tools}#composio`;
export const CONNECTORS_SETTINGS_PATH = `${SETTINGS_PATHS.company}#connectors`;
export const NOTIFICATIONS_SETTINGS_PATH = SETTINGS_PATHS.notifications;
export const CHAT_BRIDGE_SETTINGS_PATH = `${SETTINGS_PATHS.notifications}#chat-bridge`;
export const REMOTE_ACCESS_SETTINGS_PATH = `${SETTINGS_PATHS.devices}#remote-access`;
export const OTHER_COMPUTERS_SETTINGS_PATH = `${SETTINGS_PATHS.devices}#other-computers`;

export const SETTINGS_SECTIONS: readonly SettingsSectionMeta[] = [
  {
    id: "general",
    path: SETTINGS_PATHS.general,
    label: "General",
    description: "Theme, updates and account preferences.",
    scope: "app",
  },
  {
    id: "company",
    path: SETTINGS_PATHS.company,
    label: "Company",
    description: "Policies, approvals, sandboxes, fallbacks and bundles.",
    scope: "company",
  },
  {
    id: "tools",
    path: SETTINGS_PATHS.tools,
    label: "Tools & integrations",
    description: "Agent tools, voice, OpenRouter and Composio.",
    scope: "install",
  },
  {
    id: "notifications",
    path: SETTINGS_PATHS.notifications,
    label: "Notifications & bridge",
    description: "Push alerts on this device and the chat bridge.",
    scope: "install",
  },
  {
    id: "devices",
    path: SETTINGS_PATHS.devices,
    label: "Devices & remote",
    description: "Connection state, this device, Connect and paired devices.",
    scope: "install",
  },
];

const SECTION_SET = new Set<string>(SETTINGS_SECTIONS.map((s) => s.id));

/** Maps every card anchor hash (without `#`) to the section that owns it. */
export const SETTINGS_HASH_SECTIONS: Readonly<Record<string, SettingsSection>> = {
  appearance: "general",
  updates: "general",
  "news-by-email": "general",
  instructions: "company",
  hiring: "company",
  "company-skills": "company",
  "subagent-control": "company",
  "outside-tools": "company",
  connectors: "company",
  worktrees: "company",
  "fallback-models": "company",
  "company-bundle": "company",
  "agent-tools": "tools",
  openrouter: "tools",
  composio: "tools",
  voice: "tools",
  notifications: "notifications",
  "chat-bridge": "notifications",
  connection: "devices",
  "this-device": "devices",
  "pair-device": "devices",
  "remote-access": "devices",
  "other-computers": "devices",
  "paired-devices": "devices",
};

export function parseSettingsSection(value: string | undefined): SettingsSection | null {
  if (!value) return null;
  return SECTION_SET.has(value) ? (value as SettingsSection) : null;
}

export function sectionForSettingsHash(hash: string | undefined): SettingsSection | null {
  if (!hash) return null;
  const key = hash.startsWith("#") ? hash.slice(1) : hash;
  return SETTINGS_HASH_SECTIONS[key] ?? null;
}

export function settingsSectionMeta(id: SettingsSection): SettingsSectionMeta {
  return SETTINGS_SECTIONS.find((s) => s.id === id) ?? SETTINGS_SECTIONS[0]!;
}
