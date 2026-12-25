import type { QueryClient } from "@tanstack/react-query";
import { providersApi } from "@/lib/api/providers";

const omoVariants = ["omo", "omo-slim"] as const;
type OmoVariant = (typeof omoVariants)[number];

export const opencodeKeys = {
  liveProviderIds: ["opencodeLiveProviderIds"] as const,
  defaultModel: ["opencodeDefaultModel"] as const,
  runtimeModels: ["opencode", "runtime-models"] as const,
  currentProviderId: (variant: OmoVariant) =>
    [variant, "current-provider-id"] as const,
  providerCount: (variant: OmoVariant) => [variant, "provider-count"] as const,
};

export const opencodeLiveProviderIdsQuery = {
  queryKey: opencodeKeys.liveProviderIds,
  queryFn: () => providersApi.getOpenCodeLiveProviderIds(),
};

// Adding or deleting a saved provider changes the OMO lists. Switching also
// changes the models available to the editor. Tray and file refreshes read
// the default model instead, without starting a runtime discovery.
const selections = omoVariants.map(opencodeKeys.currentProviderId);
const refreshKeys = {
  addOrDelete: omoVariants.flatMap((variant) => [
    opencodeKeys.currentProviderId(variant),
    opencodeKeys.providerCount(variant),
  ]),
  switch: [
    opencodeKeys.liveProviderIds,
    opencodeKeys.runtimeModels,
    ...selections,
  ],
  live: [opencodeKeys.liveProviderIds, opencodeKeys.defaultModel, ...selections],
};

export async function invalidateOpenCodeProviderCaches(
  client: QueryClient,
  change: keyof typeof refreshKeys,
) {
  if (change === "live") {
    await Promise.all(
      refreshKeys.live.map((queryKey) =>
        client.invalidateQueries({ queryKey }),
      ),
    );
    return;
  }
  for (const queryKey of refreshKeys[change]) {
    await client.invalidateQueries({ queryKey });
  }
}
