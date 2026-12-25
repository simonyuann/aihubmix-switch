import { invoke } from "@tauri-apps/api/core";
import { afterEach, describe, expect, expectTypeOf, it, vi } from "vitest";
import {
  dispatch,
  type DispatchArgs,
  type RechargeOrder,
} from "@/lib/api/aihubmix";
import type { AppId } from "@/lib/api/types";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
afterEach(() => {
  vi.mocked(invoke).mockReset();
  vi.restoreAllMocks();
});

describe("AIHub dispatch payloads", () => {
  it("limits only provider drafts to the applications supported by Rust", () => {
    type DraftApp = DispatchArgs<"provider">[1]["app"];
    expectTypeOf<DraftApp>().toEqualTypeOf<
      Exclude<AppId, "copilot" | "workbuddy" | "codebuddy" | "zcode" | "qoder">
    >();
    expectTypeOf<DispatchArgs<"tool-cards">[1]["app"]>().toEqualTypeOf<AppId>();
  });

  it("requires the payload belonging to the selected command", () => {
    type Call = Parameters<typeof dispatch>;
    expectTypeOf<["unknown"]>().not.toExtend<Call>();
    expectTypeOf<["keys", { id: number }]>().not.toExtend<Call>();
    expectTypeOf<["models"]>().not.toExtend<Call>();
    expectTypeOf<["login", { email: string }]>().not.toExtend<Call>();
    expectTypeOf<
      ["login", { email: string; remember: true; useSavedPassword: true }]
    >().toExtend<Call>();
    expectTypeOf<
      ["set-codex-connection", { app: "codex"; direct: boolean }]
    >().not.toExtend<Call>();
    expectTypeOf<
      [
        "set-tool-image-model",
        { app: "codex"; providerId: string; groupId: number },
      ]
    >().not.toExtend<Call>();
    expectTypeOf<
      ["payment-create", { amount: number; method: string }]
    >().not.toExtend<Call>();
    expectTypeOf<
      ["payment-create" | "payment-order", { id: number }]
    >().not.toExtend<Call>();
  });

  it("preserves decimal input and the original order without retrying", async () => {
    const order: RechargeOrder = {
      id: 3,
      status: "PENDING",
      amount: 12.3,
      payAmount: 12.3,
      bonusAmount: null,
      currency: "CNY",
      method: "alipay",
      createdAt: "",
      expiresAt: "",
      tradeNo: "test-order",
    };
    vi.mocked(invoke).mockResolvedValueOnce(order);
    const payload = { amount: "12.30", method: "alipay" };
    const result = await dispatch("payment-create", payload);
    expectTypeOf(result).toEqualTypeOf<RechargeOrder>();
    expect(result).toBe(order);
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("aihubmix_dispatch", {
      command: "payment-create",
      payload,
    });
  });

  it("distinguishes no payload, explicit null and omitted fields", async () => {
    const card = { app: "codex", providerId: "card" } as const;
    await dispatch("keys");
    await dispatch("set-codex-connection", {
      app: "codex",
      direct: false,
      providerId: null,
    });
    await dispatch("set-tool-image-model", { ...card, groupId: 3, model: null });
    await dispatch("start-tool-card", card);

    expect(vi.mocked(invoke).mock.calls).toStrictEqual([
      ["aihubmix_dispatch", { command: "keys", payload: null }],
      [
        "aihubmix_dispatch",
        {
          command: "set-codex-connection",
          payload: { app: "codex", direct: false, providerId: null },
        },
      ],
      [
        "aihubmix_dispatch",
        {
          command: "set-tool-image-model",
          payload: { ...card, groupId: 3, model: null },
        },
      ],
      ["aihubmix_dispatch", { command: "start-tool-card", payload: card }],
    ]);
  });
});

describe("account session error events", () => {
  it("keeps the session when a tool reports a rejected API key", async () => {
    const emit = vi.spyOn(window, "dispatchEvent");
    vi.mocked(invoke).mockRejectedValueOnce("登录已过期，请重新登录");
    await expect(dispatch("models", { id: 1 })).rejects.toBe(
      "登录已过期，请重新登录",
    );
    expect(emit).not.toHaveBeenCalled();
  });

  it("leaves authentication and session recovery to the account owner", async () => {
    const emit = vi.spyOn(window, "dispatchEvent");
    const error = "AUTH_REQUIRED: 请先登录账号";
    const credentials = { email: "user@example.test", password: "test" };
    vi.mocked(invoke).mockRejectedValue(error);
    await expect(dispatch("login", credentials)).rejects.toBe(error);
    await expect(dispatch("register", credentials)).rejects.toBe(error);
    await expect(dispatch("session")).rejects.toBe(error);
    await expect(dispatch("state")).rejects.toBe(error);
    expect(emit).not.toHaveBeenCalled();
  });

  it("expires the session only when the backend requires account login", async () => {
    const emit = vi.spyOn(window, "dispatchEvent");
    const error = "AUTH_REQUIRED: 登录已失效，请重新登录";
    vi.mocked(invoke).mockRejectedValueOnce(error);
    await expect(dispatch("keys")).rejects.toBe(error);
    expect(emit).toHaveBeenCalledWith(
      expect.objectContaining({ type: "aihubmix:session-expired" }),
    );
  });
});
