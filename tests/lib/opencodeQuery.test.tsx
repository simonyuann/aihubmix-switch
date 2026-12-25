import type { PropsWithChildren } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { omoApi, omoSlimApi } from "@/lib/api/omo";
import { providersApi } from "@/lib/api/providers";
import { invalidateAdditiveProviderCaches } from "@/lib/query/additiveLiveState";
import {
  useAddProviderMutation,
  useDeleteProviderMutation,
  useSwitchProviderMutation,
} from "@/lib/query/mutations";
import { useDisableCurrentOmo, useDisableCurrentOmoSlim } from "@/lib/query/omo";
import { createTestQueryClient } from "../utils/testQueryClient";

// Keep literal tuples here to catch accidental changes to the public keys.
const list = ["providers", "opencode"];
const live = ["opencodeLiveProviderIds"];
const current = ["omo", "current-provider-id"];
const slimCurrent = ["omo-slim", "current-provider-id"];

function setup() {
  const client = createTestQueryClient();
  const invalidate = vi.spyOn(client, "invalidateQueries");
  const wrapper = ({ children }: PropsWithChildren) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  const keys = () => invalidate.mock.calls.map(([filters]) => filters?.queryKey);
  return { client, wrapper, keys };
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("OpenCode invalidation scopes", () => {
  it.each(["add", "delete"] as const)(
    "%s refreshes the list and each OMO selection and count in order",
    async (action) => {
      vi.spyOn(providersApi, "add").mockResolvedValue(true);
      vi.spyOn(providersApi, "delete").mockResolvedValue(true);
      vi.spyOn(providersApi, "updateTrayMenu").mockResolvedValue(true);
      const { wrapper, keys } = setup();
      const { result } = renderHook(
        () => ({
          add: useAddProviderMutation("opencode"),
          remove: useDeleteProviderMutation("opencode"),
        }),
        { wrapper },
      );
      await act(async () => {
        if (action === "add") {
          await result.current.add.mutateAsync({
            providerKey: "sample",
            name: "Sample",
            settingsConfig: {},
          });
        } else {
          await result.current.remove.mutateAsync("sample");
        }
      });
      expect(keys()).toEqual([
        list,
        current,
        ["omo", "provider-count"],
        slimCurrent,
        ["omo-slim", "provider-count"],
      ]);
    },
  );

  it("switch refreshes runtime models but leaves the default model alone", async () => {
    vi.spyOn(providersApi, "switch").mockResolvedValue({ warnings: [] });
    vi.spyOn(providersApi, "updateTrayMenu").mockResolvedValue(true);
    const { wrapper, keys } = setup();
    const { result } = renderHook(() => useSwitchProviderMutation("opencode"), {
      wrapper,
    });
    await act(async () => {
      await result.current.mutateAsync("sample");
    });
    expect(keys()).toEqual([
      list,
      live,
      ["opencode", "runtime-models"],
      current,
      slimCurrent,
    ]);
  });

  it("live refresh includes the default model without rediscovering models", async () => {
    const { client, keys } = setup();
    await invalidateAdditiveProviderCaches(client, "opencode", "live");
    expect(keys()).toEqual([
      live,
      ["opencodeDefaultModel"],
      current,
      slimCurrent,
    ]);
  });

  it.each([
    { variant: "omo", useDisable: useDisableCurrentOmo, key: current },
    { variant: "omo-slim", useDisable: useDisableCurrentOmoSlim, key: slimCurrent },
  ])(
    "disabling $variant refreshes only its own selection",
    async ({ useDisable, key }) => {
      vi.spyOn(omoApi, "disableCurrentOmo").mockResolvedValue(undefined);
      vi.spyOn(omoSlimApi, "disableCurrent").mockResolvedValue(undefined);
      const { wrapper, keys } = setup();
      const { result } = renderHook(() => useDisable(), { wrapper });
      await act(async () => {
        await result.current.mutateAsync();
      });
      expect(keys()).toEqual([["providers"], key]);
    },
  );
});
