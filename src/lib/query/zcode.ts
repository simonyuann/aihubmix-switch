import { providersApi } from "@/lib/api/providers";

export const zcodeKeys = {
  all: ["zcode"] as const,
  liveProviderIds: ["zcode", "liveProviderIds"] as const,
};

export const zcodeLiveProviderIdsQuery = {
  queryKey: zcodeKeys.liveProviderIds,
  queryFn: () => providersApi.getZCodeLiveProviderIds(),
};
