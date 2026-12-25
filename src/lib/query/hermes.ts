import { providersApi } from "@/lib/api/providers";
import type { HermesMemoryKind } from "@/types";

export const hermesKeys = {
  all: ["hermes"] as const,
  liveProviderIds: ["hermes", "liveProviderIds"] as const,
  modelConfig: ["hermes", "modelConfig"] as const,
  memory: (kind: HermesMemoryKind) => ["hermes", "memory", kind] as const,
  memoryLimits: ["hermes", "memoryLimits"] as const,
  configDir: ["hermes", "configDir"] as const,
};

export const hermesLiveProviderIdsQuery = {
  queryKey: hermesKeys.liveProviderIds,
  queryFn: () => providersApi.getHermesLiveProviderIds(),
};
