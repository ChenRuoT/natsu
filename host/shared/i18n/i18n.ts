import { en, zhCN, type MessageKey } from "./messages";

export type { MessageKey };
export type MessageParams = Record<string, string | number>;
export type TFunction = (key: MessageKey, params?: MessageParams) => string;

/** The host has no language setting; it follows the machine's. */
const catalog = (): Record<MessageKey, string> =>
  navigator.language.toLowerCase().startsWith("zh") ? zhCN : en;

export function t(key: MessageKey, params?: MessageParams): string {
  const template = catalog()[key];
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (match, name: string) =>
    name in params ? String(params[name]) : match,
  );
}
