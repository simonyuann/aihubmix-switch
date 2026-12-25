import type { QueryClient } from "@tanstack/react-query";
import type { DeleteSessionOptions } from "@/lib/api/sessions";
import type { ContentRef, SessionMeta } from "@/types";

/** 键顺序无关的序列化：ContentRef / ImageRef 做 query key、缓存 key 用 */
export const stableKey = (value: unknown): string => {
  if (Array.isArray(value)) return `[${value.map(stableKey).join(",")}]`;
  if (value && typeof value === "object") {
    const entries = Object.entries(value as Record<string, unknown>)
      .filter(([, item]) => item !== undefined)
      .sort(([a], [b]) => (a < b ? -1 : 1))
      .map(([key, item]) => `${JSON.stringify(key)}:${stableKey(item)}`);
    return `{${entries.join(",")}}`;
  }
  return JSON.stringify(value);
};

// Paths and IDs can themselves contain colons. This key is local to selection
// and cache reconciliation. Native commands still take the original fields.
export const getSessionKey = (session: SessionMeta) =>
  JSON.stringify([session.providerId, session.sessionId, session.sourcePath]);

const blockPrefix = (providerId?: string, sourcePath?: string) =>
  ["sessionBlockContent", providerId, sourcePath] as const;

export const sessionKeys = {
  list: ["sessions"] as const,
  messages: (providerId?: string, sourcePath?: string) =>
    ["sessionMessages", providerId, sourcePath] as const,
  transcript: (providerId?: string, sourcePath?: string) =>
    ["sessionTranscript", providerId, sourcePath] as const,
  blockContent: (providerId?: string, sourcePath?: string, ref?: ContentRef) =>
    [
      ...blockPrefix(providerId, sourcePath),
      ref ? stableKey(ref) : null,
    ] as const,
};

/** Apply only confirmed deletions and return the removed metadata for notifications. */
export async function reconcileDeletedSessions(
  client: QueryClient,
  deleted: readonly DeleteSessionOptions[],
) {
  const removed: SessionMeta[] = [];
  if (deleted.length) {
    const keys = new Set(deleted.map(getSessionKey));
    client.setQueryData<SessionMeta[]>(sessionKeys.list, (current) =>
      (current ?? []).filter((session) => {
        if (!keys.has(getSessionKey(session))) return true;
        removed.push(session);
        return false;
      }),
    );
    for (const { providerId, sourcePath } of deleted) {
      client.removeQueries({
        queryKey: sessionKeys.messages(providerId, sourcePath),
      });
      client.removeQueries({
        queryKey: sessionKeys.transcript(providerId, sourcePath),
      });
      // All full-text pages use infinite staleTime, including ref-specific variants.
      client.removeQueries({ queryKey: blockPrefix(providerId, sourcePath) });
    }
  }
  await client.invalidateQueries({ queryKey: sessionKeys.list });
  return removed;
}
