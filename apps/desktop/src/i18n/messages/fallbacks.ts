import { en, type MessageKey } from "./en";

/**
 * Fill untranslated keys with the English source text.
 *
 * The runtime already falls back per key; doing it at build time keeps every
 * locale typed as a complete map without duplicating English strings in six
 * files. Translations spread in later override the fallback.
 */
export function withEnglishFallback(
  messages: Partial<Record<MessageKey, string>>,
): Record<MessageKey, string> {
  return { ...en, ...messages };
}
