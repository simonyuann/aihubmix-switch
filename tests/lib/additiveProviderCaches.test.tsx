import type { PropsWithChildren } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { providersApi } from "@/lib/api/providers";
import { qoderApi } from "@/lib/api/qoder";
import { settingsApi } from "@/lib/api/settings";
import { invalidateAdditiveProviderCaches } from "@/lib/query/additiveLiveState";
import {
  useSwitchProviderMutation,
  useUpdateProviderMutation,
} from "@/lib/query/mutations";
import { useQoderOfficialCards } from "@/lib/query/qoder";
import type { Settings } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";

function setup() {
  const client = createTestQueryClient();
  const wrapper = ({ children }: PropsWithChildren) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return { client, wrapper };
}

afterEach(() => {
  vi.restoreAllMocks();
});

it.each([
  { app: "openclaw", live: ["liveProviderIds", "defaultModel", "health"] },
  { app: "hermes", live: ["liveProviderIds", "modelConfig"] },
  { app: "zcode", live: ["liveProviderIds"] },
] as const)(
  "keeps $app live, switch and edit scopes separate",
  async ({ app, live }) => {
    const { client, wrapper } = setup();
    const invalidate = vi.spyOn(client, "invalidateQueries");
    const keys = () =>
      invalidate.mock.calls.map(([filters]) => filters?.queryKey);
    const liveKeys = live.map((field) => [app, field]);
    await invalidateAdditiveProviderCaches(client, app, "live");
    expect(keys()).toEqual(liveKeys);

    vi.spyOn(providersApi, "switch").mockResolvedValue({ warnings: [] });
    vi.spyOn(providersApi, "update").mockResolvedValue(true);
    vi.spyOn(providersApi, "updateTrayMenu").mockResolvedValue(true);
    const { result } = renderHook(
      () => ({
        select: useSwitchProviderMutation(app),
        edit: useUpdateProviderMutation(app),
      }),
      { wrapper },
    );
    invalidate.mockClear();
    await act(async () => {
      await result.current.select.mutateAsync("sample");
    });
    expect(keys()).toEqual([["providers", app], ...liveKeys]);

    invalidate.mockClear();
    await act(async () => {
      await result.current.edit.mutateAsync({
        provider: { id: "sample", name: "Sample", settingsConfig: {} },
      });
    });
    expect(keys()).toEqual([
      ["providers", app],
      ["usage", "sample", app],
      ...(app === "openclaw" ? [[app, "health"]] : liveKeys),
    ]);
  },
);

it("waits for Qoder settings and caches each edition separately", async () => {
  const { client, wrapper } = setup();
  let finish!: (settings: Settings) => void;
  const pending = new Promise<Settings>((resolve) => {
    finish = resolve;
  });
  vi.spyOn(settingsApi, "get").mockReturnValue(pending);
  const cn = { installed: true, loggedIn: true, currentAccountId: "cn-user" };
  const global = { ...cn, currentAccountId: "global-user" };
  const read = vi
    .spyOn(qoderApi, "getAuthStatus")
    .mockResolvedValueOnce(cn)
    .mockResolvedValueOnce(global);
  const { result } = renderHook(() => useQoderOfficialCards(true), { wrapper });
  expect(read).not.toHaveBeenCalled();
  finish({ qoderEdition: "cn" } as Settings);
  await waitFor(() =>
    expect(result.current.state.currentAccountId).toBe("cn-user"),
  );
  act(() => {
    client.setQueryData(["settings"], { qoderEdition: "global" });
  });
  await waitFor(() =>
    expect(result.current.state.currentAccountId).toBe("global-user"),
  );
  expect(client.getQueryData(["qoder", "auth", "cn"])).toEqual(cn);
  expect(client.getQueryData(["qoder", "auth", "global"])).toEqual(global);
});
