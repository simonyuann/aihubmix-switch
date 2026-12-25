import { providersApi } from "@/lib/api/providers";

export const openclawKeys = {
  all: ["openclaw"] as const,
  liveProviderIds: ["openclaw", "liveProviderIds"] as const,
  defaultModel: ["openclaw", "defaultModel"] as const,
  env: ["openclaw", "env"] as const,
  tools: ["openclaw", "tools"] as const,
  agentsDefaults: ["openclaw", "agentsDefaults"] as const,
  health: ["openclaw", "health"] as const,
};

export const openclawLiveProviderIdsQuery = {
  queryKey: openclawKeys.liveProviderIds,
  queryFn: () => providersApi.getOpenClawLiveProviderIds(),
};
