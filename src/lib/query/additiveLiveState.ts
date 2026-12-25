import type { QueryClient } from "@tanstack/react-query";
import { appHas } from "@/config/appSpecs";
import type { AppId } from "@/lib/api/types";
import { hermesKeys } from "./hermes";
import { openclawKeys } from "./openclaw";
import { invalidateOpenCodeProviderCaches } from "./opencode";
import { invalidatePiProviderCaches } from "./pi";
import { zcodeKeys } from "./zcode";

const openclawLiveKeys = [
  openclawKeys.liveProviderIds,
  openclawKeys.defaultModel,
  openclawKeys.health,
];

// "live" covers tray changes, imports and removing a provider from a client
// file. Saved-provider mutations already refresh the list and handle Pi on
// settlement, including failures.
export async function invalidateAdditiveProviderCaches(
  queryClient: QueryClient,
  app: AppId,
  change: "addOrDelete" | "update" | "switch" | "live",
): Promise<void> {
  if (app === "opencode") {
    if (change !== "update") {
      await invalidateOpenCodeProviderCaches(queryClient, change);
    }
  } else if (app === "openclaw") {
    if (change === "switch") {
      for (const queryKey of openclawLiveKeys) {
        await queryClient.invalidateQueries({ queryKey });
      }
    } else if (change === "live") {
      await Promise.all(
        openclawLiveKeys.map((queryKey) =>
          queryClient.invalidateQueries({ queryKey }),
        ),
      );
    } else {
      await queryClient.invalidateQueries({ queryKey: openclawKeys.health });
    }
  } else if (app === "hermes") {
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: hermesKeys.liveProviderIds }),
      queryClient.invalidateQueries({ queryKey: hermesKeys.modelConfig }),
    ]);
  } else if (app === "zcode") {
    await queryClient.invalidateQueries({
      queryKey: zcodeKeys.liveProviderIds,
    });
  } else if (change === "live" && appHas(app, "piFamily")) {
    await invalidatePiProviderCaches(queryClient, app);
  } else if (change === "live" && appHas(app, "additive")) {
    await queryClient.invalidateQueries({ queryKey: ["providers", app] });
  }
}
